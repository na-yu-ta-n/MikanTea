//! QUIC transport, STUN NAT diagnostics, UPnP (igd-next), mDNS local discovery,
//! and Ed25519 challenge-response mutual authentication.

use crate::core_crypto::{parse_pk_hex, verify_domain_signature, NodeIdentity};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

const STUN_SERVERS: &[&str] = &[
    "stun.l.google.com:19302",
    "stun1.l.google.com:19302",
    "stun2.l.google.com:19302",
    "stun.cloudflare.com:3478",
    "stun.nextcloud.com:443",
];

const AUTH_SIG_DOMAIN: &[u8] = b"MikanTeaParty-Auth-v1";
pub const CHAT_SIG_DOMAIN: &[u8] = b"MikanTeaParty-Chat-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NatType {
    OpenOrFullCone,
    RestrictedCone,
    Symmetric,
    UdpBlocked,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NatDiagnosis {
    pub nat_type: NatType,
    pub mapped_addrs: Vec<String>,
    pub can_direct_p2p: bool,
    pub advice: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConnectionStrategy {
    LanMdns,
    DirectQuic,
    // Future: TurnRelayFallback (intentionally omitted in MVP)
}

/// Minimal RFC 5389 STUN Binding Request to probe NAT mapping behavior using an existing socket.
fn query_stun_mapped_addr(socket: &UdpSocket, server: &str) -> Option<SocketAddr> {
    use std::net::ToSocketAddrs;
    let addr = server
        .to_socket_addrs()
        .ok()?
        .find(|a| a.is_ipv4())?;

    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    req[4..8].copy_from_slice(&0x2112A442u32.to_be_bytes());
    let tx_id: [u8; 12] = rand::random();
    req[8..20].copy_from_slice(&tx_id);

    socket.send_to(&req, addr).ok()?;
    let mut buf = [0u8; 512];
    let (len, _) = socket.recv_from(&mut buf).ok()?;
    if len < 20 || buf[0..2] != [0x01, 0x01] || buf[8..20] != tx_id {
        return None;
    }

    let mut pos = 20;
    while pos + 4 <= len {
        let attr_type = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let attr_len = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) as usize;
        pos += 4;
        if pos + attr_len > len {
            break;
        }
        if attr_type == 0x0020 && attr_len >= 8 && buf[pos + 1] == 0x01 {
            let port = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) ^ 0x2112;
            let mut ip_bytes = [0u8; 4];
            for i in 0..4 {
                ip_bytes[i] = buf[pos + 4 + i] ^ buf[4 + i];
            }
            return Some(SocketAddr::new(IpAddr::from(ip_bytes), port));
        }
        pos += (attr_len + 3) & !3;
    }
    None
}

/// Probe public STUN servers on the given UDP socket and return `(NatType, unique_external_addrs)`.
pub fn probe_nat_on_socket(socket: &UdpSocket) -> (NatType, Vec<SocketAddr>) {
    let prev_timeout = socket.read_timeout().ok().flatten();
    let _ = socket.set_read_timeout(Some(Duration::from_millis(900)));

    let mut all_responses = Vec::new();
    let mut unique = Vec::new();
    for srv in STUN_SERVERS {
        if let Some(addr) = query_stun_mapped_addr(socket, srv) {
            all_responses.push(addr);
            if !unique.contains(&addr) {
                unique.push(addr);
            }
            if all_responses.len() >= 2 && unique.len() >= 2 {
                break;
            }
        }
    }

    let _ = socket.set_read_timeout(prev_timeout);

    if all_responses.is_empty() {
        return (NatType::UdpBlocked, unique);
    }
    let all_same_port = all_responses.windows(2).all(|w| w[0].port() == w[1].port());
    let nat_type = if all_responses.len() >= 2 && !all_same_port {
        NatType::Symmetric
    } else {
        NatType::RestrictedCone
    };
    (nat_type, unique)
}

/// Probe public STUN servers on the given UDP socket and return unique external SocketAddrs.
pub fn probe_stun_on_socket(socket: &UdpSocket) -> Vec<SocketAddr> {
    probe_nat_on_socket(socket).1
}

/// Send lightweight UDP hole-punching packets from the shared local socket before QUIC connect.
pub fn punch_udp_hole(socket: &UdpSocket, remote_addr: SocketAddr) {
    if remote_addr.ip().is_loopback() {
        return;
    }
    let packet = [0x4D, 0x4B, 0x50, 0x00]; // "MKP\0"
    let _ = socket.send_to(&packet, remote_addr);
    let _ = socket.send_to(&packet, remote_addr);
}

/// Determine an honest, actionable failure reason code when direct P2P cannot be established.
pub fn diagnose_connection_failure(
    local_nat: NatType,
    local_ipv6: bool,
    local_upnp: bool,
    peer_nat: Option<NatType>,
    peer_ipv6: Option<bool>,
) -> Option<&'static str> {
    if local_nat == NatType::UdpBlocked {
        return Some("udp_blocked");
    }
    if peer_nat == Some(NatType::UdpBlocked) {
        return Some("peer_udp_blocked");
    }
    if local_nat == NatType::Symmetric
        && peer_nat == Some(NatType::Symmetric)
        && !local_upnp
        && !(local_ipv6 && peer_ipv6.unwrap_or(false))
    {
        return Some("both_symmetric");
    }
    None
}

/// Enumerate local interface IP addresses for LAN & same-machine P2P connectivity.
pub fn collect_local_addrs(port: u16) -> Vec<SocketAddr> {
    let mut addrs = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            let ip = iface.ip();
            if let IpAddr::V6(v6) = ip {
                if v6.is_unicast_link_local() {
                    continue;
                }
            }
            let sock = SocketAddr::new(ip, port);
            if !addrs.contains(&sock) {
                addrs.push(sock);
            }
        }
    }
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    if !addrs.contains(&loopback) {
        addrs.push(loopback);
    }
    addrs
}

/// Diagnose NAT type using multiple public STUN servers and return actionable user advice.
pub fn diagnose_nat() -> NatDiagnosis {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
        return NatDiagnosis {
            nat_type: NatType::Unknown,
            mapped_addrs: vec![],
            can_direct_p2p: false,
            advice: "UDPソケットのバインドに失敗しました。OSのファイアウォール設定を確認してください。".to_string(),
        };
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(1200)));

    let mut mapped = Vec::new();
    for srv in STUN_SERVERS {
        if let Some(addr) = query_stun_mapped_addr(&socket, srv) {
            mapped.push(addr);
        }
    }

    if mapped.is_empty() {
        return NatDiagnosis {
            nat_type: NatType::UdpBlocked,
            mapped_addrs: vec![],
            can_direct_p2p: false,
            advice: "UDP通信が遮断されています。VPNをオフにするか、別のWi-Fi/テザリングへ切り替えてください。".to_string(),
        };
    }

    let all_same_port = mapped.windows(2).all(|w| w[0].port() == w[1].port());
    let nat_type = if mapped.len() >= 2 && !all_same_port {
        NatType::Symmetric
    } else {
        NatType::RestrictedCone
    };

    let (can_direct_p2p, advice) = match nat_type {
        NatType::Symmetric => (
            true,
            "Symmetric NATが検出されました。相手もSymmetric NATの場合は直接接続できないため、片方を自宅Wi-Fiへ切り替えるかVPNをオフにしてください。".to_string(),
        ),
        _ => (
            true,
            "P2P直接接続が可能なネットワーク環境です。".to_string(),
        ),
    };

    NatDiagnosis {
        nat_type,
        mapped_addrs: mapped.into_iter().map(|a| a.to_string()).collect(),
        can_direct_p2p,
        advice,
    }
}

/// Attempt UPnP UDP port mapping via `igd-next` (best-effort, non-fatal if router disables UPnP).
pub async fn try_upnp_port_map(local_port: u16) -> Option<SocketAddr> {
    let local_v4 = collect_local_addrs(local_port)
        .into_iter()
        .find(|a| a.is_ipv4() && !a.ip().is_loopback())?;

    let gateway = tokio::time::timeout(
        Duration::from_secs(2),
        igd_next::aio::tokio::search_gateway(Default::default()),
    )
    .await
    .ok()?
    .ok()?;

    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        gateway.add_port(
            igd_next::PortMappingProtocol::UDP,
            local_port,
            local_v4,
            3600,
            "MikanTeaParty",
        ),
    )
    .await;

    let ext_ip = tokio::time::timeout(Duration::from_secs(2), gateway.get_external_ip())
        .await
        .ok()?
        .ok()?;
    Some(SocketAddr::new(ext_ip, local_port))
}

const MDNS_SERVICE_TYPE: &str = "_mikanteaparty._udp.local.";

/// Start mDNS service advertisement for zero-config LAN peer discovery.
pub fn start_mdns_service(public_key_hex: &str, port: u16) -> Option<mdns_sd::ServiceDaemon> {
    let mdns = mdns_sd::ServiceDaemon::new().ok()?;
    let instance_name = &public_key_hex[..12.min(public_key_hex.len())];
    let host_name = format!("{}.local.", instance_name);
    let props = [("pk", public_key_hex)];
    let info = mdns_sd::ServiceInfo::new(
        MDNS_SERVICE_TYPE,
        instance_name,
        &host_name,
        "",
        port,
        &props[..],
    )
    .ok()?
    .enable_addr_auto();
    let _ = mdns.register(info);
    Some(mdns)
}

/// Browse the local LAN via mDNS and notify `on_found(peer_pk_hex, addrs)` whenever a peer resolves.
pub fn browse_mdns_peers<F>(mdns: &mdns_sd::ServiceDaemon, my_pk_hex: String, on_found: F)
where
    F: Fn(String, Vec<SocketAddr>) + Send + 'static,
{
    let Ok(receiver) = mdns.browse(MDNS_SERVICE_TYPE) else {
        return;
    };
    std::thread::spawn(move || {
        while let Ok(event) = receiver.recv() {
            if let mdns_sd::ServiceEvent::ServiceResolved(info) = event {
                let Some(pk) = info.get_property_val_str("pk") else {
                    continue;
                };
                let pk_lower = pk.to_lowercase();
                if pk_lower == my_pk_hex {
                    continue;
                }
                let port = info.get_port();
                let mut addrs: Vec<SocketAddr> = info
                    .get_addresses()
                    .iter()
                    .filter(|ip| !ip.is_loopback())
                    .map(|ip| SocketAddr::new(*ip, port))
                    .collect();
                if !addrs.is_empty() {
                    // Prefer IPv4 on LAN first, or keep deterministic order
                    addrs.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });
                    on_found(pk_lower, addrs);
                }
            }
        }
    });
}

/// TLS certificate verifier that defers peer identity authentication to the
/// Ed25519 challenge-response handshake immediately after QUIC connection setup.
#[derive(Debug)]
struct SkipServerVerification;

impl ServerCertVerifier for SkipServerVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ED25519,
            SignatureScheme::RSA_PSS_SHA256,
        ]
    }
}

/// Create a dual-role (server + client) QUIC endpoint bound to an existing `UdpSocket`.
/// Sharing the socket between STUN discovery and QUIC enables UDP hole punching.
pub fn create_quic_endpoint_from_socket(
    socket: UdpSocket,
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
) -> Result<quinn::Endpoint, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cert = CertificateDer::from(cert_der);
    let key = PrivateKeyDer::try_from(key_der)
        .map_err(|e| format!("Invalid private key DER: {e}"))?;

    let server_crypto = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS versions error: {e}"))?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(|e| format!("TLS server config error: {e}"))?;

    let server_config = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(server_crypto)
            .map_err(|e| format!("Quinn server crypto error: {e}"))?,
    ));

    let client_crypto = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS client versions error: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(SkipServerVerification))
        .with_no_client_auth();

    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(Duration::from_secs(10)));

    let mut client_config = quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(client_crypto)
            .map_err(|e| format!("Quinn client crypto error: {e}"))?,
    ));
    client_config.transport_config(Arc::new(transport));

    let runtime = quinn::default_runtime().ok_or("No async runtime found for quinn")?;
    let mut endpoint = quinn::Endpoint::new(
        quinn::EndpointConfig::default(),
        Some(server_config),
        socket,
        runtime,
    )
    .map_err(|e| format!("Failed to create QUIC endpoint: {e}"))?;

    endpoint.set_default_client_config(client_config);
    Ok(endpoint)
}

/// Probe local IPv6 availability (best-effort) for direct P2P without NAT.
pub fn probe_ipv6_capable() -> bool {
    UdpSocket::bind("[::]:0").is_ok()
}

/// Generate an ephemeral self-signed TLS 1.3 certificate for QUIC transport.
/// Application-layer peer authentication is performed via Ed25519 signatures.
pub fn generate_ephemeral_cert() -> Result<(Vec<u8>, Vec<u8>), String> {
    let cert = rcgen::generate_simple_self_signed(vec!["mikanteaparty.local".to_string()])
        .map_err(|e| format!("Cert generation failed: {e}"))?;
    let cert_der = cert.cert.der().to_vec();
    let key_der = cert.key_pair.serialize_der();
    Ok((cert_der, key_der))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthFrame {
    Hello {
        pubkey_hex: String,
        nonce_a: [u8; 32],
    },
    Challenge {
        pubkey_hex: String,
        nonce_b: [u8; 32],
        sig_over_a: Vec<u8>,
    },
    Verify {
        sig_over_b: Vec<u8>,
    },
    Ok,
    Reject(String),
}

fn auth_challenge_payload(nonce: &[u8; 32], peer_pk_bytes: &[u8; 32]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    buf.extend_from_slice(nonce);
    buf.extend_from_slice(peer_pk_bytes);
    buf
}

/// Mutual Ed25519 challenge-response handshake (Initiator / Client side).
pub async fn handshake_initiator(
    conn: &quinn::Connection,
    identity: &NodeIdentity,
    expected_peer_pk: &str,
) -> Result<String, String> {
    let expected_pk_bytes =
        parse_pk_hex(expected_peer_pk).map_err(|_| "Invalid expected peer key".to_string())?;
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;

    let nonce_a: [u8; 32] = rand::random();
    write_frame(
        &mut send,
        &AuthFrame::Hello {
            pubkey_hex: identity.public_key_hex(),
            nonce_a,
        },
    )
    .await?;

    let AuthFrame::Challenge {
        pubkey_hex,
        nonce_b,
        sig_over_a,
    } = read_frame::<AuthFrame>(&mut recv).await?
    else {
        return Err("Unexpected auth frame from responder".into());
    };

    if !pubkey_hex.eq_ignore_ascii_case(expected_peer_pk) {
        let _ = write_frame(&mut send, &AuthFrame::Reject("key_mismatch".into())).await;
        return Err("Peer public key does not match expected contact".into());
    }

    let payload_a = auth_challenge_payload(&nonce_a, &identity.public_key_bytes);
    if !verify_domain_signature(&pubkey_hex, AUTH_SIG_DOMAIN, &payload_a, &sig_over_a) {
        let _ = write_frame(&mut send, &AuthFrame::Reject("bad_sig".into())).await;
        return Err("Responder failed Ed25519 signature verification".into());
    }

    let payload_b = auth_challenge_payload(&nonce_b, &expected_pk_bytes);
    let sig_over_b = identity.sign_domain(AUTH_SIG_DOMAIN, &payload_b).to_vec();
    write_frame(&mut send, &AuthFrame::Verify { sig_over_b }).await?;
    let _ = send.finish();

    match read_frame::<AuthFrame>(&mut recv).await? {
        AuthFrame::Ok => Ok(pubkey_hex.to_lowercase()),
        AuthFrame::Reject(reason) => Err(format!("Peer rejected auth: {reason}")),
        _ => Err("Unexpected final auth frame".into()),
    }
}

/// Mutual Ed25519 challenge-response handshake (Responder / Server side).
pub async fn handshake_responder(
    conn: &quinn::Connection,
    identity: &NodeIdentity,
) -> Result<String, String> {
    let (mut send, mut recv) = conn.accept_bi().await.map_err(|e| e.to_string())?;

    let AuthFrame::Hello {
        pubkey_hex,
        nonce_a,
    } = read_frame::<AuthFrame>(&mut recv).await?
    else {
        return Err("Expected AuthFrame::Hello".into());
    };

    let peer_pk_bytes =
        parse_pk_hex(&pubkey_hex).map_err(|_| "Invalid peer public key in Hello".to_string())?;
    let nonce_b: [u8; 32] = rand::random();
    let payload_a = auth_challenge_payload(&nonce_a, &peer_pk_bytes);
    let sig_over_a = identity.sign_domain(AUTH_SIG_DOMAIN, &payload_a).to_vec();

    write_frame(
        &mut send,
        &AuthFrame::Challenge {
            pubkey_hex: identity.public_key_hex(),
            nonce_b,
            sig_over_a,
        },
    )
    .await?;

    let AuthFrame::Verify { sig_over_b } = read_frame::<AuthFrame>(&mut recv).await? else {
        return Err("Expected AuthFrame::Verify".into());
    };

    let payload_b = auth_challenge_payload(&nonce_b, &identity.public_key_bytes);
    if !verify_domain_signature(&pubkey_hex, AUTH_SIG_DOMAIN, &payload_b, &sig_over_b) {
        let _ = write_frame(&mut send, &AuthFrame::Reject("bad_sig".into())).await;
        let _ = send.finish();
        return Err("Initiator failed Ed25519 signature verification".into());
    }

    write_frame(&mut send, &AuthFrame::Ok).await?;
    let _ = send.finish();
    Ok(pubkey_hex.to_lowercase())
}

/// Wire-level message multiplexed over QUIC bidirectional streams.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WireMessage {
    ChatText {
        id: String,
        sender_pk_hex: String,
        text: String,
        timestamp: i64,
        signature_hex: String,
    },
    ChatAck {
        id: String,
    },
    Offer(crate::core_transfer::TransferOffer),
    OfferAck {
        transfer_id: [u8; 16],
    },
    Accept(crate::core_transfer::TransferAccept),
    Reject(crate::core_transfer::TransferReject),
    TransferDone {
        transfer_id: [u8; 16],
        ok: bool,
        error: Option<String>,
    },
    ProfileSync(crate::core_signaling::PublicProfile),
}

pub fn chat_signing_payload(id: &str, sender_pk_hex: &str, text: &str, timestamp: i64) -> Vec<u8> {
    serde_json::to_vec(&(id, sender_pk_hex, text, timestamp)).unwrap_or_default()
}

/// Write a length-prefixed postcard frame onto a QUIC send stream.
pub async fn write_frame<T: Serialize>(
    send: &mut quinn::SendStream,
    msg: &T,
) -> Result<(), String> {
    let bytes = postcard::to_allocvec(msg).map_err(|e| e.to_string())?;
    let len = (bytes.len() as u32).to_be_bytes();
    send.write_all(&len).await.map_err(|e| e.to_string())?;
    send.write_all(&bytes).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Read a length-prefixed postcard frame from a QUIC receive stream.
pub async fn read_frame<T: for<'de> Deserialize<'de>>(
    recv: &mut quinn::RecvStream,
) -> Result<T, String> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| e.to_string())?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > 16 * 1024 * 1024 {
        return Err("Frame exceeds 16 MiB limit".to_string());
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
    postcard::from_bytes(&buf).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_crypto::{decode_hex, encode_hex};

    #[tokio::test]
    async fn test_quic_mutual_auth_and_signed_chat_roundtrip() {
        let (alice, _) = NodeIdentity::generate().unwrap();
        let (bob, _) = NodeIdentity::generate().unwrap();
        let (mallory, _) = NodeIdentity::generate().unwrap();

        let (cert_a, key_a) = generate_ephemeral_cert().unwrap();
        let (cert_b, key_b) = generate_ephemeral_cert().unwrap();

        let sock_a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sock_b = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr_b = sock_b.local_addr().unwrap();

        let ep_a = create_quic_endpoint_from_socket(sock_a, cert_a, key_a).unwrap();
        let ep_b = create_quic_endpoint_from_socket(sock_b, cert_b, key_b).unwrap();

        let bob_pk = bob.public_key_hex();
        let alice_pk = alice.public_key_hex();

        let server_task = tokio::spawn(async move {
            for _ in 0..2 {
                let incoming = ep_b.accept().await.unwrap();
                let conn = incoming.await.unwrap();
                if let Ok(authed_pk) = handshake_responder(&conn, &bob).await {
                    assert_eq!(authed_pk, alice_pk);
                    let (mut send, mut recv) = conn.accept_bi().await.unwrap();
                    let msg = read_frame::<WireMessage>(&mut recv).await.unwrap();
                    match msg {
                        WireMessage::ChatText {
                            id,
                            sender_pk_hex,
                            text,
                            timestamp,
                            signature_hex,
                        } => {
                            assert_eq!(sender_pk_hex, authed_pk);
                            assert_eq!(text, "Hello via real QUIC!");
                            let sig = decode_hex(&signature_hex).unwrap();
                            let payload = chat_signing_payload(&id, &sender_pk_hex, &text, timestamp);
                            assert!(verify_domain_signature(&sender_pk_hex, CHAT_SIG_DOMAIN, &payload, &sig));
                            write_frame(&mut send, &WireMessage::ChatAck { id }).await.unwrap();
                            let _ = send.finish();
                            let _ = conn.closed().await;
                            break;
                        }
                        _ => panic!("Expected ChatText"),
                    }
                }
            }
        });

        let conn_a = ep_a
            .connect(addr_b, "mikanteaparty.local")
            .unwrap()
            .await
            .unwrap();

        // Wrong expected peer key must fail mutual auth
        let wrong_res = handshake_initiator(&conn_a, &alice, &mallory.public_key_hex()).await;
        assert!(wrong_res.is_err());

        // Reconnect with the real expected peer key
        let conn_a2 = ep_a
            .connect(addr_b, "mikanteaparty.local")
            .unwrap()
            .await
            .unwrap();
        let authed = handshake_initiator(&conn_a2, &alice, &bob_pk).await.unwrap();
        assert_eq!(authed, bob_pk);

        let msg_id = "msg-123".to_string();
        let ts = 1700000000i64;
        let payload = chat_signing_payload(&msg_id, &alice.public_key_hex(), "Hello via real QUIC!", ts);
        let sig_hex = encode_hex(&alice.sign_domain(CHAT_SIG_DOMAIN, &payload));
        let (mut send, mut recv) = conn_a2.open_bi().await.unwrap();
        write_frame(
            &mut send,
            &WireMessage::ChatText {
                id: msg_id.clone(),
                sender_pk_hex: alice.public_key_hex(),
                text: "Hello via real QUIC!".into(),
                timestamp: ts,
                signature_hex: sig_hex,
            },
        )
        .await
        .unwrap();
        let _ = send.finish();

        let ack = read_frame::<WireMessage>(&mut recv).await.unwrap();
        match ack {
            WireMessage::ChatAck { id } => assert_eq!(id, msg_id),
            _ => panic!("Expected ChatAck"),
        }
        conn_a2.close(0u32.into(), b"done");
        let _ = server_task.await;
    }
}
