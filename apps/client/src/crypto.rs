//! End-to-end encryption primitives for vault contents.
//!
//! Key hierarchy (see docs/e2ee.md):
//!
//! ```text
//! MasterKey (per user, 256-bit random, backed up as a BIP39 recovery phrase)
//!   └── VaultKey   = HKDF-SHA256(MasterKey, info = "obsync-vault-v1" || vault_id)
//!         └── FileKey = HKDF-SHA256(VaultKey, info = "obsync-file-v1" || path || salt)
//! ```
//!
//! File contents are sealed with AES-256-GCM. The on-disk/on-wire blob layout
//! is:
//!
//! ```text
//! [version: 1 byte][salt: 16 bytes][nonce: 12 bytes][ciphertext + 16-byte GCM tag]
//! ```
//!
//! The per-file key uses a fresh random `salt` (stored in the blob), so every
//! version of a file is encrypted under a distinct key without depending on the
//! server-assigned revision counter — which the client does not know at
//! encryption time. The GCM associated data binds each ciphertext to its
//! `path`, so the server cannot move a blob to a different path undetected.
//!
//! Note: rollback protection (binding to the revision counter) is intentionally
//! out of scope. GCM + the path AAD detect a wrong key, any ciphertext/tag
//! modification, and cross-path blob swaps — but NOT a rollback: an attacker
//! who can write to server storage can serve an older genuine ciphertext for
//! the same path, and the client will decrypt and accept it. Defending against
//! rollback would require binding the revision counter (or a Merkle root) into
//! the AAD. This is acceptable under the honest-but-curious threat model.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use anyhow::{anyhow, Result};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Blob format version. Bump when the layout or cipher changes.
const BLOB_VERSION: u8 = 1;
/// Per-file key-derivation salt length in bytes.
const SALT_LEN: usize = 16;
/// AES-GCM nonce length in bytes (96-bit).
const NONCE_LEN: usize = 12;
/// AES-GCM authentication tag length in bytes (128-bit).
const TAG_LEN: usize = 16;
/// Symmetric key length in bytes (256-bit).
const KEY_LEN: usize = 32;
/// Offset where the nonce begins in the blob.
const NONCE_OFFSET: usize = 1 + SALT_LEN;
/// Offset where the ciphertext begins in the blob.
const CT_OFFSET: usize = NONCE_OFFSET + NONCE_LEN;
/// Smallest possible valid blob (header + tag, zero-length plaintext).
const MIN_BLOB_LEN: usize = CT_OFFSET + TAG_LEN;

const VAULT_KEY_LABEL: &[u8] = b"obsync-vault-v1";
const FILE_KEY_LABEL: &[u8] = b"obsync-file-v1";
const AAD_LABEL: &[u8] = b"obsync-aad-v1";

/// A 256-bit master key. Zeroized on drop so it does not linger in memory.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MasterKey([u8; KEY_LEN]);

impl MasterKey {
    /// Generate a fresh master key from the operating system CSPRNG.
    pub fn generate() -> Self {
        let mut bytes = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut bytes);
        MasterKey(bytes)
    }

    /// Construct a master key from raw 32-byte material.
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        MasterKey(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Encode as a lowercase hex string for opaque storage (e.g. the system
    /// keyring). Not for user display — use [`MasterKey::to_mnemonic`] for that.
    /// The returned string zeroizes its buffer on drop.
    pub fn to_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(self.0))
    }

    /// Decode a master key from a hex string produced by [`MasterKey::to_hex`].
    pub fn from_hex(s: &str) -> Result<Self> {
        let bytes =
            Zeroizing::new(hex::decode(s.trim()).map_err(|e| anyhow!("invalid key hex: {e}"))?);
        if bytes.len() != KEY_LEN {
            return Err(anyhow!(
                "expected {KEY_LEN}-byte key, got {} bytes",
                bytes.len()
            ));
        }
        let mut arr = [0u8; KEY_LEN];
        arr.copy_from_slice(&bytes);
        Ok(MasterKey(arr))
    }

    /// Encode the master key as a BIP39 mnemonic recovery phrase (24 words for
    /// 256-bit entropy). This is the user's only recovery path if all devices
    /// are lost.
    pub fn to_mnemonic(&self) -> Result<String> {
        let mnemonic = bip39::Mnemonic::from_entropy(&self.0)
            .map_err(|e| anyhow!("failed to encode recovery phrase: {e}"))?;
        Ok(mnemonic.to_string())
    }

    /// Recover a master key from a BIP39 mnemonic recovery phrase.
    pub fn from_mnemonic(phrase: &str) -> Result<Self> {
        let mnemonic = bip39::Mnemonic::parse_normalized(phrase.trim())
            .map_err(|e| anyhow!("invalid recovery phrase: {e}"))?;
        let entropy = Zeroizing::new(mnemonic.to_entropy());
        if entropy.len() != KEY_LEN {
            return Err(anyhow!(
                "recovery phrase must encode a 256-bit key (got {} bytes); use a 24-word phrase",
                entropy.len()
            ));
        }
        let mut bytes = [0u8; KEY_LEN];
        bytes.copy_from_slice(&entropy);
        Ok(MasterKey(bytes))
    }

    /// Derive the per-vault key.
    pub fn vault_key(&self, vault_id: &str) -> VaultKey {
        let mut info = Vec::with_capacity(VAULT_KEY_LABEL.len() + vault_id.len());
        info.extend_from_slice(VAULT_KEY_LABEL);
        info.extend_from_slice(vault_id.as_bytes());
        VaultKey(hkdf_expand(&self.0, &info))
    }
}

/// A per-vault key derived from the master key. Zeroized on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct VaultKey([u8; KEY_LEN]);

impl VaultKey {
    /// Derive the per-file-version key from the file path and a random salt.
    fn file_key(&self, path: &str, salt: &[u8]) -> [u8; KEY_LEN] {
        let mut info = Vec::with_capacity(FILE_KEY_LABEL.len() + path.len() + 1 + salt.len());
        info.extend_from_slice(FILE_KEY_LABEL);
        info.extend_from_slice(path.as_bytes());
        info.push(0x00); // separator between variable-length path and salt
        info.extend_from_slice(salt);
        hkdf_expand(&self.0, &info)
    }

    /// Encrypt `plaintext` for the given path, returning the sealed blob
    /// (version || salt || nonce || ciphertext+tag).
    pub fn encrypt(&self, path: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);

        let mut file_key = self.file_key(path, &salt);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&file_key));
        let nonce = Nonce::from_slice(&nonce_bytes);

        let aad = associated_data(path);
        let ciphertext = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| anyhow!("encryption failed"))?;
        file_key.zeroize();

        let mut blob = Vec::with_capacity(MIN_BLOB_LEN + plaintext.len());
        blob.push(BLOB_VERSION);
        blob.extend_from_slice(&salt);
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(&ciphertext);
        Ok(blob)
    }

    /// Decrypt a sealed blob, verifying it was produced for this exact path.
    /// Returns an error if the key is wrong, the blob was tampered with, or the
    /// path does not match.
    pub fn decrypt(&self, path: &str, blob: &[u8]) -> Result<Vec<u8>> {
        if blob.len() < MIN_BLOB_LEN {
            return Err(anyhow!("ciphertext too short"));
        }
        let version = blob[0];
        if version != BLOB_VERSION {
            return Err(anyhow!("unsupported ciphertext version: {version}"));
        }
        let salt = &blob[1..NONCE_OFFSET];
        let nonce = Nonce::from_slice(&blob[NONCE_OFFSET..CT_OFFSET]);
        let ciphertext = &blob[CT_OFFSET..];

        let mut file_key = self.file_key(path, salt);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&file_key));

        let aad = associated_data(path);
        let plaintext = cipher
            .decrypt(
                nonce,
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| anyhow!("decryption failed: wrong key or corrupted data"));
        file_key.zeroize();
        plaintext
    }
}

/// Returns true if `blob` looks like an obsync E2EE blob (correct version byte
/// and minimum length). This is a cheap heuristic, not authentication.
pub fn is_encrypted_blob(blob: &[u8]) -> bool {
    blob.len() >= MIN_BLOB_LEN && blob[0] == BLOB_VERSION
}

fn associated_data(path: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(AAD_LABEL.len() + path.len());
    aad.extend_from_slice(AAD_LABEL);
    aad.extend_from_slice(path.as_bytes());
    aad
}

fn hkdf_expand(ikm: &[u8], info: &[u8]) -> [u8; KEY_LEN] {
    let hk = Hkdf::<Sha256>::new(None, ikm);
    let mut okm = [0u8; KEY_LEN];
    hk.expand(info, &mut okm)
        .expect("KEY_LEN is a valid HKDF output length");
    okm
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAULT: &str = "vault-123";

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let master = MasterKey::generate();
        let vk = master.vault_key(VAULT);
        let plaintext = b"# My secret note\nhello world";

        let blob = vk.encrypt("notes/a.md", plaintext).unwrap();
        let recovered = vk.decrypt("notes/a.md", &blob).unwrap();
        assert_eq!(recovered, plaintext);
    }

    #[test]
    fn blob_has_expected_layout() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let blob = vk.encrypt("a.md", b"x").unwrap();
        assert_eq!(blob[0], BLOB_VERSION);
        assert!(is_encrypted_blob(&blob));
        // version(1) + salt(16) + nonce(12) + tag(16) + 1 byte plaintext
        assert_eq!(blob.len(), MIN_BLOB_LEN + 1);
    }

    #[test]
    fn salt_and_nonce_are_random_per_encryption() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let a = vk.encrypt("a.md", b"same content").unwrap();
        let b = vk.encrypt("a.md", b"same content").unwrap();
        // Identical plaintext/key/path must still yield different blobs.
        assert_ne!(a, b, "salt/nonce reuse: blobs identical");
        // Salts differ.
        assert_ne!(a[1..NONCE_OFFSET], b[1..NONCE_OFFSET]);
    }

    #[test]
    fn wrong_master_key_fails() {
        let vk1 = MasterKey::generate().vault_key(VAULT);
        let vk2 = MasterKey::generate().vault_key(VAULT);
        let blob = vk1.encrypt("a.md", b"secret").unwrap();
        assert!(vk2.decrypt("a.md", &blob).is_err());
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let mut blob = vk.encrypt("a.md", b"secret data").unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0x01; // flip a bit in the GCM tag
        assert!(vk.decrypt("a.md", &blob).is_err());
    }

    #[test]
    fn tampered_salt_fails() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let mut blob = vk.encrypt("a.md", b"secret").unwrap();
        blob[1] ^= 0x01; // flip a salt bit -> wrong derived key
        assert!(vk.decrypt("a.md", &blob).is_err());
    }

    #[test]
    fn wrong_path_fails_aad_binding() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let blob = vk.encrypt("a.md", b"secret").unwrap();
        // Same key, but decrypting as a different path must fail (AAD + file key).
        assert!(vk.decrypt("b.md", &blob).is_err());
    }

    #[test]
    fn unsupported_version_fails() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let mut blob = vk.encrypt("a.md", b"secret").unwrap();
        blob[0] = 0xFF;
        assert!(vk.decrypt("a.md", &blob).is_err());
    }

    #[test]
    fn short_blob_fails() {
        let vk = MasterKey::generate().vault_key(VAULT);
        assert!(vk.decrypt("a.md", &[1, 2, 3]).is_err());
    }

    #[test]
    fn vault_keys_are_deterministic_and_isolated() {
        let master = MasterKey::generate();
        let plaintext = b"data";

        // Same vault id => same key => cross-decrypt works.
        let blob = master.vault_key("v1").encrypt("a.md", plaintext).unwrap();
        let recovered = master.vault_key("v1").decrypt("a.md", &blob).unwrap();
        assert_eq!(recovered, plaintext);

        // Different vault id => different key => cannot decrypt.
        assert!(master.vault_key("v2").decrypt("a.md", &blob).is_err());
    }

    #[test]
    fn mnemonic_roundtrip_recovers_same_key() {
        let master = MasterKey::generate();
        let phrase = master.to_mnemonic().unwrap();
        assert_eq!(phrase.split_whitespace().count(), 24);

        let recovered = MasterKey::from_mnemonic(&phrase).unwrap();
        assert_eq!(master.as_bytes(), recovered.as_bytes());

        // A key recovered from the phrase decrypts data sealed by the original.
        let blob = master.vault_key(VAULT).encrypt("a.md", b"secret").unwrap();
        let out = recovered.vault_key(VAULT).decrypt("a.md", &blob).unwrap();
        assert_eq!(out, b"secret");
    }

    #[test]
    fn mnemonic_is_whitespace_tolerant() {
        let master = MasterKey::generate();
        let phrase = master.to_mnemonic().unwrap();
        let padded = format!("  {}  \n", phrase);
        let recovered = MasterKey::from_mnemonic(&padded).unwrap();
        assert_eq!(master.as_bytes(), recovered.as_bytes());
    }

    #[test]
    fn invalid_mnemonic_fails() {
        assert!(MasterKey::from_mnemonic("not a real recovery phrase at all").is_err());
    }

    #[test]
    fn hex_roundtrip() {
        let master = MasterKey::generate();
        let hex = master.to_hex();
        assert_eq!(hex.len(), KEY_LEN * 2);
        let recovered = MasterKey::from_hex(&hex).unwrap();
        assert_eq!(master.as_bytes(), recovered.as_bytes());
    }

    #[test]
    fn from_hex_rejects_bad_input() {
        assert!(MasterKey::from_hex("xyz").is_err());
        assert!(MasterKey::from_hex("aabb").is_err()); // too short
    }

    #[test]
    fn empty_plaintext_roundtrips() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let blob = vk.encrypt("a.md", b"").unwrap();
        assert_eq!(vk.decrypt("a.md", &blob).unwrap(), b"");
    }

    #[test]
    fn large_plaintext_roundtrips() {
        let vk = MasterKey::generate().vault_key(VAULT);
        let data = vec![0xABu8; 2 * 1024 * 1024];
        let blob = vk.encrypt("big.bin", &data).unwrap();
        assert_eq!(vk.decrypt("big.bin", &blob).unwrap(), data);
    }
}
