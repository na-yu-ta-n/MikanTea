//! Cryptographic identity, BIP-39 mnemonic recovery, safety number emojis,
//! and password-protected key backup.

use argon2::Argon2;
use bip39::{Language, Mnemonic};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("Invalid mnemonic phrase: {0}")]
    InvalidMnemonic(String),
    #[error("Key derivation failed")]
    KeyDerivation,
    #[error("Encryption failed")]
    Encryption,
    #[error("Decryption failed (wrong password or corrupted backup)")]
    Decryption,
    #[error("Invalid key length")]
    InvalidKeyLength,
}

/// 64-emoji table for human-verifiable MITM protection (6 bits per emoji).
const SAFETY_EMOJIS: [&str; 64] = [
    "🍊", "🍵", "🦊", "🐼", "🌸", "🌊", "🔥", "⭐",
    "🌙", "☀️", "🍀", "🍁", "🍎", "🍇", "🍋", "🍓",
    "🐬", "🦉", "🐢", "🦋", "🐝", "🐙", "🐳", "🦄",
    "🏔️", "🌋", "🏝️", "🌈", "⚡", "❄️", "💧", "🌪️",
    "🚀", "⛵", "🚲", "🚂", "🛸", "⚓", "🧭", "🔑",
    "🔒", "🛡️", "💎", "🔔", "🎵", "🎨", "📚", "💡",
    "🧩", "🎲", "🎯", "🏆", "🎈", "🎁", "🏮", "🎐",
    "🥐", "🍙", "🍣", "🍡", "🍰", "☕", "🧃", "🍯",
];

/// Local node identity backed by an Ed25519 keypair.
/// Secret material is zeroized on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct NodeIdentity {
    signing_key_bytes: [u8; 32],
    #[zeroize(skip)]
    pub public_key_bytes: [u8; 32],
}

impl NodeIdentity {
    /// Generate a brand-new random identity and return `(NodeIdentity, 12-word mnemonic)`.
    pub fn generate() -> Result<(Self, String), CryptoError> {
        let mut entropy = [0u8; 16]; // 128 bits -> 12 words
        rand::thread_rng().fill_bytes(&mut entropy);
        let mnemonic = Mnemonic::from_entropy_in(Language::English, &entropy)
            .map_err(|e| CryptoError::InvalidMnemonic(e.to_string()))?;
        entropy.zeroize();

        let identity = Self::from_mnemonic(&mnemonic.to_string())?;
        Ok((identity, mnemonic.to_string()))
    }

    /// Deterministically derive the Ed25519 identity from a 12-word BIP-39 mnemonic.
    pub fn from_mnemonic(phrase: &str) -> Result<Self, CryptoError> {
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, phrase)
            .map_err(|e| CryptoError::InvalidMnemonic(e.to_string()))?;
        let seed = mnemonic.to_seed("");
        // Domain-separated BLAKE3 derivation to 32-byte Ed25519 seed
        let mut hasher = blake3::Hasher::new_derive_key("MikanTeaParty-Ed25519-Identity-v1");
        hasher.update(&seed);
        let mut key_bytes = [0u8; 32];
        hasher.finalize_xof().fill(&mut key_bytes);

        let signing_key = SigningKey::from_bytes(&key_bytes);
        let verifying_key: VerifyingKey = signing_key.verifying_key();

        Ok(Self {
            signing_key_bytes: key_bytes,
            public_key_bytes: verifying_key.to_bytes(),
        })
    }

    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&self.signing_key_bytes)
    }

    pub fn public_key_hex(&self) -> String {
        encode_hex(&self.public_key_bytes)
    }

    /// Sign `domain || 0x00 || payload` with this identity's Ed25519 signing key.
    pub fn sign_domain(&self, domain: &[u8], payload: &[u8]) -> [u8; 64] {
        let mut buf = Vec::with_capacity(domain.len() + 1 + payload.len());
        buf.extend_from_slice(domain);
        buf.push(0);
        buf.extend_from_slice(payload);
        self.signing_key().sign(&buf).to_bytes()
    }

    /// Derive a 32-byte X25519 ECDH shared secret with a peer's Ed25519 public key.
    pub fn derive_x25519_shared_secret(
        &self,
        peer_ed25519_pk_hex: &str,
    ) -> Result<[u8; 32], CryptoError> {
        let peer_bytes = parse_pk_hex(peer_ed25519_pk_hex)?;
        let peer_vk = VerifyingKey::from_bytes(&peer_bytes)
            .map_err(|_| CryptoError::InvalidKeyLength)?;
        let peer_x25519 = x25519_dalek::PublicKey::from(peer_vk.to_montgomery().to_bytes());
        let my_x25519 = x25519_dalek::StaticSecret::from(self.signing_key().to_scalar_bytes());
        Ok(*my_x25519.diffie_hellman(&peer_x25519).as_bytes())
    }
}

pub fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn decode_hex(hex: &str) -> Result<Vec<u8>, CryptoError> {
    if hex.len() % 2 != 0 {
        return Err(CryptoError::InvalidKeyLength);
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let byte = u8::from_str_radix(&hex[i..i + 2], 16)
            .map_err(|_| CryptoError::InvalidKeyLength)?;
        out.push(byte);
    }
    Ok(out)
}

pub fn parse_pk_hex(hex: &str) -> Result<[u8; 32], CryptoError> {
    let bytes = decode_hex(hex)?;
    if bytes.len() != 32 {
        return Err(CryptoError::InvalidKeyLength);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Verify an Ed25519 signature over `domain || 0x00 || payload`.
pub fn verify_domain_signature(
    pk_hex: &str,
    domain: &[u8],
    payload: &[u8],
    sig_bytes: &[u8],
) -> bool {
    let Ok(pk_bytes) = parse_pk_hex(pk_hex) else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&pk_bytes) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(sig_bytes) else {
        return false;
    };
    let mut buf = Vec::with_capacity(domain.len() + 1 + payload.len());
    buf.extend_from_slice(domain);
    buf.push(0);
    buf.extend_from_slice(payload);
    vk.verify(&buf, &sig).is_ok()
}

/// Derive 4 safety emojis from two public keys (order-independent) for MITM verification.
pub fn compute_safety_emojis(pk_a: &[u8; 32], pk_b: &[u8; 32]) -> Vec<&'static str> {
    let (first, second) = if pk_a <= pk_b { (pk_a, pk_b) } else { (pk_b, pk_a) };
    let mut hasher = blake3::Hasher::new_derive_key("MikanTeaParty-SafetyNumber-v1");
    hasher.update(first);
    hasher.update(second);
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();

    (0..4)
        .map(|i| {
            let idx = (bytes[i] as usize) % SAFETY_EMOJIS.len();
            SAFETY_EMOJIS[idx]
        })
        .collect()
}

/// Password-protected key backup format for future device migration.
#[derive(Debug, Serialize, Deserialize)]
pub struct EncryptedKeyBackup {
    pub version: u8,
    pub salt: [u8; 16],
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

impl EncryptedKeyBackup {
    /// Encrypt secret bytes (the recovery phrase) using Argon2id + ChaCha20-Poly1305.
    pub fn seal(secret_bytes: &[u8], password: &str) -> Result<Self, CryptoError> {
        let mut salt = [0u8; 16];
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut nonce_bytes);

        let mut derived_key = [0u8; 32];
        Argon2::default()
            .hash_password_into(password.as_bytes(), &salt, &mut derived_key)
            .map_err(|_| CryptoError::KeyDerivation)?;

        let cipher = ChaCha20Poly1305::new_from_slice(&derived_key)
            .map_err(|_| CryptoError::Encryption)?;
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), secret_bytes)
            .map_err(|_| CryptoError::Encryption)?;

        derived_key.zeroize();

        Ok(Self {
            version: 1,
            salt,
            nonce: nonce_bytes,
            ciphertext,
        })
    }

    /// Decrypt backup into the original secret bytes.
    pub fn unseal(&self, password: &str) -> Result<Vec<u8>, CryptoError> {
        let mut derived_key = [0u8; 32];
        Argon2::default()
            .hash_password_into(password.as_bytes(), &self.salt, &mut derived_key)
            .map_err(|_| CryptoError::KeyDerivation)?;

        let cipher = ChaCha20Poly1305::new_from_slice(&derived_key)
            .map_err(|_| CryptoError::Decryption)?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&self.nonce), self.ciphertext.as_slice())
            .map_err(|_| CryptoError::Decryption)?;

        derived_key.zeroize();
        Ok(plaintext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonic_roundtrip_gives_same_identity() {
        let (id, phrase) = NodeIdentity::generate().unwrap();
        let restored = NodeIdentity::from_mnemonic(&phrase).unwrap();
        assert_eq!(id.public_key_bytes, restored.public_key_bytes);
    }

    #[test]
    fn encrypted_backup_roundtrip_and_wrong_password() {
        let (_, phrase) = NodeIdentity::generate().unwrap();
        let backup = EncryptedKeyBackup::seal(phrase.as_bytes(), "correct horse").unwrap();
        assert_eq!(backup.unseal("correct horse").unwrap(), phrase.as_bytes());
        assert!(backup.unseal("wrong").is_err());
    }

    #[test]
    fn safety_emojis_are_symmetric() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        let emojis = compute_safety_emojis(&a, &b);
        assert_eq!(emojis.len(), 4);
        assert_eq!(emojis, compute_safety_emojis(&b, &a));
    }

    #[test]
    fn domain_signature_roundtrip_and_tamper_detection() {
        let (alice, _) = NodeIdentity::generate().unwrap();
        let (bob, _) = NodeIdentity::generate().unwrap();
        let sig = alice.sign_domain(b"TestDomain-v1", b"hello");
        assert!(verify_domain_signature(&alice.public_key_hex(), b"TestDomain-v1", b"hello", &sig));
        assert!(!verify_domain_signature(&alice.public_key_hex(), b"TestDomain-v1", b"tampered", &sig));
        assert!(!verify_domain_signature(&alice.public_key_hex(), b"OtherDomain-v1", b"hello", &sig));
        assert!(!verify_domain_signature(&bob.public_key_hex(), b"TestDomain-v1", b"hello", &sig));
    }

    #[test]
    fn x25519_shared_secret_is_symmetric_and_unique() {
        let (alice, _) = NodeIdentity::generate().unwrap();
        let (bob, _) = NodeIdentity::generate().unwrap();
        let (mallory, _) = NodeIdentity::generate().unwrap();

        let s_ab = alice.derive_x25519_shared_secret(&bob.public_key_hex()).unwrap();
        let s_ba = bob.derive_x25519_shared_secret(&alice.public_key_hex()).unwrap();
        let s_am = alice.derive_x25519_shared_secret(&mallory.public_key_hex()).unwrap();

        assert_eq!(s_ab, s_ba);
        assert_ne!(s_ab, s_am);
    }
}
