//! End-to-end encryption: X25519 key exchange + AES-GCM frames.
//!
//! Each device generates a keypair at sign-in and publishes only the public
//! key to the relay. Frames are encrypted to the recipient's public key, so
//! the relay (and anyone observing it) sees only ciphertext.

use aes_gcm::aead::{Aead, OsRng};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rand::RngCore;
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Clone)]
pub struct Keypair {
    secret: StaticSecret,
    pub public: [u8; 32],
}

impl Keypair {
    pub fn generate() -> Self {
        let secret = StaticSecret::from(<[u8; 32]>::try_from(
            (0..32).map(|_| rand::thread_rng().next_u32() as u8).collect::<Vec<_>>(),
        ).unwrap());
        let public = PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }

    pub fn public_b64(&self) -> String {
        B64.encode(self.public)
    }

    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret.to_bytes()
    }

    pub fn from_secret_bytes(bytes: [u8; 32]) -> Self {
        let secret = StaticSecret::from(bytes);
        let public = PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }

    /// Derive a symmetric key shared with a recipient's public key.
    fn shared_key(&self, recipient_public: &[u8; 32]) -> [u8; 32] {
        let theirs = PublicKey::from(*recipient_public);
        let shared = self.secret.diffie_hellman(&theirs);
        *shared.as_bytes()
    }

    /// Encrypt `plain` to a recipient public key (base64).
    pub fn encrypt(&self, recipient_public_b64: &str, plain: &[u8]) -> anyhow::Result<String> {
        let recipient: [u8; 32] = B64.decode(recipient_public_b64)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad recipient public key"))?;
        let key = self.shared_key(&recipient);
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow::anyhow!("key: {e}"))?;
        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(nonce, plain)
            .map_err(|e| anyhow::anyhow!("encrypt: {e}"))?;
        let mut out = nonce_bytes.to_vec();
        out.extend(ct);
        Ok(B64.encode(out))
    }

    /// Decrypt a frame sent to us by a sender public key (base64).
    pub fn decrypt(&self, sender_public_b64: &str, ciphertext_b64: &str) -> anyhow::Result<Vec<u8>> {
        let sender: [u8; 32] = B64.decode(sender_public_b64)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad sender public key"))?;
        let key = self.shared_key(&sender);
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow::anyhow!("key: {e}"))?;
        let raw = B64.decode(ciphertext_b64)?;
        if raw.len() < 12 {
            anyhow::bail!("ciphertext too short");
        }
        let (nonce, ct) = raw.split_at(12);
        cipher
            .decrypt(Nonce::from_slice(nonce), ct)
            .map_err(|e| anyhow::anyhow!("decrypt: {e}"))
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
        let plain = bob.decrypt(&alice.public_b64(), &ct).unwrap();
        assert_eq!(plain, msg);
    }

    #[test]
    fn wrong_sender_cannot_decrypt() {
        let alice = Keypair::generate();
        let bob = Keypair::generate();
        let eve = Keypair::generate();
        let ct = alice.encrypt(&bob.public_b64(), b"secret").unwrap();
        assert!(bob.decrypt(&eve.public_b64(), &ct).is_err());
    }
}
