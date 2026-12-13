//! Serverless ephemeral signaling:
//! - Ed25519-signed offline invite tickets
//! - X25519 + UTC-date daily-rotating ephemeral topics
//! - NIP-01 signed ephemeral events (kind 20004) over public or self-hosted Nostr relays

use crate::core_crypto::{decode_hex, encode_hex, verify_domain_signature, NodeIdentity};
use crate::core_p2p::NatType;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use futures_util::{SinkExt, StreamExt};
use k256::schnorr::signature::hazmat::PrehashSigner;
use k256::schnorr::SigningKey as SchnorrSigningKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
};

pub async fn connect_relay_ws(
    url: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    tokio_tungstenite::tungstenite::Error,
> {
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
            .parse()
            .unwrap(),
    );
    connect_async(req).await
}

/// Default public Nostr relays used for ephemeral, zero-server peer online discovery.
pub const DEFAULT_NOSTR_RELAYS: &[&str] = &[
    "wss://relay.damus.io",
    "wss://nos.lol",
    "wss://relay.primal.net",
];

pub fn default_nostr_relays() -> Vec<String> {
    DEFAULT_NOSTR_RELAYS.iter().map(|s| (*s).to_string()).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalingEnvelope {
    pub topic_hex: String,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSignalPayload {
    pub sender_pk_hex: String,
    pub addrs: Vec<String>,
    pub nat_type: NatType,
    pub ipv6_capable: bool,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PublicProfile {
    pub display_name: String,
    pub avatar_data_url: Option<String>,
    pub status_text: String,
    pub bio: String,
}

const TICKET_PREFIX: &str = "mikan1:";
const TICKET_MAX_BYTES: usize = 64 * 1024;
const INVITE_SIG_DOMAIN: &[u8] = b"MikanTeaParty-Invite-v1";

/// Invite ticket exchanged out-of-band (copy & paste / QR).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteTicket {
    pub public_key_hex: String,
    pub addrs: Vec<String>,
    pub created_at: u64,
    pub profile: PublicProfile,
    pub signature_hex: String,
}

fn invite_signing_payload(
    pk_hex: &str,
    addrs: &[String],
    created_at: u64,
    profile: &PublicProfile,
) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&(pk_hex, addrs, created_at, profile)).map_err(|e| e.to_string())
}

impl InviteTicket {
    pub fn sign(
        identity: &NodeIdentity,
        addrs: Vec<String>,
        profile: PublicProfile,
    ) -> Result<Self, String> {
        let public_key_hex = identity.public_key_hex();
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let payload = invite_signing_payload(&public_key_hex, &addrs, created_at, &profile)?;
        let sig = identity.sign_domain(INVITE_SIG_DOMAIN, &payload);
        Ok(Self {
            public_key_hex,
            addrs,
            created_at,
            profile,
            signature_hex: encode_hex(&sig),
        })
    }

    pub fn encode(&self) -> Result<String, String> {
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        Ok(format!("{TICKET_PREFIX}{}", URL_SAFE_NO_PAD.encode(json)))
    }

    pub fn decode_and_verify(raw: &str) -> Result<Self, String> {
        let body = raw
            .trim()
            .strip_prefix(TICKET_PREFIX)
            .ok_or("invalid_code")?;
        if body.len() > TICKET_MAX_BYTES * 2 {
            return Err("invalid_code".into());
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| "invalid_code".to_string())?;
        let ticket: Self =
            serde_json::from_slice(&bytes).map_err(|_| "invalid_code".to_string())?;
        let pk_ok = ticket.public_key_hex.len() == 64
            && ticket.public_key_hex.chars().all(|c| c.is_ascii_hexdigit());
        if !pk_ok {
            return Err("invalid_code".into());
        }
        let sig_bytes =
            decode_hex(&ticket.signature_hex).map_err(|_| "invalid_signature".to_string())?;
        let payload = invite_signing_payload(
            &ticket.public_key_hex,
            &ticket.addrs,
            ticket.created_at,
            &ticket.profile,
        )?;
        if !verify_domain_signature(
            &ticket.public_key_hex,
            INVITE_SIG_DOMAIN,
            &payload,
            &sig_bytes,
        ) {
            return Err("invalid_signature".into());
        }
        Ok(ticket)
    }
}

pub fn current_utc_day() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Derive a daily-rotating `(topic_id, encryption_key)` pair from the X25519 shared secret
/// and the UTC day. Relays only see opaque rotating topic hashes.
pub fn derive_daily_topic_and_key(shared_secret: &[u8; 32], utc_day: u64) -> ([u8; 32], [u8; 32]) {
    let mut t_hasher = blake3::Hasher::new_derive_key("MikanTeaParty-NostrTopic-v1");
    t_hasher.update(shared_secret);
    t_hasher.update(&utc_day.to_be_bytes());

    let mut k_hasher = blake3::Hasher::new_derive_key("MikanTeaParty-NostrEnc-v1");
    k_hasher.update(shared_secret);
    k_hasher.update(&utc_day.to_be_bytes());

    (*t_hasher.finalize().as_bytes(), *k_hasher.finalize().as_bytes())
}

/// Encrypt a `PeerSignalPayload` using the daily X25519-derived encryption key.
pub fn seal_peer_signal(
    shared_secret: &[u8; 32],
    utc_day: u64,
    payload: &PeerSignalPayload,
) -> Result<SignalingEnvelope, String> {
    let (topic_id, enc_key) = derive_daily_topic_and_key(shared_secret, utc_day);
    let plaintext = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let nonce_bytes: [u8; 12] = rand::random();
    let cipher = ChaCha20Poly1305::new_from_slice(&enc_key).map_err(|e| e.to_string())?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_slice())
        .map_err(|_| "Signaling encryption failed".to_string())?;
    Ok(SignalingEnvelope {
        topic_hex: encode_hex(&topic_id),
        nonce: nonce_bytes,
        ciphertext,
    })
}

/// Decrypt a received `SignalingEnvelope` into `PeerSignalPayload`.
pub fn unseal_peer_signal(
    shared_secret: &[u8; 32],
    utc_day: u64,
    env: &SignalingEnvelope,
) -> Result<PeerSignalPayload, String> {
    let (_topic_id, enc_key) = derive_daily_topic_and_key(shared_secret, utc_day);
    let cipher = ChaCha20Poly1305::new_from_slice(&enc_key).map_err(|e| e.to_string())?;
    let pt = cipher
        .decrypt(Nonce::from_slice(&env.nonce), env.ciphertext.as_slice())
        .map_err(|_| "Signaling decryption failed".to_string())?;
    serde_json::from_slice(&pt).map_err(|e| e.to_string())
}

/// Build a valid NIP-01 signed ephemeral event (`kind: 20004`) using a one-time
/// disposable secp256k1 key so relays cannot correlate messages to the peer's Ed25519 identity.
pub fn build_signed_nostr_event(envelope: &SignalingEnvelope) -> Result<serde_json::Value, String> {
    let sk = SchnorrSigningKey::random(&mut rand::thread_rng());
    let pubkey_hex = encode_hex(&sk.verifying_key().to_bytes());
    let created_at = now_unix_secs();
    let kind: u64 = 20004;
    let tags = serde_json::json!([["t", envelope.topic_hex]]);
    let content = serde_json::to_string(envelope).map_err(|e| e.to_string())?;

    let canonical = serde_json::to_string(&serde_json::json!([
        0,
        pubkey_hex,
        created_at,
        kind,
        tags,
        content
    ]))
    .map_err(|e| e.to_string())?;

    let digest = Sha256::digest(canonical.as_bytes());
    let sig: k256::schnorr::Signature = sk
        .sign_prehash(&digest)
        .map_err(|e| format!("Schnorr sign failed: {e}"))?;

    Ok(serde_json::json!({
        "id": encode_hex(&digest),
        "pubkey": pubkey_hex,
        "created_at": created_at,
        "kind": kind,
        "tags": tags,
        "content": content,
        "sig": encode_hex(&sig.to_bytes()),
    }))
}

/// Publish an encrypted signaling envelope to configured Nostr relays (best-effort across all reachable relays).
pub async fn publish_to_nostr_relays(
    relays: &[String],
    envelope: &SignalingEnvelope,
) -> Vec<String> {
    let Ok(event) = build_signed_nostr_event(envelope) else {
        return Vec::new();
    };
    let req_frame = serde_json::json!(["EVENT", event]).to_string();
    let mut published = Vec::new();

    for relay in relays {
        let url = relay.trim();
        if url.is_empty() {
            continue;
        }
        if let Ok(Ok((mut ws, _))) =
            tokio::time::timeout(Duration::from_secs(3), connect_relay_ws(url)).await
        {
            if ws.send(Message::Text(req_frame.clone().into())).await.is_ok() {
                let _ = tokio::time::timeout(Duration::from_millis(800), ws.next()).await;
                let _ = ws.close(None).await;
                published.push(url.to_string());
            }
        }
    }
    published
}

/// Query configured Nostr relays for ephemeral signaling envelopes matching `topic_hex`.
pub async fn poll_nostr_relays(relays: &[String], topic_hex: &str) -> Vec<SignalingEnvelope> {
    let sub_id = format!("mikan-{}", &topic_hex[..8.min(topic_hex.len())]);
    let sub_req = serde_json::json!(["REQ", sub_id, {
        "kinds": [20004],
        "#t": [topic_hex],
        "limit": 10
    }])
    .to_string();

    let mut found = Vec::new();
    for relay in relays {
        let url = relay.trim();
        if url.is_empty() {
            continue;
        }
        if let Ok(Ok((mut ws, _))) =
            tokio::time::timeout(Duration::from_secs(3), connect_relay_ws(url)).await
        {
            if ws.send(Message::Text(sub_req.clone().into())).await.is_ok() {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                while let Ok(Some(Ok(msg))) =
                    tokio::time::timeout_at(deadline, ws.next()).await
                {
                    let Message::Text(txt) = msg else { continue };
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt) {
                        if val.get(0).and_then(|v| v.as_str()) == Some("EOSE") {
                            break;
                        }
                        if val.get(0).and_then(|v| v.as_str()) == Some("EVENT") {
                            if let Some(content) = val
                                .get(2)
                                .and_then(|e| e.get("content"))
                                .and_then(|c| c.as_str())
                            {
                                if let Ok(env) = serde_json::from_str::<SignalingEnvelope>(content)
                                {
                                    if env.topic_hex == topic_hex {
                                        found.push(env);
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = ws.close(None).await;
                if !found.is_empty() {
                    break;
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[test]
    fn invite_ticket_signed_roundtrip_and_tamper_rejected() {
        let (alice, _) = NodeIdentity::generate().unwrap();
        let t = InviteTicket::sign(
            &alice,
            vec!["1.2.3.4:5000".into()],
            PublicProfile {
                display_name: "みかん".into(),
                avatar_data_url: None,
                status_text: "hi".into(),
                bio: String::new(),
            },
        )
        .unwrap();
        let code = t.encode().unwrap();
        assert!(code.starts_with("mikan1:"));
        let back = InviteTicket::decode_and_verify(&code).unwrap();
        assert_eq!(back.profile.display_name, "みかん");
        assert_eq!(back.addrs, vec!["1.2.3.4:5000".to_string()]);
        assert!(InviteTicket::decode_and_verify("garbage").is_err());

        let mut tampered = t.clone();
        tampered.addrs = vec!["6.6.6.6:9999".into()];
        let bad_code = tampered.encode().unwrap();
        assert_eq!(
            InviteTicket::decode_and_verify(&bad_code).unwrap_err(),
            "invalid_signature"
        );
    }

    #[test]
    fn ephemeral_topic_rotates_daily_and_is_symmetric() {
        let (alice, _) = NodeIdentity::generate().unwrap();
        let (bob, _) = NodeIdentity::generate().unwrap();
        let s_ab = alice.derive_x25519_shared_secret(&bob.public_key_hex()).unwrap();
        let s_ba = bob.derive_x25519_shared_secret(&alice.public_key_hex()).unwrap();

        assert_eq!(
            derive_daily_topic_and_key(&s_ab, 20435),
            derive_daily_topic_and_key(&s_ba, 20435)
        );
        assert_ne!(
            derive_daily_topic_and_key(&s_ab, 20435),
            derive_daily_topic_and_key(&s_ab, 20436)
        );
    }

    #[tokio::test]
    async fn test_nostr_ephemeral_signaling_over_local_relay() {
        let (alice, _) = NodeIdentity::generate().unwrap();
        let (bob, _) = NodeIdentity::generate().unwrap();
        let (mallory, _) = NodeIdentity::generate().unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let relay_url = format!("ws://127.0.0.1:{port}");
        let stored_events: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let store_srv = stored_events.clone();

        let relay_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let store = store_srv.clone();
                while let Some(Ok(msg)) = ws.next().await {
                    let Message::Text(txt) = msg else { continue };
                    let val: serde_json::Value = serde_json::from_str(&txt).unwrap();
                    match val.get(0).and_then(|v| v.as_str()) {
                        Some("EVENT") => {
                            let ev = val[1].clone();
                            let id = ev["id"].as_str().unwrap_or("").to_string();
                            store.lock().await.push(ev);
                            let _ = ws
                                .send(Message::Text(serde_json::json!(["OK", id, true, ""]).to_string().into()))
                                .await;
                            break;
                        }
                        Some("REQ") => {
                            let sub = val[1].as_str().unwrap_or("sub");
                            let tag_filter = val[2]["#t"][0].as_str().unwrap_or("");
                            for ev in store.lock().await.iter() {
                                if ev["tags"][0][1].as_str() == Some(tag_filter) {
                                    let _ = ws
                                        .send(Message::Text(serde_json::json!(["EVENT", sub, ev]).to_string().into()))
                                        .await;
                                }
                            }
                            let _ = ws
                                .send(Message::Text(serde_json::json!(["EOSE", sub]).to_string().into()))
                                .await;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        });

        let day = current_utc_day();
        let secret_ab = alice.derive_x25519_shared_secret(&bob.public_key_hex()).unwrap();
        let signal = PeerSignalPayload {
            sender_pk_hex: alice.public_key_hex(),
            addrs: vec!["203.0.113.5:41000".into(), "192.168.1.10:41000".into()],
            nat_type: NatType::RestrictedCone,
            ipv6_capable: true,
            timestamp: 1700000000,
        };
        let env = seal_peer_signal(&secret_ab, day, &signal).unwrap();
        let relays = vec![relay_url];
        let published = publish_to_nostr_relays(&relays, &env).await;
        assert_eq!(published.len(), 1);

        let secret_ba = bob.derive_x25519_shared_secret(&alice.public_key_hex()).unwrap();
        let (topic_id, _) = derive_daily_topic_and_key(&secret_ba, day);
        let received = poll_nostr_relays(&relays, &encode_hex(&topic_id)).await;
        assert_eq!(received.len(), 1);

        let decoded = unseal_peer_signal(&secret_ba, day, &received[0]).unwrap();
        assert_eq!(decoded.sender_pk_hex, alice.public_key_hex());
        assert_eq!(decoded.addrs, signal.addrs);
        assert_eq!(decoded.nat_type, NatType::RestrictedCone);

        // Mallory cannot decrypt
        let secret_mb = mallory.derive_x25519_shared_secret(&alice.public_key_hex()).unwrap();
        assert!(unseal_peer_signal(&secret_mb, day, &received[0]).is_err());

        let _ = relay_task.await;
    }
}
