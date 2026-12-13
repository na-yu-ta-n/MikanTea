//! Local SQLite persistence with application-layer ChaCha20-Poly1305 encryption,
//! OS keychain integration (recovery seed & data encryption key), path sanitization,
//! and disk space checks. Nothing in this module touches the network.

use crate::core_crypto::{decode_hex, encode_hex};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

const KEYRING_SERVICE_BASE: &str = "com.mikanteaparty.app";
const KEYRING_USER_MNEMONIC: &str = "ed25519_identity_mnemonic";
const KEYRING_USER_DEK: &str = "sqlite_data_encryption_key_v1";

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Keychain error: {0}")]
    Keychain(String),
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Encryption/Decryption error: {0}")]
    Crypto(String),
}

fn default_msg_status() -> String {
    "sent".to_string()
}

/// A contact. `nickname` is set locally by the user; when absent the UI falls back
/// to the peer's self-declared `display_name`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerRecord {
    pub public_key_hex: String,
    pub nickname: Option<String>,
    pub display_name: String,
    pub avatar_data_url: Option<String>,
    pub status_text: String,
    pub bio: String,
    #[serde(default)]
    pub addrs: Vec<String>,
    pub added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageRecord {
    pub id: String,
    pub peer_pk_hex: String,
    pub sender_is_self: bool,
    pub kind: String, // "text" | "file" | "system"
    pub body: String,
    #[serde(default = "default_msg_status")]
    pub status: String, // "sending" | "sent" | "received"
    pub timestamp: i64,
}

/// Sanitize a relative path from an untrusted peer/TAR archive to prevent path traversal.
pub fn sanitize_relative_path(raw: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Check available disk space at `target_dir` in bytes.
pub fn available_disk_space(target_dir: &Path) -> Result<u64, StorageError> {
    Ok(fs2::available_space(target_dir)?)
}

fn keyring_service_name() -> String {
    match std::env::var("MIKAN_KEYRING_SUFFIX") {
        Ok(s) if !s.trim().is_empty() => format!("{KEYRING_SERVICE_BASE}.{}", s.trim()),
        _ => KEYRING_SERVICE_BASE.to_string(),
    }
}

fn keyring_entry(user: &str) -> Result<keyring::Entry, StorageError> {
    keyring::Entry::new(&keyring_service_name(), user)
        .map_err(|e| StorageError::Keychain(e.to_string()))
}

/// Save the 12-word recovery phrase in the OS keychain.
pub fn save_mnemonic_to_keychain(mnemonic: &str) -> Result<(), StorageError> {
    keyring_entry(KEYRING_USER_MNEMONIC)?
        .set_password(mnemonic)
        .map_err(|e| StorageError::Keychain(e.to_string()))
}

/// Load the recovery phrase from the OS keychain if present.
pub fn load_mnemonic_from_keychain() -> Result<Option<String>, StorageError> {
    match keyring_entry(KEYRING_USER_MNEMONIC)?.get_password() {
        Ok(pw) => Ok(Some(pw)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(StorageError::Keychain(e.to_string())),
    }
}

/// Load the 32-byte SQLite Data Encryption Key (DEK) from the OS keychain,
/// generating and persisting a random one on first run. Never written to SQLite.
pub fn load_or_create_dek() -> Result<[u8; 32], StorageError> {
    let entry = keyring_entry(KEYRING_USER_DEK)?;
    match entry.get_password() {
        Ok(hex) => {
            let bytes = decode_hex(hex.trim()).map_err(|_| StorageError::Crypto("invalid DEK".into()))?;
            if bytes.len() != 32 {
                return Err(StorageError::Crypto("invalid DEK length".into()));
            }
            let mut dek = [0u8; 32];
            dek.copy_from_slice(&bytes);
            Ok(dek)
        }
        Err(keyring::Error::NoEntry) => {
            let mut dek = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut dek);
            let mut hex = encode_hex(&dek);
            let res = entry
                .set_password(&hex)
                .map_err(|e| StorageError::Keychain(e.to_string()));
            hex.zeroize();
            res?;
            Ok(dek)
        }
        Err(e) => Err(StorageError::Keychain(e.to_string())),
    }
}

fn seal_blob(dek: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let cipher = ChaCha20Poly1305::new_from_slice(dek)
        .map_err(|e| StorageError::Crypto(e.to_string()))?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| StorageError::Crypto("encrypt failed".into()))?;
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open_blob(dek: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>, StorageError> {
    if blob.len() < 12 {
        return Err(StorageError::Crypto("corrupted encrypted blob".into()));
    }
    let (nonce_bytes, ct) = blob.split_at(12);
    let cipher = ChaCha20Poly1305::new_from_slice(dek)
        .map_err(|e| StorageError::Crypto(e.to_string()))?;
    cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ct)
        .map_err(|_| StorageError::Crypto("decrypt failed".into()))
}

fn pk_lookup_hash(dek: &[u8; 32], pk_hex: &str) -> String {
    blake3::keyed_hash(dek, pk_hex.to_lowercase().as_bytes())
        .to_hex()
        .to_string()
}

/// Local SQLite store for settings, encrypted contacts, encrypted chat history, and checkpoints.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct LocalStore {
    #[zeroize(skip)]
    conn: Connection,
    dek: [u8; 32],
}

impl LocalStore {
    pub fn open(db_path: &Path) -> Result<Self, StorageError> {
        let dek = load_or_create_dek()?;
        Self::open_with_key(db_path, dek)
    }

    pub fn open_with_key(db_path: &Path, dek: [u8; 32]) -> Result<Self, StorageError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        // Drop legacy plaintext tables if any existed so no plaintext remains on disk.
        conn.execute_batch(
            "
            DROP TABLE IF EXISTS contacts;
            DROP TABLE IF EXISTS messages;
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS contacts_enc (
                pk_hash TEXT PRIMARY KEY,
                added_at INTEGER NOT NULL,
                payload BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages_enc (
                id TEXT PRIMARY KEY,
                peer_hash TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                payload BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_messages_enc_peer ON messages_enc(peer_hash, timestamp);
            CREATE TABLE IF NOT EXISTS transfer_checkpoints (
                transfer_id_hex TEXT PRIMARY KEY,
                last_acked_chunk INTEGER NOT NULL
            );
            ",
        )?;
        Ok(Self { conn, dek })
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Insert a contact or refresh its profile fields (encrypted at rest).
    /// A locally chosen nickname is preserved, and non-empty addresses replace older ones.
    pub fn upsert_contact(&self, p: &PeerRecord) -> Result<(), StorageError> {
        let mut record = p.clone();
        record.public_key_hex = record.public_key_hex.to_lowercase();
        let pk_hash = pk_lookup_hash(&self.dek, &record.public_key_hex);

        if let Some(existing) = self.get_contact(&record.public_key_hex)? {
            if record.nickname.is_none() {
                record.nickname = existing.nickname;
            }
            if record.addrs.is_empty() {
                record.addrs = existing.addrs;
            }
            record.added_at = existing.added_at;
        }

        let json = serde_json::to_vec(&record).map_err(|e| StorageError::Crypto(e.to_string()))?;
        let blob = seal_blob(&self.dek, &json)?;
        self.conn.execute(
            "INSERT INTO contacts_enc (pk_hash, added_at, payload) VALUES (?1, ?2, ?3)
             ON CONFLICT(pk_hash) DO UPDATE SET payload = excluded.payload",
            params![pk_hash, record.added_at, blob],
        )?;
        Ok(())
    }

    pub fn get_contact(&self, pk: &str) -> Result<Option<PeerRecord>, StorageError> {
        let pk_hash = pk_lookup_hash(&self.dek, pk);
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT payload FROM contacts_enc WHERE pk_hash = ?1",
                params![pk_hash],
                |r| r.get(0),
            )
            .optional()?;
        match blob {
            Some(b) => {
                let pt = open_blob(&self.dek, &b)?;
                let rec: PeerRecord =
                    serde_json::from_slice(&pt).map_err(|e| StorageError::Crypto(e.to_string()))?;
                Ok(Some(rec))
            }
            None => Ok(None),
        }
    }

    pub fn list_contacts(&self) -> Result<Vec<PeerRecord>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM contacts_enc ORDER BY added_at DESC")?;
        let blobs: Vec<Vec<u8>> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(blobs.len());
        for b in blobs {
            let pt = open_blob(&self.dek, &b)?;
            let rec: PeerRecord =
                serde_json::from_slice(&pt).map_err(|e| StorageError::Crypto(e.to_string()))?;
            out.push(rec);
        }
        Ok(out)
    }

    /// Set (or clear, with `None`/blank) the local nickname.
    pub fn set_nickname(&self, pk: &str, nickname: Option<&str>) -> Result<(), StorageError> {
        let Some(mut rec) = self.get_contact(pk)? else {
            return Ok(());
        };
        rec.nickname = nickname.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let pk_hash = pk_lookup_hash(&self.dek, &rec.public_key_hex);
        let json = serde_json::to_vec(&rec).map_err(|e| StorageError::Crypto(e.to_string()))?;
        let blob = seal_blob(&self.dek, &json)?;
        self.conn.execute(
            "UPDATE contacts_enc SET payload = ?2 WHERE pk_hash = ?1",
            params![pk_hash, blob],
        )?;
        Ok(())
    }

    /// Remove a contact together with its local chat history.
    pub fn delete_contact(&self, pk: &str) -> Result<(), StorageError> {
        let pk_hash = pk_lookup_hash(&self.dek, pk);
        self.conn
            .execute("DELETE FROM messages_enc WHERE peer_hash = ?1", params![pk_hash])?;
        self.conn
            .execute("DELETE FROM contacts_enc WHERE pk_hash = ?1", params![pk_hash])?;
        Ok(())
    }

    pub fn insert_message(&self, msg: &ChatMessageRecord) -> Result<(), StorageError> {
        let mut rec = msg.clone();
        rec.peer_pk_hex = rec.peer_pk_hex.to_lowercase();
        let peer_hash = pk_lookup_hash(&self.dek, &rec.peer_pk_hex);
        let json = serde_json::to_vec(&rec).map_err(|e| StorageError::Crypto(e.to_string()))?;
        let blob = seal_blob(&self.dek, &json)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO messages_enc (id, peer_hash, timestamp, payload)
             VALUES (?1, ?2, ?3, ?4)",
            params![rec.id, peer_hash, rec.timestamp, blob],
        )?;
        Ok(())
    }

    pub fn update_message_status(&self, msg_id: &str, new_status: &str) -> Result<bool, StorageError> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT payload FROM messages_enc WHERE id = ?1",
                params![msg_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(b) = blob else {
            return Ok(false);
        };
        let pt = open_blob(&self.dek, &b)?;
        let mut rec: ChatMessageRecord =
            serde_json::from_slice(&pt).map_err(|e| StorageError::Crypto(e.to_string()))?;
        rec.status = new_status.to_string();
        let json = serde_json::to_vec(&rec).map_err(|e| StorageError::Crypto(e.to_string()))?;
        let updated_blob = seal_blob(&self.dek, &json)?;
        self.conn.execute(
            "UPDATE messages_enc SET payload = ?2 WHERE id = ?1",
            params![msg_id, updated_blob],
        )?;
        Ok(true)
    }

    pub fn update_message_body(&self, msg_id: &str, new_body: &str) -> Result<bool, StorageError> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT payload FROM messages_enc WHERE id = ?1",
                params![msg_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(b) = blob else {
            return Ok(false);
        };
        let pt = open_blob(&self.dek, &b)?;
        let mut rec: ChatMessageRecord =
            serde_json::from_slice(&pt).map_err(|e| StorageError::Crypto(e.to_string()))?;
        rec.body = new_body.to_string();
        let json = serde_json::to_vec(&rec).map_err(|e| StorageError::Crypto(e.to_string()))?;
        let updated_blob = seal_blob(&self.dek, &json)?;
        self.conn.execute(
            "UPDATE messages_enc SET payload = ?2 WHERE id = ?1",
            params![msg_id, updated_blob],
        )?;
        Ok(true)
    }

    pub fn list_messages(&self, pk: &str) -> Result<Vec<ChatMessageRecord>, StorageError> {
        let peer_hash = pk_lookup_hash(&self.dek, pk);
        let mut stmt = self.conn.prepare(
            "SELECT payload FROM messages_enc WHERE peer_hash = ?1 ORDER BY timestamp ASC",
        )?;
        let blobs: Vec<Vec<u8>> = stmt
            .query_map(params![peer_hash], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(blobs.len());
        for b in blobs {
            let pt = open_blob(&self.dek, &b)?;
            let rec: ChatMessageRecord =
                serde_json::from_slice(&pt).map_err(|e| StorageError::Crypto(e.to_string()))?;
            out.push(rec);
        }
        Ok(out)
    }

    pub fn clear_peer_messages(&self, peer_pk_hex: &str) -> Result<(), StorageError> {
        let peer_hash = pk_lookup_hash(&self.dek, peer_pk_hex);
        self.conn
            .execute("DELETE FROM messages_enc WHERE peer_hash = ?1", params![peer_hash])?;
        Ok(())
    }

    pub fn update_checkpoint(&self, transfer_id_hex: &str, chunk_idx: u64) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO transfer_checkpoints (transfer_id_hex, last_acked_chunk) VALUES (?1, ?2)
             ON CONFLICT(transfer_id_hex) DO UPDATE SET last_acked_chunk = excluded.last_acked_chunk",
            params![transfer_id_hex, chunk_idx as i64],
        )?;
        Ok(())
    }

    pub fn get_checkpoint(&self, transfer_id_hex: &str) -> Result<Option<u64>, StorageError> {
        let val: Option<i64> = self
            .conn
            .query_row(
                "SELECT last_acked_chunk FROM transfer_checkpoints WHERE transfer_id_hex = ?1",
                params![transfer_id_hex],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.map(|v| v.max(0) as u64))
    }

    pub fn clear_checkpoint(&self, transfer_id_hex: &str) -> Result<(), StorageError> {
        self.conn.execute(
            "DELETE FROM transfer_checkpoints WHERE transfer_id_hex = ?1",
            params![transfer_id_hex],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (LocalStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("mikan_db_{}", uuid::Uuid::new_v4()));
        let dek = [0x42u8; 32];
        let store = LocalStore::open_with_key(&dir.join("t.db"), dek).unwrap();
        (store, dir)
    }

    fn peer(pk: &str, name: &str) -> PeerRecord {
        PeerRecord {
            public_key_hex: pk.into(),
            nickname: None,
            display_name: name.into(),
            avatar_data_url: None,
            status_text: String::new(),
            bio: String::new(),
            addrs: vec!["127.0.0.1:40000".into()],
            added_at: 1,
        }
    }

    #[test]
    fn nickname_survives_profile_refresh_and_can_be_cleared() {
        let (s, dir) = temp_store();
        s.upsert_contact(&peer("aa", "Alice")).unwrap();
        s.set_nickname("aa", Some("  Ali  ")).unwrap();
        s.upsert_contact(&peer("aa", "Alice Renamed")).unwrap();
        let c = &s.list_contacts().unwrap()[0];
        assert_eq!(c.nickname.as_deref(), Some("Ali"));
        assert_eq!(c.display_name, "Alice Renamed");
        s.set_nickname("aa", Some("   ")).unwrap();
        assert!(s.list_contacts().unwrap()[0].nickname.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deleting_contact_removes_history() {
        let (s, dir) = temp_store();
        s.upsert_contact(&peer("bb", "Bob")).unwrap();
        s.insert_message(&ChatMessageRecord {
            id: "1".into(),
            peer_pk_hex: "bb".into(),
            sender_is_self: true,
            kind: "text".into(),
            body: "hi".into(),
            status: "sending".into(),
            timestamp: 1,
        })
        .unwrap();
        assert_eq!(s.list_messages("bb").unwrap().len(), 1);
        assert!(s.update_message_status("1", "sent").unwrap());
        assert_eq!(s.list_messages("bb").unwrap()[0].status, "sent");
        s.delete_contact("bb").unwrap();
        assert!(s.list_contacts().unwrap().is_empty());
        assert!(s.list_messages("bb").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_roundtrip() {
        let (s, dir) = temp_store();
        assert!(s.get_setting("locale").unwrap().is_none());
        s.set_setting("locale", "ja").unwrap();
        s.set_setting("locale", "en").unwrap();
        assert_eq!(s.get_setting("locale").unwrap().as_deref(), Some("en"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn database_file_contains_no_plaintext_secrets() {
        let dir = std::env::temp_dir().join(format!("mikan_enc_{}", uuid::Uuid::new_v4()));
        let db_path = dir.join("enc.db");
        let dek = [0x99u8; 32];
        let secret_pk = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        let secret_name = "SuperSecretFriendName";
        let secret_msg = "ConfidentialTeaPartyMessageXYZ";

        {
            let s = LocalStore::open_with_key(&db_path, dek).unwrap();
            let mut p = peer(secret_pk, secret_name);
            p.nickname = Some("SecretNick999".into());
            s.upsert_contact(&p).unwrap();
            s.insert_message(&ChatMessageRecord {
                id: "msg-1".into(),
                peer_pk_hex: secret_pk.into(),
                sender_is_self: true,
                kind: "text".into(),
                body: secret_msg.into(),
                status: "sent".into(),
                timestamp: 100,
            })
            .unwrap();
        }

        let raw = std::fs::read(&db_path).unwrap();
        for needle in [secret_pk, secret_name, "SecretNick999", secret_msg] {
            let nb = needle.as_bytes();
            assert!(
                !raw.windows(nb.len()).any(|w| w == nb),
                "Found plaintext `{needle}` inside SQLite file!"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
