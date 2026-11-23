//! End-to-end encryption: X25519 key agreement + AES-256-GCM frames.
//!
//! Each device generates a keypair at sign-in and publishes only the public
//! key. A frame is sealed to the recipient's public key, so the relay (and
//! anyone watching it) sees ciphertext only.

use aes_gcm::aead::{Aead, OsRng};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use aes_gcm::aead::rand_core::RngCore;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use x25519_dalek::{PublicKey, StaticSecret};

const NONCE_LEN: usize = 12;

#[derive(Clone)]
pub struct Keypair {
    secret: StaticSecret,
    public: [u8; 32],
}

impl Keypair {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        Self::from_secret_bytes(bytes)
    }

    pub fn from_secret_bytes(bytes: [u8; 32]) -> Self {
        let secret = StaticSecret::from(bytes);
        let public = PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }

    pub fn public_b64(&self) -> String {
        B64.encode(self.public)
    }

    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret.to_bytes()
    }

    pub fn secret_b64(&self) -> String {
        B64.encode(self.secret_bytes())
    }

    pub fn from_secret_b64(text: &str) -> anyhow::Result<Self> {
        let bytes = B64.decode(text.trim())?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad connect secret: expected 32 bytes"))?;
        Ok(Self::from_secret_bytes(arr))
    }

    /// The symmetric key shared with a peer's public key.
    fn shared_key(&self, peer_public: &[u8; 32]) -> [u8; 32] {
        let theirs = PublicKey::from(*peer_public);
        *self.secret.diffie_hellman(&theirs).as_bytes()
    }

    fn cipher(&self, peer_public_b64: &str) -> anyhow::Result<Aes256Gcm> {
        let raw = B64.decode(peer_public_b64.trim())?;
        let peer: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad peer public key: expected 32 bytes"))?;
        Aes256Gcm::new_from_slice(&self.shared_key(&peer)).map_err(|e| anyhow::anyhow!("key: {e}"))
    }

    /// Seal `plain` to a recipient public key (base64).
    pub fn encrypt(&self, recipient_public_b64: &str, plain: &[u8]) -> anyhow::Result<String> {
        let cipher = self.cipher(recipient_public_b64)?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher.encrypt(nonce, plain).map_err(|e| anyhow::anyhow!("encrypt: {e}"))?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(B64.encode(out))
    }

    /// Open a frame sent to us by a sender public key (base64).
    pub fn decrypt(&self, sender_public_b64: &str, ciphertext_b64: &str) -> anyhow::Result<Vec<u8>> {
        let cipher = self.cipher(sender_public_b64)?;
        let raw = B64.decode(ciphertext_b64.trim())?;
        if raw.len() <= NONCE_LEN {
            anyhow::bail!("ciphertext too short");
        }
        let (nonce, ct) = raw.split_at(NONCE_LEN);
        cipher
            .decrypt(Nonce::from_slice(nonce), ct)
            .map_err(|e| anyhow::anyhow!("decrypt: {e}"))
    }
}

impl std::fmt::Debug for Keypair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the secret.
        f.debug_struct("Keypair").field("public", &self.public_b64()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let alice = Keypair::generate();
        let bob = Keypair::generate();
        let msg = b"hello from the relay";
        let ct = alice.encrypt(&bob.public_b64(), msg).unwrap();
        assert_eq!(bob.decrypt(&alice.public_b64(), &ct).unwrap(), msg);
    }

    #[test]
    fn third_party_cannot_open_a_frame() {
        let alice = Keypair::generate();
        let bob = Keypair::generate();
        let eve = Keypair::generate();
        let ct = alice.encrypt(&bob.public_b64(), b"secret").unwrap();
        assert!(bob.decrypt(&eve.public_b64(), &ct).is_err());
        assert!(eve.decrypt(&alice.public_b64(), &ct).is_err());
    }

    #[test]
    fn secret_round_trips_through_base64() {
        let kp = Keypair::generate();
        let restored = Keypair::from_secret_b64(&kp.secret_b64()).unwrap();
        assert_eq!(kp.public_b64(), restored.public_b64());
    }

    #[test]
    fn short_ciphertext_is_rejected() {
        let kp = Keypair::generate();
        let peer = Keypair::generate();
        assert!(kp.decrypt(&peer.public_b64(), &B64.encode([0u8; 4])).is_err());
    }

    #[test]
    fn debug_hides_the_secret() {
        let kp = Keypair::generate();
        let text = format!("{kp:?}");
        assert!(text.contains("Keypair"));
        assert!(!text.contains(&kp.secret_b64()));
    }
}
