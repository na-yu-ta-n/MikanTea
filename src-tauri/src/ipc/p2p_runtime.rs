use super::*;
use crate::core_crypto::{decode_hex, encode_hex, verify_domain_signature};
use crate::core_p2p::{
    chat_signing_payload, write_frame, WireMessage, CHAT_SIG_DOMAIN,
};
use crate::core_transfer::{
    send_directory_tar_chunks_with_progress, send_file_chunks_with_progress, TransferKind,
    WakeLockGuard,
};
use crate::storage::ChatMessageRecord;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use crate::core_p2p::{
    browse_mdns_peers, collect_local_addrs, create_quic_endpoint_from_socket,
    diagnose_connection_failure, generate_ephemeral_cert, handshake_initiator,
    handshake_responder, probe_ipv6_capable, probe_nat_on_socket, punch_udp_hole, read_frame,
    start_mdns_service, try_upnp_port_map, NatType,
};
use crate::core_signaling::{
    current_utc_day, derive_daily_topic_and_key, poll_nostr_relays, publish_to_nostr_relays,
    seal_peer_signal, unseal_peer_signal, PeerSignalPayload,
};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Mutex;
/// Flush any queued file offers (created while peer was offline) as soon as peer connects.
fn flush_queued_offers_for_peer(
    app: AppHandle,
    outgoing_offers: Arc<Mutex<HashMap<String, OutgoingOffer>>>,
    peer_pk: String,
    conn: quinn::Connection,
) {
    tauri::async_runtime::spawn(async move {
        let pending: Vec<(String, OutgoingOffer)> = {
            let mut guard = outgoing_offers.lock().await;
            let mut list = Vec::new();
            for (tid, out) in guard.iter_mut() {
                if out.peer_pk == peer_pk && !out.offer_sent {
                    out.offer_sent = true;
                    list.push((tid.clone(), out.clone()));
                }
            }
            list
        };
        for (tid_hex, out) in pending {
            if let Ok((mut send, mut recv)) = conn.open_bi().await {
                if write_frame(&mut send, &WireMessage::Offer(out.offer.clone()))
                    .await
                    .is_ok()
                {
                    let _ = send.finish();
                    let _ = tokio::time::timeout(
                        Duration::from_secs(10),
                        read_frame::<WireMessage>(&mut recv),
                    )
                    .await;
                    persist_and_emit_transfer_update(
                        &app,
                        &peer_pk,
                        &out.offer,
                        &tid_hex,
                        &out.message_id,
                        "offered",
                        0,
                        None,
                        None,
                    );
                }
            }
        }
    });
}

/// Register an authenticated peer connection and handle incoming streams concurrently.
fn spawn_peer_loop(
    app: AppHandle,
    active_peers: Arc<Mutex<HashMap<String, quinn::Connection>>>,
    outgoing_offers: Arc<Mutex<HashMap<String, OutgoingOffer>>>,
    incoming_offers: Arc<Mutex<HashMap<String, IncomingOffer>>>,
    peer_pk: String,
    conn: quinn::Connection,
) {
    tauri::async_runtime::spawn(async move {
        let conn_id = conn.stable_id();
        {
            let mut guard = active_peers.lock().await;
            guard.insert(peer_pk.clone(), conn.clone());
        }
        let _ = app.emit(
            "p2p://peer-status",
            PeerStatusEvent {
                pk: peer_pk.clone(),
                online: true,
            },
        );
        let _ = app.emit(
            "p2p://peer-diag",
            PeerDiagEvent {
                pk: peer_pk.clone(),
                reason: None,
            },
        );

        flush_queued_offers_for_peer(
            app.clone(),
            outgoing_offers.clone(),
            peer_pk.clone(),
            conn.clone(),
        );

        {
            let app_p = app.clone();
            let conn_p = conn.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(store) = db(&app_p) {
                    if let Some(profile) = store.get_setting("profile").ok().flatten().and_then(|j| serde_json::from_str::<crate::core_signaling::PublicProfile>(&j).ok()) {
                        if let Ok((mut send, _)) = conn_p.open_bi().await {
                            let _ = write_frame(&mut send, &WireMessage::ProfileSync(profile)).await;
                            let _ = send.finish();
                        }
                    }
                }
            });
        }

        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
            let app_s = app.clone();
            let peer_s = peer_pk.clone();
            let out_s = outgoing_offers.clone();
            let in_s = incoming_offers.clone();

            tauri::async_runtime::spawn(async move {
                let Ok(msg) = read_frame::<WireMessage>(&mut recv).await else {
                    return;
                };
                match msg {
                    WireMessage::ChatText {
                        id,
                        sender_pk_hex,
                        text,
                        timestamp,
                        signature_hex,
                    } => {
                        let sender_matches = sender_pk_hex.eq_ignore_ascii_case(&peer_s);
                        let sig_ok = decode_hex(&signature_hex)
                            .map(|sig| {
                                let payload =
                                    chat_signing_payload(&id, &sender_pk_hex, &text, timestamp);
                                verify_domain_signature(
                                    &sender_pk_hex,
                                    CHAT_SIG_DOMAIN,
                                    &payload,
                                    &sig,
                                )
                            })
                            .unwrap_or(false);

                        if sender_matches && sig_ok {
                            let rec = ChatMessageRecord {
                                id: id.clone(),
                                peer_pk_hex: peer_s.clone(),
                                sender_is_self: false,
                                kind: "text".into(),
                                body: text,
                                status: "received".into(),
                                timestamp,
                            };
                            if let Ok(store) = db(&app_s) {
                                let _ = store.insert_message(&rec);
                            }
                            let _ = write_frame(&mut send, &WireMessage::ChatAck { id }).await;
                            let _ = send.finish();
                            let _ = app_s.emit("p2p://chat", &rec);
                        }
                    }
                    WireMessage::Offer(offer) => {
                        let tid_hex = encode_hex(&offer.transfer_id);
                        let msg_id = uuid::Uuid::new_v4().to_string();
                        let card = FileCardJson::from_offer(&offer, &tid_hex, "pending");
                        let Ok(body_json) = serde_json::to_string(&card) else {
                            return;
                        };
                        let rec = ChatMessageRecord {
                            id: msg_id.clone(),
                            peer_pk_hex: peer_s.clone(),
                            sender_is_self: false,
                            kind: "file".into(),
                            body: body_json,
                            status: "received".into(),
                            timestamp: now_millis(),
                        };
                        if let Ok(store) = db(&app_s) {
                            let _ = store.insert_message(&rec);
                        }
                        {
                            let mut guard = in_s.lock().await;
                            guard.insert(
                                tid_hex,
                                IncomingOffer {
                                    peer_pk: peer_s,
                                    offer: offer.clone(),
                                    message_id: msg_id,
                                },
                            );
                        }
                        let _ = write_frame(
                            &mut send,
                            &WireMessage::OfferAck {
                                transfer_id: offer.transfer_id,
                            },
                        )
                        .await;
                        let _ = send.finish();
                        let _ = app_s.emit("p2p://chat", &rec);
                    }
                    WireMessage::Reject(rej) => {
                        let tid_hex = encode_hex(&rej.transfer_id);
                        let maybe_out = {
                            let mut guard = out_s.lock().await;
                            if guard.get(&tid_hex).map(|o| o.peer_pk == peer_s).unwrap_or(false) {
                                guard.remove(&tid_hex)
                            } else {
                                None
                            }
                        };
                        if let Some(out) = maybe_out {
                            persist_and_emit_transfer_update(
                                &app_s,
                                &peer_s,
                                &out.offer,
                                &tid_hex,
                                &out.message_id,
                                "rejected",
                                0,
                                None,
                                None,
                            );
                        }
                    }
                    WireMessage::Accept(acc) => {
                        let tid_hex = encode_hex(&acc.transfer_id);
                        let maybe_out = {
                            let guard = out_s.lock().await;
                            guard.get(&tid_hex).filter(|o| o.peer_pk == peer_s).cloned()
                        };
                        let Some(out) = maybe_out else {
                            return;
                        };
                        let _wakelock = WakeLockGuard::acquire();

                        persist_and_emit_transfer_update(
                            &app_s,
                            &peer_s,
                            &out.offer,
                            &tid_hex,
                            &out.message_id,
                            "transferring",
                            calc_percent(
                                acc.resume_from_chunk.saturating_mul(out.offer.chunk_size as u64),
                                out.offer.total_bytes,
                            ),
                            None,
                            None,
                        );

                        let mut last_pct: u8 = 255;
                        let send_res = match out.offer.kind {
                            TransferKind::SingleFile => {
                                send_file_chunks_with_progress(
                                    &out.source_path,
                                    out.offer.transfer_id,
                                    out.offer.chunk_size as usize,
                                    acc.resume_from_chunk,
                                    out.offer.total_bytes,
                                    &mut send,
                                    |done, total| {
                                        let pct = calc_percent(done, total);
                                        if pct != last_pct {
                                            last_pct = pct;
                                            let _ = app_s.emit(
                                                "p2p://transfer-progress",
                                                TransferProgressEvent {
                                                    peer_pk_hex: peer_s.clone(),
                                                    transfer_id: tid_hex.clone(),
                                                    message_id: out.message_id.clone(),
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
                            TransferKind::DirectoryTar => {
                                send_directory_tar_chunks_with_progress(
                                    &out.source_path,
                                    out.offer.transfer_id,
                                    out.offer.chunk_size as usize,
                                    out.offer.total_bytes,
                                    &mut send,
                                    |done, total| {
                                        let pct = calc_percent(done, total);
                                        if pct != last_pct {
                                            last_pct = pct;
                                            let _ = app_s.emit(
                                                "p2p://transfer-progress",
                                                TransferProgressEvent {
                                                    peer_pk_hex: peer_s.clone(),
                                                    transfer_id: tid_hex.clone(),
                                                    message_id: out.message_id.clone(),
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
                        let _ = send.finish();

                        if send_res.is_ok() {
                            if let Ok(Ok(WireMessage::TransferDone { ok, error, .. })) =
                                tokio::time::timeout(
                                    Duration::from_secs(30),
                                    read_frame::<WireMessage>(&mut recv),
                                )
                                .await
                            {
                                if ok {
                                    out_s.lock().await.remove(&tid_hex);
                                    persist_and_emit_transfer_update(
                                        &app_s,
                                        &peer_s,
                                        &out.offer,
                                        &tid_hex,
                                        &out.message_id,
                                        "completed",
                                        100,
                                        None,
                                        None,
                                    );
                                    return;
                                } else {
                                    persist_and_emit_transfer_update(
                                        &app_s,
                                        &peer_s,
                                        &out.offer,
                                        &tid_hex,
                                        &out.message_id,
                                        "failed",
                                        0,
                                        None,
                                        error,
                                    );
                                    return;
                                }
                            }
                        }
                        persist_and_emit_transfer_update(
                            &app_s,
                            &peer_s,
                            &out.offer,
                            &tid_hex,
                            &out.message_id,
                            "failed",
                            0,
                            None,
                            send_res.err().map(|e| e.to_string()),
                        );
                    }
                    WireMessage::ProfileSync(p) => {
                        if let Ok(store) = db(&app_s) {
                            if let Ok(Some(mut existing)) = store.get_contact(&peer_s) {
                                let new_name: String = if p.display_name.trim().is_empty() {
                                    "?".into()
                                } else {
                                    p.display_name.chars().take(40).collect()
                                };
                                let new_avatar = sanitize_avatar_data_url(p.avatar_data_url);
                                let new_status: String = p.status_text.chars().take(80).collect();
                                let new_bio: String = p.bio.chars().take(300).collect();
                                if existing.display_name != new_name
                                    || existing.avatar_data_url != new_avatar
                                    || existing.status_text != new_status
                                    || existing.bio != new_bio
                                {
                                    existing.display_name = new_name;
                                    existing.avatar_data_url = new_avatar;
                                    existing.status_text = new_status;
                                    existing.bio = new_bio;
                                    if store.upsert_contact(&existing).is_ok() {
                                        let _ = app_s.emit("p2p://peer-profile", existing);
                                    }
                                }
                            }
                        }
                    }
                    WireMessage::ChatAck { .. }
                    | WireMessage::OfferAck { .. }
                    | WireMessage::TransferDone { .. } => {}
                }
            });
        }

        let mut removed = false;
        {
            let mut guard = active_peers.lock().await;
            if let Some(cur) = guard.get(&peer_pk) {
                if cur.stable_id() == conn_id {
                    guard.remove(&peer_pk);
                    removed = true;
                }
            }
        }
        if removed {
            let _ = app.emit(
                "p2p://peer-status",
                PeerStatusEvent {
                    pk: peer_pk,
                    online: false,
                },
            );
        }
    });
}

#[tauri::command]
pub async fn start_p2p_node(
    app: AppHandle,
    state: State<'_, P2pState>,
    public_key_hex: String,
    udp_port: Option<u16>,
    forwarded_port: Option<u16>,
) -> Result<u16, String> {
    if let Some(prev_stop) = state.stop_flag.lock().await.take() {
        prev_stop.store(true, Ordering::SeqCst);
        state.reconnect_wake.notify_waiters();
    }
    if let Some(old) = state.endpoint.lock().await.take() {
        old.close(0u32.into(), b"restart");
    }
    let stop_flag = Arc::new(AtomicBool::new(false));
    *state.stop_flag.lock().await = Some(stop_flag.clone());
    state.active_peers.lock().await.clear();
    state.addrs_ready.store(false, Ordering::SeqCst);
    state.gathered_addrs.lock().await.clear();

    let (cert_der, key_der) = generate_ephemeral_cert()?;
    let bind_addr: SocketAddr = format!("0.0.0.0:{}", udp_port.unwrap_or(0))
        .parse()
        .map_err(|e| format!("Invalid bind port: {e}"))?;
    let udp_socket = UdpSocket::bind(bind_addr).map_err(|_| {
        if udp_port.is_some() {
            "port_unavailable".to_string()
        } else {
            "socket_bind_failed".to_string()
        }
    })?;
    let port = udp_socket.local_addr().map_err(|e| e.to_string())?.port();
    let probe_socket = udp_socket.try_clone().map_err(|e| e.to_string())?;
    let punch_socket = udp_socket.try_clone().map_err(|e| e.to_string())?;
    *state.punch_socket.lock().await = Some(punch_socket.try_clone().map_err(|e| e.to_string())?);

    // Probe STUN BEFORE handing the socket to quinn, otherwise quinn's recv loop steals STUN replies.
    let (nat_type, stun_res) =
        tauri::async_runtime::spawn_blocking(move || probe_nat_on_socket(&probe_socket))
            .await
            .unwrap_or((NatType::Unknown, Vec::new()));

    if let Ok(store) = db(&app) {
        *state.nostr_relays.lock().await = load_relays_from_store(&store);
    }

    let endpoint = create_quic_endpoint_from_socket(udp_socket, cert_der, key_der)?;
    *state.endpoint.lock().await = Some(endpoint.clone());
    *state.local_port.lock().await = Some(port);

    let mdns_daemon = start_mdns_service(&public_key_hex, port);
    if let Some(ref daemon) = mdns_daemon {
        let lan_map = state.lan_discovered_addrs.clone();
        let wake = state.reconnect_wake.clone();
        browse_mdns_peers(daemon, public_key_hex.to_lowercase(), move |pk, addrs| {
            if let Ok(mut guard) = lan_map.try_lock() {
                guard.insert(pk, addrs);
                wake.notify_one();
            }
        });
    }
    *state.mdns.lock().await = mdns_daemon;

    let gathered_ref = state.gathered_addrs.clone();
    let local_nat_ref = state.local_nat.clone();
    let ready_ref = state.addrs_ready.clone();
    let notify_ref = state.addrs_notify.clone();
    tauri::async_runtime::spawn(async move {
        let mut list: Vec<String> = Vec::new();
        let ipv6_ok = probe_ipv6_capable();

        if let Some(fp) = forwarded_port.filter(|p| *p > 0) {
            for a in &stun_res {
                let s = SocketAddr::new(a.ip(), fp).to_string();
                if !list.contains(&s) {
                    list.push(s);
                }
            }
        }
        for a in stun_res {
            let s = a.to_string();
            if !list.contains(&s) {
                list.push(s);
            }
        }
        let mut upnp_ok = false;
        if let Some(upnp_addr) = try_upnp_port_map(port).await {
            upnp_ok = true;
            let s = upnp_addr.to_string();
            if !list.contains(&s) {
                list.push(s);
            }
        }
        for a in collect_local_addrs(port) {
            let s = a.to_string();
            if !list.contains(&s) {
                list.push(s);
            }
        }
        *local_nat_ref.lock().await = (nat_type, ipv6_ok, upnp_ok);
        *gathered_ref.lock().await = list;
        ready_ref.store(true, Ordering::SeqCst);
        notify_ref.notify_waiters();
    });

    // Background Nostr ephemeral signaling task (publishes encrypted addrs & polls peers)
    {
        let app_sig = app.clone();
        let stop_sig = stop_flag.clone();
        let relays_sig = state.nostr_relays.clone();
        let gathered_sig = state.gathered_addrs.clone();
        let local_nat_sig = state.local_nat.clone();
        let ready_sig = state.addrs_ready.clone();
        let notify_sig = state.addrs_notify.clone();
        let peers_sig = state.active_peers.clone();
        let peer_nat_sig = state.peer_nat_info.clone();
        let punch_sig = punch_socket.try_clone().ok();
        let wake_sig = state.reconnect_wake.clone();

        tauri::async_runtime::spawn(async move {
            if !ready_sig.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(Duration::from_secs(6), notify_sig.notified()).await;
            }
            while !stop_sig.load(Ordering::SeqCst) {
                let relays = relays_sig.lock().await.clone();
                let contacts = db(&app_sig)
                    .and_then(|s| s.list_contacts().map_err(|e| e.to_string()))
                    .unwrap_or_default();

                if !relays.is_empty() && !contacts.is_empty() {
                    if let Ok(identity) = load_identity_from_keychain() {
                        let my_addrs = gathered_sig.lock().await.clone();
                        let (nat_type, ipv6_capable, _) = *local_nat_sig.lock().await;
                        let day = current_utc_day();
                        let signal = PeerSignalPayload {
                            sender_pk_hex: identity.public_key_hex(),
                            addrs: my_addrs,
                            nat_type,
                            ipv6_capable,
                            timestamp: now_secs().max(0) as u64,
                        };

                        for contact in contacts {
                            if stop_sig.load(Ordering::SeqCst) {
                                break;
                            }
                            let Ok(secret) =
                                identity.derive_x25519_shared_secret(&contact.public_key_hex)
                            else {
                                continue;
                            };
                            if let Ok(env) = seal_peer_signal(&secret, day, &signal) {
                                let _ = publish_to_nostr_relays(&relays, &env).await;
                            }
                            if peers_sig.lock().await.contains_key(&contact.public_key_hex) {
                                continue;
                            }
                            let (topic_id, _) = derive_daily_topic_and_key(&secret, day);
                            let envs = poll_nostr_relays(&relays, &encode_hex(&topic_id)).await;
                            for env in envs {
                                if let Ok(peer_sig) = unseal_peer_signal(&secret, day, &env) {
                                    if !peer_sig
                                        .sender_pk_hex
                                        .eq_ignore_ascii_case(&contact.public_key_hex)
                                    {
                                        continue;
                                    }
                                    peer_nat_sig.lock().await.insert(
                                        contact.public_key_hex.clone(),
                                        (peer_sig.nat_type, peer_sig.ipv6_capable),
                                    );
                                    if !peer_sig.addrs.is_empty() {
                                        let mut updated = contact.clone();
                                        updated.addrs = peer_sig.addrs.clone();
                                        if let Ok(store) = db(&app_sig) {
                                            let _ = store.upsert_contact(&updated);
                                        }
                                        if let Some(ref sock) = punch_sig {
                                            for raw in &peer_sig.addrs {
                                                if let Ok(addr) = raw.parse::<SocketAddr>() {
                                                    punch_udp_hole(sock, addr);
                                                }
                                            }
                                        }
                                        wake_sig.notify_one();
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }

                for _ in 0..30 {
                    if stop_sig.load(Ordering::SeqCst) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        });
    }

    let ep_accept = endpoint.clone();
    let app_accept = app.clone();
    let peers_accept = state.active_peers.clone();
    let out_accept = state.outgoing_offers.clone();
    let in_accept = state.incoming_offers.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(incoming) = ep_accept.accept().await {
            let app_h = app_accept.clone();
            let peers_h = peers_accept.clone();
            let out_h = out_accept.clone();
            let in_h = in_accept.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(conn) = incoming.await {
                    if let Ok(identity) = load_identity_from_keychain() {
                        if let Ok(authed_pk) = handshake_responder(&conn, &identity).await {
                            spawn_peer_loop(app_h, peers_h, out_h, in_h, authed_pk, conn);
                        } else {
                            conn.close(1u32.into(), b"auth_failed");
                        }
                    }
                }
            });
        }
    });

    let ep_connect = endpoint;
    let app_connect = app;
    let peers_connect = state.active_peers.clone();
    let out_connect = state.outgoing_offers.clone();
    let in_connect = state.incoming_offers.clone();
    let lan_connect = state.lan_discovered_addrs.clone();
    let local_nat_connect = state.local_nat.clone();
    let peer_nat_connect = state.peer_nat_info.clone();
    let punch_connect = punch_socket;
    let wake_connect = state.reconnect_wake.clone();
    let stop_connect = stop_flag;
    tauri::async_runtime::spawn(async move {
        while !stop_connect.load(Ordering::SeqCst) {
            let contacts = db(&app_connect)
                .and_then(|s| s.list_contacts().map_err(|e| e.to_string()))
                .unwrap_or_default();
            if let Ok(identity) = load_identity_from_keychain() {
                for contact in contacts {
                    if stop_connect.load(Ordering::SeqCst) {
                        break;
                    }
                    let pk = contact.public_key_hex.clone();
                    if peers_connect.lock().await.contains_key(&pk) {
                        continue;
                    }

                    // Priority 1: mDNS LAN addresses; Priority 2: stored candidates (LAN/IPv6/UPnP/STUN)
                    let mut candidates: Vec<SocketAddr> = lan_connect
                        .lock()
                        .await
                        .get(&pk)
                        .cloned()
                        .unwrap_or_default();
                    for raw_addr in contact.addrs {
                        if let Ok(addr) = raw_addr.parse::<SocketAddr>() {
                            if !candidates.contains(&addr) {
                                candidates.push(addr);
                            }
                        }
                    }

                    for addr in &candidates {
                        punch_udp_hole(&punch_connect, *addr);
                    }
                    let mut connected = false;
                    for addr in candidates {
                        punch_udp_hole(&punch_connect, addr);
                        let Ok(connecting) = ep_connect.connect(addr, "mikanteaparty.local") else {
                            continue;
                        };
                        if let Ok(Ok(conn)) =
                            tokio::time::timeout(Duration::from_millis(1500), connecting).await
                        {
                            if let Ok(authed_pk) =
                                handshake_initiator(&conn, &identity, &pk).await
                            {
                                spawn_peer_loop(
                                    app_connect.clone(),
                                    peers_connect.clone(),
                                    out_connect.clone(),
                                    in_connect.clone(),
                                    authed_pk,
                                    conn,
                                );
                                connected = true;
                                break;
                            } else {
                                conn.close(1u32.into(), b"auth_failed");
                            }
                        }
                    }

                    if !connected {
                        let (l_nat, l_v6, l_upnp) = *local_nat_connect.lock().await;
                        let p_info = peer_nat_connect.lock().await.get(&pk).copied();
                        let reason = diagnose_connection_failure(
                            l_nat,
                            l_v6,
                            l_upnp,
                            p_info.map(|x| x.0),
                            p_info.map(|x| x.1),
                        );
                        if let Some(r) = reason {
                            let _ = app_connect.emit(
                                "p2p://peer-diag",
                                PeerDiagEvent {
                                    pk,
                                    reason: Some(r.to_string()),
                                },
                            );
                        }
                    }
                }
            }
            if stop_connect.load(Ordering::SeqCst) {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = wake_connect.notified() => {}
            }
        }
    });

    Ok(port)
}
