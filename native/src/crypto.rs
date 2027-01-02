//! OpenPGP passphrase encryption for capsules (roadmap item).
//!
//! A capsule is serialized to its `.eml` bytes and stored as an armored
//! `.eml.asc` message encrypted with a passphrase (AES-256, SEIPD v1,
//! iterated+salted S2K). Everything happens offline through rPGP; no keyring,
//! no gpg binary, no network.

use pgp::composed::{Deserializable, Message};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::types::StringToKey;
use rand::rngs::StdRng;
use rand::SeedableRng;

/// Errors surfaced to the UI as localized toasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CryptoError {
    EmptyPassphrase,
    Encryption(String),
    Decryption(String),
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CryptoError::EmptyPassphrase => write!(f, "empty passphrase"),
            CryptoError::Encryption(err) => write!(f, "encryption failed: {err}"),
            CryptoError::Decryption(err) => write!(f, "decryption failed: {err}"),
        }
    }
}

/// Encrypt `plain` with a passphrase into an ASCII-armored OpenPGP message.
pub fn encrypt_to_armored(plain: &[u8], passphrase: &str) -> Result<String, CryptoError> {
    if passphrase.is_empty() {
        return Err(CryptoError::EmptyPassphrase);
    }
    let message = Message::new_literal_bytes("capsule.eml", plain);
    let mut rng = StdRng::from_entropy();
    let password = passphrase.to_string();
    let encrypted = message
        .encrypt_with_password_seipdv1(
            &mut rng,
            StringToKey::IteratedAndSalted {
                hash_alg: HashAlgorithm::SHA2_256,
                salt: rand::random(),
                count: 96,
            },
            SymmetricKeyAlgorithm::AES256,
            move || password.clone(),
        )
        .map_err(|err| CryptoError::Encryption(err.to_string()))?;
    encrypted
        .to_armored_string(Default::default())
        .map_err(|err| CryptoError::Encryption(err.to_string()))
}

/// Decrypt an armored message produced by [`encrypt_to_armored`].
pub fn decrypt_from_armored(armored: &str, passphrase: &str) -> Result<Vec<u8>, CryptoError> {
    if passphrase.is_empty() {
        return Err(CryptoError::EmptyPassphrase);
    }
    let password = passphrase.to_string();
    let (message, _headers) = Message::from_string(armored.trim())
        .map_err(|err| CryptoError::Decryption(err.to_string()))?;
    let decrypted = message
        .decrypt_with_password(move || password.clone())
        .map_err(|_| CryptoError::Decryption("wrong passphrase or corrupted data".into()))?;
    decrypted
        .get_content()
        .map_err(|err| CryptoError::Decryption(err.to_string()))?
        .ok_or_else(|| CryptoError::Decryption("message carries no literal data".into()))
}

/// Best-effort wipe of a secret string (a passphrase) before its heap buffer
/// is released. The bytes are overwritten with NUL (`0x00`, valid UTF-8) via
/// `String::as_bytes_mut`, then the string is cleared so its length drops to
/// zero. Because `String` keeps its allocation after `clear()`, the wiped
/// bytes sit in the still-owned buffer; the allocator/OS may reuse or page
/// them later — this is not a cryptographic guarantee, only a best-effort
/// cleanup that avoids leaving the passphrase intact in freed memory.
pub fn wipe_secret(secret: &mut String) {
    // SAFETY: filling with 0x00 keeps the buffer valid UTF-8, so the String
    // remains a valid String for the duration of the call; it is cleared
    // immediately afterward.
    unsafe {
        secret.as_bytes_mut().fill(0);
    }
    secret.clear();
}

/// Encrypt `plain` and prove the result decrypts back byte-for-byte with the
/// same passphrase before handing the armored message to the caller. Any
/// round-trip mismatch is surfaced as [`CryptoError::Encryption`] so callers
/// never delete a plaintext page on unverified ciphertext.
pub fn seal_and_verify(plain: &[u8], passphrase: &str) -> Result<String, CryptoError> {
    let armored = encrypt_to_armored(plain, passphrase)?;
    let back = decrypt_from_armored(&armored, passphrase)?;
    if back != plain {
        return Err(CryptoError::Encryption("roundtrip mismatch".into()));
    }
    Ok(armored)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_EML: &str = "From: a@b.c\r\nTo: d@e.f\r\nSubject: Encrypted test\r\nMessage-ID: <t1@local>\r\n\r\nHello, secret world!\r\n";

    #[test]
    fn roundtrip_recovers_eml_bytes() {
        let pass = "correct horse battery staple";
        let armored = encrypt_to_armored(SAMPLE_EML.as_bytes(), pass).expect("encrypt");
        assert!(armored.starts_with("-----BEGIN PGP MESSAGE-----"));
        assert!(armored.trim().ends_with("-----END PGP MESSAGE-----"));
        assert!(!armored.contains("secret world"), "plaintext must not leak");

        let plain = decrypt_from_armored(&armored, pass).expect("decrypt");
        assert_eq!(plain, SAMPLE_EML.as_bytes());
    }

    #[test]
    fn wrong_passphrase_is_rejected() {
        let armored = encrypt_to_armored(SAMPLE_EML.as_bytes(), "right").expect("encrypt");
        let err = decrypt_from_armored(&armored, "wrong").unwrap_err();
        assert!(matches!(err, CryptoError::Decryption(_)));
    }

    #[test]
    fn tampered_armored_is_rejected() {
        let armored = encrypt_to_armored(SAMPLE_EML.as_bytes(), "right").expect("encrypt");
        let broken = armored.replace("-----BEGIN PGP MESSAGE-----", "not armor at all");
        assert!(decrypt_from_armored(&broken, "right").is_err());
    }

    #[test]
    fn empty_passphrase_is_refused() {
        assert_eq!(
            encrypt_to_armored(b"x", ""),
            Err(CryptoError::EmptyPassphrase)
        );
        assert_eq!(
            decrypt_from_armored("y", ""),
            Err(CryptoError::EmptyPassphrase)
        );
    }

    #[test]
    fn unicode_passphrase_roundtrip() {
        let pass = "пароль-ёж";
        let armored = encrypt_to_armored(SAMPLE_EML.as_bytes(), pass).expect("encrypt");
        let plain = decrypt_from_armored(&armored, pass).expect("decrypt");
        assert_eq!(plain, SAMPLE_EML.as_bytes());
    }

    #[test]
    fn binary_100kb_roundtrip() {
        let pass = "бинарный-ключ";
        let data: Vec<u8> = (0..100_000).map(|i| (i % 256) as u8).collect();
        let armored = encrypt_to_armored(&data, pass).expect("encrypt");
        let back = decrypt_from_armored(&armored, pass).expect("decrypt");
        assert_eq!(back, data);
    }

    #[test]
    fn wipe_secret_clears_the_string() {
        let mut secret = String::from("очень-секретный-пароль");
        wipe_secret(&mut secret);
        assert!(secret.is_empty());
        assert_eq!(secret.len(), 0);
    }

    #[test]
    fn seal_and_verify_hides_and_recovers_plaintext() {
        let pass = "пароль-ёж";
        let plain = b"TOP-SECRET-MARKER sealed payload";
        let armored = seal_and_verify(plain, pass).expect("seal");
        assert!(armored.starts_with("-----BEGIN PGP MESSAGE-----"));
        assert!(!armored.contains("TOP-SECRET-MARKER"));
        let back = decrypt_from_armored(&armored, pass).expect("decrypt");
        assert_eq!(back, plain);
    }

    #[test]
    fn seal_and_verify_refuses_empty_passphrase() {
        assert_eq!(
            seal_and_verify(b"secret", ""),
            Err(CryptoError::EmptyPassphrase)
        );
    }

    #[test]
    fn seal_and_verify_output_rejects_corruption() {
        let armored = seal_and_verify(SAMPLE_EML.as_bytes(), "right").expect("seal");
        // Chop off the armor trailer: the message must not parse/decrypt.
        let truncated = &armored[..armored.len() / 2];
        assert!(decrypt_from_armored(truncated, "right").is_err());
        // Wrong passphrase is also rejected.
        assert!(decrypt_from_armored(&armored, "wrong").is_err());
    }
}
