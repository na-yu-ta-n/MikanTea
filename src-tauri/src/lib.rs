//! MikanTeaParty Core Library
//!
//! Architecture designed for AI & human auditability:
//! - `ipc`: Frontend boundary (Tauri commands & events only)
//! - `core_crypto`: Ed25519/X25519 identity, BIP-39 recovery, safety emojis, encrypted backup
//! - `core_p2p`: QUIC (quinn), STUN NAT diagnostics, UPnP, mDNS (TURN-ready abstraction)
//! - `core_signaling`: Invite codes, ephemeral Nostr/DHT discovery
//! - `core_transfer`: 2-phase OFFER->ACCEPT state machine, on-the-fly TAR, chunk resume
//! - `storage`: SQLite local history, path sanitization, OS keychain

pub mod core_crypto;
pub mod core_p2p;
pub mod core_signaling;
pub mod core_transfer;
pub mod ipc;
pub mod storage;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(ipc::P2pState::default())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            ipc::get_bootstrap,
            ipc::save_setting,
            ipc::read_card_file_bytes,
            ipc::save_nostr_relays,
            ipc::save_profile,
            ipc::generate_identity,
            ipc::restore_identity,
            ipc::reveal_recovery_phrase,
            ipc::export_encrypted_backup,
            ipc::import_encrypted_backup,
            ipc::create_invite_ticket,
            ipc::add_contact_from_code,
            ipc::set_contact_nickname,
            ipc::delete_contact,
            ipc::get_safety_emojis,
            ipc::list_messages,
            ipc::save_chat_record,
            ipc::clear_chat_records,
            ipc::get_online_peers,
            ipc::send_chat_message,
            ipc::send_file_offer,
            ipc::send_files_bundle_offer,
            ipc::accept_file_transfer,
            ipc::reject_file_transfer,
            ipc::consume_e2e_dialog_path,
            ipc::prepare_file_offer,
            ipc::check_receive_space,
            ipc::diagnose_network,
            ipc::start_p2p_node,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
