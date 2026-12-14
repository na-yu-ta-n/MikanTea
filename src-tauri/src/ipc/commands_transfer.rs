use super::*;
use crate::core_crypto::encode_hex;
use crate::core_p2p::{
    chat_signing_payload, diagnose_nat, write_frame, NatDiagnosis, WireMessage, CHAT_SIG_DOMAIN,
};
use crate::core_transfer::{
    compute_directory_tar_blake3, compute_file_blake3, inspect_filename_risk,
    receive_directory_tar_chunks_with_progress, receive_file_chunks_with_progress,
    sanitize_single_filename, TransferAccept, TransferKind, TransferOffer, TransferReject,
    WakeLockGuard, DEFAULT_CHUNK_SIZE,
};
use crate::storage::{available_disk_space, ChatMessageRecord};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
#[tauri::command]
pub async fn get_online_peers(state: State<'_, P2pState>) -> Result<Vec<String>, String> {
    Ok(state.active_peers.lock().await.keys().cloned().collect())
}

#[tauri::command]
pub async fn send_chat_message(
    app: AppHandle,
    state: State<'_, P2pState>,
    peer_pk_hex: String,
    text: String,
) -> Result<ChatMessageRecord, String> {
    let peer_pk = peer_pk_hex.to_lowercase();
    let identity = load_identity_from_keychain()?;
    let id = uuid::Uuid::new_v4().to_string();
    let ts = now_millis();

    let rec = ChatMessageRecord {
        id: id.clone(),
        peer_pk_hex: peer_pk.clone(),
        sender_is_self: true,
        kind: "text".into(),
        body: text.clone(),
        status: "sending".into(),
        timestamp: ts,
    };
    db(&app)?.insert_message(&rec).map_err(|e| e.to_string())?;

    let maybe_conn = state.active_peers.lock().await.get(&peer_pk).cloned();
    if let Some(conn) = maybe_conn {
        let my_pk = identity.public_key_hex();
        let payload = chat_signing_payload(&id, &my_pk, &text, ts);
        let sig_hex = encode_hex(&identity.sign_domain(CHAT_SIG_DOMAIN, &payload));
        let wire = WireMessage::ChatText {
            id: id.clone(),
            sender_pk_hex: my_pk,
            text,
            timestamp: ts,
            signature_hex: sig_hex,
        };
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Ok((mut send, mut recv)) = conn.open_bi().await {
                if write_frame(&mut send, &wire).await.is_ok() {
                    let _ = send.finish();
                    if let Ok(Ok(WireMessage::ChatAck { id: ack_id })) =
                        tokio::time::timeout(Duration::from_secs(10), read_frame::<WireMessage>(&mut recv))
                            .await
                    {
                        if ack_id == id {
                            if let Ok(store) = db(&app_clone) {
                                let _ = store.update_message_status(&id, "sent");
                            }
                            let _ = app_clone.emit(
                                "p2p://message-ack",
                                MessageAckEvent {
                                    peer_pk_hex: peer_pk,
                                    id,
                                },
                            );
                        }
                    }
                }
            }
        });
    } else {
        state.reconnect_wake.notify_one();
    }

    Ok(rec)
}

// ───────────────────────── Two-Phase File & Folder Transfer ─────────────────────────

fn scan_selected_dir(
    root: &Path,
    count: &mut u32,
    exts: &mut Vec<String>,
    risky: &mut (bool, bool),
) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            scan_selected_dir(&path, count, exts, risky);
        } else if ft.is_file() {
            *count += 1;
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let (d, dd) = inspect_filename_risk(name);
                risky.0 |= d;
                risky.1 |= dd;
            }
            if let Some(e) = path.extension().and_then(|e| e.to_str()) {
                let e = e.to_ascii_lowercase();
                if !exts.contains(&e) && exts.len() < 64 {
                    exts.push(e);
                }
            }
        }
    }
}

fn build_offer_from_path(path: &Path) -> Result<TransferOffer, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    if meta.is_dir() {
        let (mut count, mut exts, mut risky) = (0u32, Vec::new(), (false, false));
        scan_selected_dir(path, &mut count, &mut exts, &mut risky);
        let (blake3_hash, total_bytes) =
            compute_directory_tar_blake3(path).map_err(|e| e.to_string())?;
        Ok(TransferOffer {
            transfer_id: *uuid::Uuid::new_v4().as_bytes(),
            kind: TransferKind::DirectoryTar,
            display_name: name,
            total_bytes,
            file_count: count,
            blake3_hash,
            extensions: exts,
            has_dangerous_extension: risky.0,
            has_double_extension: risky.1,
            chunk_size: DEFAULT_CHUNK_SIZE,
        })
    } else {
        let (d, dd) = inspect_filename_risk(&name);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .into_iter()
            .collect();
        let blake3_hash = compute_file_blake3(path).map_err(|e| e.to_string())?;
        Ok(TransferOffer {
            transfer_id: *uuid::Uuid::new_v4().as_bytes(),
            kind: TransferKind::SingleFile,
            display_name: name,
            total_bytes: meta.len(),
            file_count: 1,
            blake3_hash,
            extensions: ext,
            has_dangerous_extension: d,
            has_double_extension: dd,
            chunk_size: DEFAULT_CHUNK_SIZE,
        })
    }
}

/// Phase 1 (OFFER): Build metadata-only offer from user-selected file or folder,
/// store in encrypted SQLite, and send ONLY metadata over QUIC control stream.
/// Zero payload bytes are sent until receiver clicks Accept.
#[tauri::command]
pub async fn send_files_bundle_offer(
    app: AppHandle,
    state: State<'_, P2pState>,
    peer_pk_hex: String,
    file_paths: Vec<String>,
) -> Result<ChatMessageRecord, String> {
    if file_paths.len() == 1 {
        return send_file_offer(app, state, peer_pk_hex, file_paths[0].clone()).await;
    }
    let bundle_dir = std::env::temp_dir().join(format!("mikantea-bundle-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&bundle_dir).map_err(|e| e.to_string())?;
    for raw in &file_paths {
        let src = PathBuf::from(raw);
        let Some(name) = src.file_name() else { continue };
        let dst = bundle_dir.join(name);
        if std::fs::hard_link(&src, &dst).is_err() {
            std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    send_file_offer(app, state, peer_pk_hex, bundle_dir.to_string_lossy().to_string()).await
}

#[tauri::command]
pub async fn send_file_offer(
    app: AppHandle,
    state: State<'_, P2pState>,
    peer_pk_hex: String,
    file_path: String,
) -> Result<ChatMessageRecord, String> {
    let peer_pk = peer_pk_hex.to_lowercase();
    let path = PathBuf::from(&file_path);
    let path_for_meta = path.clone();

    let offer = tauri::async_runtime::spawn_blocking(move || build_offer_from_path(&path_for_meta))
        .await
        .map_err(|e| e.to_string())??;

    let tid_hex = encode_hex(&offer.transfer_id);
    let msg_id = uuid::Uuid::new_v4().to_string();
    let ts = now_millis();

    let maybe_conn = state.active_peers.lock().await.get(&peer_pk).cloned();
    let offer_sent = maybe_conn.is_some();
    let initial_status = if offer_sent { "offered" } else { "queued" };
    let card = FileCardJson::from_offer(&offer, &tid_hex, initial_status);
    let body_json = serde_json::to_string(&card).map_err(|e| e.to_string())?;

    let rec = ChatMessageRecord {
        id: msg_id.clone(),
        peer_pk_hex: peer_pk.clone(),
        sender_is_self: true,
        kind: "file".into(),
        body: body_json,
        status: initial_status.to_string(),
        timestamp: ts,
    };
    db(&app)?.insert_message(&rec).map_err(|e| e.to_string())?;

    {
        let mut guard = state.outgoing_offers.lock().await;
        guard.insert(
            tid_hex.clone(),
            OutgoingOffer {
                peer_pk: peer_pk.clone(),
                source_path: path,
                offer: offer.clone(),
                message_id: msg_id.clone(),
                offer_sent,
            },
        );
    }

    if let Some(conn) = maybe_conn {
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Ok((mut send, mut recv)) = conn.open_bi().await {
                if write_frame(&mut send, &WireMessage::Offer(offer)).await.is_ok() {
                    let _ = send.finish();
                    let _ = tokio::time::timeout(
                        Duration::from_secs(10),
                        read_frame::<WireMessage>(&mut recv),
                    )
                    .await;
                }
            }
            let _ = app_clone;
        });
    } else {
        state.reconnect_wake.notify_one();
    }

    Ok(rec)
}

/// Phase 2a (ACCEPT): Check free space, sanitize target path, send `TransferAccept`,
/// and stream-receive + verify BLAKE3 in the background.
#[tauri::command]
pub async fn accept_file_transfer(
    app: AppHandle,
    state: State<'_, P2pState>,
    transfer_id: String,
    dest_dir: String,
) -> Result<(), String> {
    let incoming = {
        let guard = state.incoming_offers.lock().await;
        guard.get(&transfer_id).cloned()
    }
    .ok_or_else(|| "transfer_not_found".to_string())?;

    let dest_path = PathBuf::from(&dest_dir);
    let avail = available_disk_space(&dest_path).map_err(|e| e.to_string())?;
    if avail < incoming.offer.total_bytes {
        return Err("insufficient_space".into());
    }

    let safe_name = sanitize_single_filename(&incoming.offer.display_name);
    let final_target = dest_path.join(&safe_name);

    let conn = state
        .active_peers
        .lock()
        .await
        .get(&incoming.peer_pk)
        .cloned()
        .ok_or_else(|| "peer_offline".to_string())?;

    let resume_from_chunk = if incoming.offer.kind == TransferKind::SingleFile {
        db(&app)
            .ok()
            .and_then(|s| s.get_checkpoint(&transfer_id).ok().flatten())
            .map(|last| last + 1)
            .unwrap_or(0)
    } else {
        0
    };

    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
    write_frame(
        &mut send,
        &WireMessage::Accept(TransferAccept {
            transfer_id: incoming.offer.transfer_id,
            resume_from_chunk,
        }),
    )
    .await?;

    persist_and_emit_transfer_update(
        &app,
        &incoming.peer_pk,
        &incoming.offer,
        &transfer_id,
        &incoming.message_id,
        "transferring",
        calc_percent(
            resume_from_chunk.saturating_mul(incoming.offer.chunk_size as u64),
            incoming.offer.total_bytes,
        ),
        None,
        None,
    );

    let incoming_map = state.incoming_offers.clone();
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let _wakelock = WakeLockGuard::acquire();
        let offer = incoming.offer;
        let peer_pk = incoming.peer_pk;
        let msg_id = incoming.message_id;
        let mut last_pct: u8 = 255;

        let res = match offer.kind {
            TransferKind::SingleFile => {
                receive_file_chunks_with_progress(
                    &mut recv,
                    &final_target,
                    resume_from_chunk,
                    offer.chunk_size as usize,
                    offer.total_bytes,
                    offer.blake3_hash,
                    |done, total| {
                        let pct = calc_percent(done, total);
                        if pct != last_pct {
                            last_pct = pct;
                            let _ = app_clone.emit(
                                "p2p://transfer-progress",
                                TransferProgressEvent {
                                    peer_pk_hex: peer_pk.clone(),
                                    transfer_id: transfer_id.clone(),
                                    message_id: msg_id.clone(),
                                    progress: pct,
                                    transferred_bytes: done,
                                    total_bytes: total,
                                },
                            );
                        }
                    },
                    |chunk_idx| {
                        if let Ok(store) = db(&app_clone) {
                            let _ = store.update_checkpoint(&transfer_id, chunk_idx);
                        }
                    },
                )
                .await
            }
            TransferKind::DirectoryTar => {
                receive_directory_tar_chunks_with_progress(
                    &mut recv,
                    &final_target,
                    offer.total_bytes,
                    offer.blake3_hash,
                    |done, total| {
                        let pct = calc_percent(done, total);
                        if pct != last_pct {
                            last_pct = pct;
                            let _ = app_clone.emit(
                                "p2p://transfer-progress",
                                TransferProgressEvent {
                                    peer_pk_hex: peer_pk.clone(),
                                    transfer_id: transfer_id.clone(),
                                    message_id: msg_id.clone(),
                                    progress: pct,
                                    transferred_bytes: done,
                                    total_bytes: total,
                                },
                            );
                        }
                    },
                )
                .await
            }
        };

        let (ok, err_msg) = match &res {
            Ok(_) => (true, None),
            Err(e) => (false, Some(e.to_string())),
        };
        let _ = write_frame(
            &mut send,
            &WireMessage::TransferDone {
                transfer_id: offer.transfer_id,
                ok,
                error: err_msg.clone(),
            },
        )
        .await;
        let _ = send.finish();

        if ok {
            if let Ok(store) = db(&app_clone) {
                let _ = store.clear_checkpoint(&transfer_id);
            }
            incoming_map.lock().await.remove(&transfer_id);
            persist_and_emit_transfer_update(
                &app_clone,
                &peer_pk,
                &offer,
                &transfer_id,
                &msg_id,
                "completed",
                100,
                Some(final_target.to_string_lossy().into_owned()),
                None,
            );
        } else {
            persist_and_emit_transfer_update(
                &app_clone,
                &peer_pk,
                &offer,
                &transfer_id,
                &msg_id,
                "failed",
                0,
                None,
                err_msg,
            );
        }
    });

    Ok(())
}

/// Phase 2b (REJECT): Cancel transfer immediately and notify sender.
#[tauri::command]
pub async fn reject_file_transfer(
    app: AppHandle,
    state: State<'_, P2pState>,
    transfer_id: String,
) -> Result<(), String> {
    let incoming = {
        let mut guard = state.incoming_offers.lock().await;
        guard.remove(&transfer_id)
    }
    .ok_or_else(|| "transfer_not_found".to_string())?;

    persist_and_emit_transfer_update(
        &app,
        &incoming.peer_pk,
        &incoming.offer,
        &transfer_id,
        &incoming.message_id,
        "rejected",
        0,
        None,
        None,
    );

    if let Some(conn) = state.active_peers.lock().await.get(&incoming.peer_pk).cloned() {
        let tid_bytes = incoming.offer.transfer_id;
        tauri::async_runtime::spawn(async move {
            if let Ok((mut send, _recv)) = conn.open_bi().await {
                let _ = write_frame(
                    &mut send,
                    &WireMessage::Reject(TransferReject {
                        transfer_id: tid_bytes,
                    }),
                )
                .await;
                let _ = send.finish();
            }
        });
    }
    Ok(())
}

/// Debug-only E2E dialog path queue helper. Returns `Ok(None)` in release builds.
#[tauri::command]
pub fn consume_e2e_dialog_path() -> Result<Option<String>, String> {
    #[cfg(debug_assertions)]
    {
        if let Ok(queue_path) = std::env::var("MIKAN_E2E_DIALOG_QUEUE") {
            let p = Path::new(queue_path.trim());
            if p.exists() {
                let content = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
                let mut lines: Vec<&str> = content
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                if !lines.is_empty() {
                    let first = lines.remove(0).to_string();
                    let rest = if lines.is_empty() {
                        String::new()
                    } else {
                        format!("{}\n", lines.join("\n"))
                    };
                    std::fs::write(p, rest).map_err(|e| e.to_string())?;
                    return Ok(Some(first));
                }
            }
        }
    }
    Ok(None)
}

#[tauri::command(async)]
pub fn prepare_file_offer(file_path: String) -> Result<TransferOffer, String> {
    build_offer_from_path(Path::new(&file_path))
}

#[tauri::command]
pub fn check_receive_space(dest_dir: String, required_bytes: u64) -> Result<bool, String> {
    let avail = available_disk_space(Path::new(&dest_dir)).map_err(|e| e.to_string())?;
    Ok(avail >= required_bytes)
}

// ───────────────────────── Network & P2P Node ─────────────────────────

#[derive(serde::Serialize)]
pub struct RelayCheckResult {
    pub url: String,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(serde::Serialize)]
pub struct NetworkDiagnosis {
    #[serde(flatten)]
    pub nat: NatDiagnosis,
    pub relays: Vec<RelayCheckResult>,
}

#[tauri::command]
pub async fn diagnose_network(state: State<'_, P2pState>) -> Result<NetworkDiagnosis, String> {
    let relays = state.nostr_relays.lock().await.clone();
    let mut set = tokio::task::JoinSet::new();
    for url in relays {
        set.spawn(async move {
            let res = tokio::time::timeout(
                std::time::Duration::from_secs(4),
                crate::core_signaling::connect_relay_ws(&url),
            )
            .await;
            match res {
                Ok(Ok(_)) => RelayCheckResult { url, ok: true, error: None },
                Ok(Err(e)) => RelayCheckResult { url, ok: false, error: Some(e.to_string()) },
                Err(_) => RelayCheckResult { url, ok: false, error: Some("timeout".to_string()) },
            }
        });
    }
    let mut relay_results = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(r) = res {
            relay_results.push(r);
        }
    }
    let nat = tauri::async_runtime::spawn_blocking(diagnose_nat)
        .await
        .map_err(|e| e.to_string())?;
    Ok(NetworkDiagnosis { nat, relays: relay_results })
}


