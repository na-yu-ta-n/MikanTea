//! Tauri IPC boundary. Only explicit commands exposed to the WebView UI live here.
//! Commands never expose the private key; the recovery phrase leaves the keychain only
//! through `generate_identity` (first run) and `reveal_recovery_phrase` (explicit user action).

use crate::core_crypto::{encode_hex, CryptoError, NodeIdentity};
use crate::core_p2p::{read_frame, NatType};
use crate::core_signaling::{default_nostr_relays, PublicProfile};
use crate::core_transfer::{TransferKind, TransferOffer};
use crate::storage::{load_mnemonic_from_keychain, LocalStore, PeerRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{Mutex, Notify};

#[derive(Clone)]
pub struct OutgoingOffer {
    pub peer_pk: String,
    pub source_path: PathBuf,
    pub offer: TransferOffer,
    pub message_id: String,
    pub offer_sent: bool,
}

#[derive(Clone)]
pub struct IncomingOffer {
    pub peer_pk: String,
    pub offer: TransferOffer,
    pub message_id: String,
}

#[derive(Default)]
pub struct P2pState {
    pub endpoint: Arc<Mutex<Option<quinn::Endpoint>>>,
    pub local_port: Arc<Mutex<Option<u16>>>,
    pub mdns: Arc<Mutex<Option<mdns_sd::ServiceDaemon>>>,
    pub punch_socket: Arc<Mutex<Option<UdpSocket>>>,
    pub gathered_addrs: Arc<Mutex<Vec<String>>>,
    pub local_nat: Arc<Mutex<(NatType, bool, bool)>>,
    pub addrs_ready: Arc<AtomicBool>,
    pub addrs_notify: Arc<Notify>,
    pub active_peers: Arc<Mutex<HashMap<String, quinn::Connection>>>,
    pub lan_discovered_addrs: Arc<Mutex<HashMap<String, Vec<SocketAddr>>>>,
    pub peer_nat_info: Arc<Mutex<HashMap<String, (NatType, bool)>>>,
    pub nostr_relays: Arc<Mutex<Vec<String>>>,
    pub reconnect_wake: Arc<Notify>,
    pub stop_flag: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    pub outgoing_offers: Arc<Mutex<HashMap<String, OutgoingOffer>>>,
    pub incoming_offers: Arc<Mutex<HashMap<String, IncomingOffer>>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerStatusEvent {
    pk: String,
    online: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerDiagEvent {
    pk: String,
    reason: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MessageAckEvent {
    peer_pk_hex: String,
    id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferProgressEvent {
    peer_pk_hex: String,
    transfer_id: String,
    message_id: String,
    progress: u8,
    transferred_bytes: u64,
    total_bytes: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferUpdateEvent {
    peer_pk_hex: String,
    transfer_id: String,
    message_id: String,
    status: String,
    progress: u8,
    saved_path: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileCardJson {
    transfer_id: String,
    name: String,
    total_bytes: u64,
    file_count: u32,
    is_folder: bool,
    dangerous: bool,
    double_ext: bool,
    blake3_hex: String,
    status: String,
    progress: u8,
    saved_path: Option<String>,
    error: Option<String>,
}

impl FileCardJson {
    fn from_offer(offer: &TransferOffer, tid_hex: &str, status: &str) -> Self {
        Self {
            transfer_id: tid_hex.to_string(),
            name: offer.display_name.clone(),
            total_bytes: offer.total_bytes,
            file_count: offer.file_count,
            is_folder: offer.kind == TransferKind::DirectoryTar,
            dangerous: offer.has_dangerous_extension,
            double_ext: offer.has_double_extension,
            blake3_hex: encode_hex(&offer.blake3_hash),
            status: status.to_string(),
            progress: 0,
            saved_path: None,
            error: None,
        }
    }
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    if let Ok(custom) = std::env::var("MIKAN_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    app.path().app_data_dir().map_err(|e| e.to_string())
}

fn db(app: &AppHandle) -> Result<LocalStore, String> {
    let dir = data_dir(app)?;
    LocalStore::open(&dir.join("mikan_local.db")).map_err(|e| e.to_string())
}

fn load_identity_from_keychain() -> Result<NodeIdentity, String> {
    let mnemonic = load_mnemonic_from_keychain()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no_identity".to_string())?;
    NodeIdentity::from_mnemonic(&mnemonic).map_err(crypto_code)
}

fn crypto_code(e: CryptoError) -> String {
    match e {
        CryptoError::Decryption => "wrong_password".into(),
        CryptoError::InvalidMnemonic(_) => "invalid_phrase".into(),
        other => other.to_string(),
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn calc_percent(done: u64, total: u64) -> u8 {
    if total == 0 {
        return 100;
    }
    ((done.saturating_mul(100)) / total).min(100) as u8
}

fn persist_and_emit_transfer_update(
    app: &AppHandle,
    peer_pk: &str,
    offer: &TransferOffer,
    tid_hex: &str,
    msg_id: &str,
    status: &str,
    progress: u8,
    saved_path: Option<String>,
    error: Option<String>,
) {
    let mut card = FileCardJson::from_offer(offer, tid_hex, status);
    card.progress = progress;
    card.saved_path = saved_path.clone();
    card.error = error.clone();
    if let Ok(body_json) = serde_json::to_string(&card) {
        if let Ok(store) = db(app) {
            let _ = store.update_message_body(msg_id, &body_json);
        }
    }
    let _ = app.emit(
        "p2p://transfer-update",
        TransferUpdateEvent {
            peer_pk_hex: peer_pk.to_string(),
            transfer_id: tid_hex.to_string(),
            message_id: msg_id.to_string(),
            status: status.to_string(),
            progress,
            saved_path,
            error,
        },
    );
}

// ───────────────────────── Bootstrap & settings ─────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub public_key_hex: Option<String>,
    pub profile: Option<PublicProfile>,
    pub locale: Option<String>,
    pub udp_port: Option<u16>,
    pub forwarded_port: Option<u16>,
    pub nostr_relays: Vec<String>,
    pub contacts: Vec<PeerRecord>,
}

pub(crate) fn sanitize_avatar_data_url(raw: Option<String>) -> Option<String> {
    raw.filter(|u| {
        u.len() < 64 * 1024
            && (u.starts_with("data:image/jpeg;base64,")
                || u.starts_with("data:image/png;base64,")
                || u.starts_with("data:image/webp;base64,"))
    })
}

fn load_relays_from_store(store: &LocalStore) -> Vec<String> {
    match store.get_setting("nostr_relays").ok().flatten() {
        Some(json) => serde_json::from_str::<Vec<String>>(&json).unwrap_or_else(|_| default_nostr_relays()),
        None => default_nostr_relays(),
    }
}

/// Everything the UI needs on startup, in one call.

mod commands_account;
mod commands_transfer;
mod p2p_runtime;

pub use commands_account::*;
pub use commands_transfer::*;
pub use p2p_runtime::*;
