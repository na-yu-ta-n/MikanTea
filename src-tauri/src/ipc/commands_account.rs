use super::*;
use crate::core_crypto::{compute_safety_emojis, EncryptedKeyBackup, NodeIdentity};
use crate::core_signaling::{InviteTicket, PublicProfile};
use crate::storage::{
    load_mnemonic_from_keychain, save_mnemonic_to_keychain, ChatMessageRecord, PeerRecord,
};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, State};
#[tauri::command]
pub fn get_bootstrap(app: AppHandle) -> Result<Bootstrap, String> {
    let store = db(&app)?;
    let public_key_hex = match load_mnemonic_from_keychain().map_err(|e| e.to_string())? {
        Some(m) => Some(
            NodeIdentity::from_mnemonic(&m)
                .map_err(crypto_code)?
                .public_key_hex(),
        ),
        None => None,
    };
    let profile = store
        .get_setting("profile")
        .map_err(|e| e.to_string())?
        .and_then(|j| serde_json::from_str::<PublicProfile>(&j).ok());
    let udp_port = store
        .get_setting("udp_port")
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p > 0);
    let forwarded_port = store
        .get_setting("forwarded_port")
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p > 0);
    let nostr_relays = load_relays_from_store(&store);
    Ok(Bootstrap {
        public_key_hex,
        profile,
        locale: store.get_setting("locale").map_err(|e| e.to_string())?,
        udp_port,
        forwarded_port,
        nostr_relays,
        contacts: store.list_contacts().map_err(|e| e.to_string())?,
    })
}

#[tauri::command]
pub async fn save_nostr_relays(
    app: AppHandle,
    state: State<'_, P2pState>,
    relays: Vec<String>,
) -> Result<Vec<String>, String> {
    let mut cleaned = Vec::new();
    for r in relays {
        let trimmed = r.trim().to_string();
        if (trimmed.starts_with("wss://") || trimmed.starts_with("ws://"))
            && !cleaned.contains(&trimmed)
        {
            cleaned.push(trimmed);
        }
    }
    let json = serde_json::to_string(&cleaned).map_err(|e| e.to_string())?;
    db(&app)?
        .set_setting("nostr_relays", &json)
        .map_err(|e| e.to_string())?;
    *state.nostr_relays.lock().await = cleaned.clone();
    state.reconnect_wake.notify_one();
    Ok(cleaned)
}

#[tauri::command]
pub fn read_card_file_bytes(path: String) -> Result<Vec<u8>, String> {
    std::fs::read(&path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_setting(app: AppHandle, key: String, value: String) -> Result<(), String> {
    if !matches!(key.as_str(), "locale" | "udp_port" | "forwarded_port") {
        return Err("unknown setting".into());
    }
    db(&app)?.set_setting(&key, &value).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_profile(app: AppHandle, profile: PublicProfile) -> Result<(), String> {
    let json = serde_json::to_string(&profile).map_err(|e| e.to_string())?;
    db(&app)?.set_setting("profile", &json).map_err(|e| e.to_string())
}

// ───────────────────────── Identity & backup ─────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedIdentityDto {
    pub public_key_hex: String,
    pub mnemonic: String,
}

#[tauri::command]
pub fn generate_identity() -> Result<GeneratedIdentityDto, String> {
    let (id, mnemonic) = NodeIdentity::generate().map_err(crypto_code)?;
    save_mnemonic_to_keychain(&mnemonic).map_err(|e| e.to_string())?;
    Ok(GeneratedIdentityDto {
        public_key_hex: id.public_key_hex(),
        mnemonic,
    })
}

#[tauri::command]
pub fn restore_identity(phrase: String) -> Result<String, String> {
    let normalized = phrase.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let id = NodeIdentity::from_mnemonic(&normalized).map_err(crypto_code)?;
    save_mnemonic_to_keychain(&normalized).map_err(|e| e.to_string())?;
    Ok(id.public_key_hex())
}

#[tauri::command]
pub fn reveal_recovery_phrase() -> Result<String, String> {
    load_mnemonic_from_keychain()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no_identity".to_string())
}

#[tauri::command(async)]
pub fn export_encrypted_backup(password: String, dest_path: String) -> Result<(), String> {
    if password.chars().count() < 8 {
        return Err("weak_password".into());
    }
    let mnemonic = load_mnemonic_from_keychain()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no_identity".to_string())?;
    let backup = EncryptedKeyBackup::seal(mnemonic.as_bytes(), &password).map_err(crypto_code)?;
    let json = serde_json::to_string_pretty(&backup).map_err(|e| e.to_string())?;
    std::fs::write(dest_path, json).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn import_encrypted_backup(src_path: String, password: String) -> Result<String, String> {
    let raw = std::fs::read_to_string(src_path).map_err(|e| e.to_string())?;
    let backup: EncryptedKeyBackup =
        serde_json::from_str(&raw).map_err(|_| "invalid_backup".to_string())?;
    let bytes = backup.unseal(&password).map_err(crypto_code)?;
    let phrase = String::from_utf8(bytes).map_err(|_| "invalid_backup".to_string())?;
    let id = NodeIdentity::from_mnemonic(&phrase).map_err(|_| "invalid_backup".to_string())?;
    save_mnemonic_to_keychain(&phrase).map_err(|e| e.to_string())?;
    Ok(id.public_key_hex())
}

// ───────────────────────── Contacts & signed invite codes ─────────────────────────

fn parse_hex_32(hex: &str) -> Result<[u8; 32], String> {
    if hex.len() != 64 {
        return Err("Public key hex must be 64 characters".to_string());
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|_| "Invalid hex character".to_string())?;
    }
    Ok(out)
}

#[tauri::command]
pub async fn create_invite_ticket(
    state: State<'_, P2pState>,
    profile: PublicProfile,
    compact: Option<bool>,
) -> Result<String, String> {
    let is_compact = compact.unwrap_or(false);
    if !is_compact && !state.addrs_ready.load(Ordering::SeqCst) {
        let _ = tokio::time::timeout(Duration::from_secs(6), state.addrs_notify.notified()).await;
    }
    let addrs = if is_compact { Vec::new() } else { state.gathered_addrs.lock().await.clone() };
    let mut profile = profile;
    if is_compact {
        profile.avatar_data_url = None;
    }
    let identity = load_identity_from_keychain()?;
    InviteTicket::sign(&identity, addrs, profile)?.encode()
}

#[tauri::command]
pub async fn add_contact_from_code(
    app: AppHandle,
    state: State<'_, P2pState>,
    raw: String,
) -> Result<PeerRecord, String> {
    let ticket = InviteTicket::decode_and_verify(&raw)?;
    let mine = load_mnemonic_from_keychain()
        .map_err(|e| e.to_string())?
        .map(|m| NodeIdentity::from_mnemonic(&m).map(|i| i.public_key_hex()))
        .transpose()
        .map_err(crypto_code)?;
    if mine.as_deref() == Some(ticket.public_key_hex.as_str()) {
        return Err("self_code".into());
    }
    let p = ticket.profile;
    let record = PeerRecord {
        public_key_hex: ticket.public_key_hex.to_lowercase(),
        nickname: None,
        display_name: if p.display_name.trim().is_empty() {
            "?".into()
        } else {
            p.display_name.chars().take(40).collect()
        },
        avatar_data_url: sanitize_avatar_data_url(p.avatar_data_url),
        status_text: p.status_text.chars().take(80).collect(),
        bio: p.bio.chars().take(300).collect(),
        addrs: ticket.addrs,
        added_at: now_secs(),
    };
    let store = db(&app)?;
    store.upsert_contact(&record).map_err(|e| e.to_string())?;
    let stored = store
        .get_contact(&record.public_key_hex)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "storage_error".to_string())?;

    state.reconnect_wake.notify_one();
    Ok(stored)
}

#[tauri::command]
pub fn set_contact_nickname(app: AppHandle, pk: String, nickname: Option<String>) -> Result<(), String> {
    db(&app)?
        .set_nickname(&pk, nickname.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_contact(app: AppHandle, pk: String) -> Result<(), String> {
    db(&app)?.delete_contact(&pk).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_safety_emojis(pk_a_hex: String, pk_b_hex: String) -> Result<Vec<String>, String> {
    let a = parse_hex_32(&pk_a_hex)?;
    let b = parse_hex_32(&pk_b_hex)?;
    Ok(compute_safety_emojis(&a, &b)
        .into_iter()
        .map(|s| s.to_string())
        .collect())
}

// ───────────────────────── Chat history & real QUIC messaging ─────────────────────────

#[tauri::command]
pub fn list_messages(app: AppHandle, pk: String) -> Result<Vec<ChatMessageRecord>, String> {
    db(&app)?.list_messages(&pk).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_chat_record(app: AppHandle, msg: ChatMessageRecord) -> Result<(), String> {
    db(&app)?.insert_message(&msg).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_chat_records(app: AppHandle, peer_pk_hex: String) -> Result<(), String> {
    db(&app)?
        .clear_peer_messages(&peer_pk_hex)
        .map_err(|e| e.to_string())
}

