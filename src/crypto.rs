use crate::config::EncryptionMode;
use crate::error::{CheckpointError, Result};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use chacha20poly1305::{
    aead::{Aead, AeadCore, KeyInit, OsRng},
    XChaCha20Poly1305, XNonce,
};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

pub const MASTER_KEY_SIZE: usize = 32;
pub const CHUNK_KEY_SIZE: usize = 32;
pub const NONCE_SIZE: usize = 24; // XChaCha20Poly1305 nonce size

/// Repository master key and derived keys
#[derive(Clone)]
pub struct RepoKeys {
    pub master_key: [u8; MASTER_KEY_SIZE],
    pub signing_key: SigningKey,
    pub verifying_key: VerifyingKey,
}

/// Encrypted master key stored in repository
#[derive(Serialize, Deserialize)]
pub struct EncryptedMasterKey {
    /// Argon2 parameters and salt
    pub argon2_hash: String,
    /// Encrypted master key
    pub encrypted_key: Vec<u8>,
    /// Nonce for encryption
    pub nonce: [u8; NONCE_SIZE],
    /// Public verification key
    pub verifying_key: [u8; 32],
}

/// Chunk encryption envelope
#[derive(Serialize, Deserialize, Clone)]
pub struct EncryptedChunk {
    /// Encrypted chunk data
    pub data: Vec<u8>,
    /// Nonce used for encryption
    pub nonce: [u8; NONCE_SIZE],
    /// Optional salt for private mode
    pub salt: Option<[u8; 16]>,
}

pub struct CryptoEngine {
    keys: RepoKeys,
    mode: EncryptionMode,
}

impl CryptoEngine {
    /// Create a new repository with fresh keys
    pub fn create_repo(
        passphrase: &str,
        mode: EncryptionMode,
    ) -> Result<(Self, EncryptedMasterKey)> {
        // Generate random master key
        let mut master_key = [0u8; MASTER_KEY_SIZE];
        OsRng.fill_bytes(&mut master_key);

        // Generate signing key pair
        let mut signing_key_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut signing_key_bytes);
        let signing_key = SigningKey::from_bytes(&signing_key_bytes);
        let verifying_key = signing_key.verifying_key();

        let keys = RepoKeys {
            master_key,
            signing_key,
            verifying_key,
        };

        // Encrypt master key with passphrase
        let encrypted_key = Self::encrypt_master_key(&master_key, passphrase)?;

        let crypto = CryptoEngine { keys, mode };
        Ok((crypto, encrypted_key))
    }

    /// Load repository keys from encrypted master key
    pub fn load_repo(
        encrypted_key: &EncryptedMasterKey,
        passphrase: &str,
        mode: EncryptionMode,
    ) -> Result<Self> {
        let master_key = Self::decrypt_master_key(encrypted_key, passphrase)?;

        // Reconstruct signing key from master key (deterministically)
        let mut seed = [0u8; 32];
        let hk = Hkdf::<Sha256>::new(None, &master_key);
        hk.expand(b"checkpoint-signing-key-v1", &mut seed)
            .map_err(|_| CheckpointError::Crypto {
                message: "Failed to derive signing key".to_string(),
            })?;

        let signing_key = SigningKey::from_bytes(&seed);
        let verifying_key = signing_key.verifying_key();

        // Verify the stored verifying key matches
        if verifying_key.as_bytes() != &encrypted_key.verifying_key {
            return Err(CheckpointError::InvalidPassphrase);
        }

        let keys = RepoKeys {
            master_key,
            signing_key,
            verifying_key,
        };

        Ok(CryptoEngine { keys, mode })
    }

    /// Encrypt a chunk with content-addressed or private mode encryption
    pub fn encrypt_chunk(
        &self,
        plaintext_hash: &[u8; 32],
        data: &[u8],
    ) -> Result<([u8; 32], EncryptedChunk)> {
        let (salt, storage_id) = match self.mode {
            EncryptionMode::Private => {
                let mut salt = [0u8; 16];
                OsRng.fill_bytes(&mut salt);
                let storage_id = self.derive_private_chunk_id(plaintext_hash, &salt)?;
                (Some(salt), storage_id)
            }
            EncryptionMode::SpaceEfficient => (None, *plaintext_hash),
        };

        let key = match salt {
            Some(salt) => self.derive_chunk_key_with_salt(&storage_id, &salt)?,
            None => self.derive_chunk_key(&storage_id)?,
        };

        let cipher =
            XChaCha20Poly1305::new_from_slice(&key).map_err(|_| CheckpointError::Crypto {
                message: "Failed to create cipher".to_string(),
            })?;

        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let encrypted_data = cipher.encrypt(&nonce, data)?;

        Ok((
            storage_id,
            EncryptedChunk {
                data: encrypted_data,
                nonce: nonce.into(),
                salt,
            },
        ))
    }

    /// Decrypt a chunk
    pub fn decrypt_chunk(
        &self,
        storage_id: &[u8; 32],
        encrypted: &EncryptedChunk,
    ) -> Result<Vec<u8>> {
        let key = match encrypted.salt {
            Some(salt) => self.derive_chunk_key_with_salt(storage_id, &salt)?,
            None => self.derive_chunk_key(storage_id)?,
        };

        let cipher =
            XChaCha20Poly1305::new_from_slice(&key).map_err(|_| CheckpointError::Crypto {
                message: "Failed to create cipher".to_string(),
            })?;

        let nonce = XNonce::from_slice(&encrypted.nonce);
        let plaintext = cipher.decrypt(nonce, encrypted.data.as_slice())?;

        Ok(plaintext)
    }

    /// Sign a manifest or other data
    pub fn sign(&self, data: &[u8]) -> Signature {
        self.keys.signing_key.sign(data)
    }

    /// Verify a signature
    pub fn verify(&self, data: &[u8], signature: &Signature) -> Result<()> {
        self.keys
            .verifying_key
            .verify(data, signature)
            .map_err(CheckpointError::from)
    }

    /// Get the public verifying key
    #[allow(dead_code)]
    pub fn verifying_key(&self) -> &VerifyingKey {
        &self.keys.verifying_key
    }

    pub fn is_space_efficient(&self) -> bool {
        matches!(self.mode, EncryptionMode::SpaceEfficient)
    }

    /// Derive chunk encryption key
    fn derive_chunk_key(&self, chunk_id: &[u8; 32]) -> Result<[u8; CHUNK_KEY_SIZE]> {
        match self.mode {
            EncryptionMode::SpaceEfficient => {
                // Convergent encryption: key derived from chunk content
                let mut key = [0u8; CHUNK_KEY_SIZE];
                let hk = Hkdf::<Sha256>::new(None, chunk_id);
                hk.expand(b"checkpoint-chunk-key-v1", &mut key)
                    .map_err(|_| CheckpointError::Crypto {
                        message: "Failed to derive chunk key".to_string(),
                    })?;
                Ok(key)
            }
            EncryptionMode::Private => {
                // Private mode: key derived from master key + chunk ID
                let mut key = [0u8; CHUNK_KEY_SIZE];
                let hk = Hkdf::<Sha256>::new(None, &self.keys.master_key);
                let mut info = Vec::with_capacity(32 + 25);
                info.extend_from_slice(chunk_id);
                info.extend_from_slice(b"checkpoint-chunk-key-v1");
                hk.expand(&info, &mut key)
                    .map_err(|_| CheckpointError::Crypto {
                        message: "Failed to derive chunk key".to_string(),
                    })?;
                Ok(key)
            }
        }
    }

    /// Derive chunk key with additional salt (for private mode per-snapshot uniqueness)
    fn derive_chunk_key_with_salt(
        &self,
        chunk_id: &[u8; 32],
        salt: &[u8; 16],
    ) -> Result<[u8; CHUNK_KEY_SIZE]> {
        let mut key = [0u8; CHUNK_KEY_SIZE];
        let hk = Hkdf::<Sha256>::new(Some(salt), &self.keys.master_key);
        let mut info = Vec::with_capacity(32 + 25);
        info.extend_from_slice(chunk_id);
        info.extend_from_slice(b"checkpoint-chunk-key-v1");
        hk.expand(&info, &mut key)
            .map_err(|_| CheckpointError::Crypto {
                message: "Failed to derive chunk key with salt".to_string(),
            })?;
        Ok(key)
    }

    fn derive_private_chunk_id(
        &self,
        plaintext_hash: &[u8; 32],
        salt: &[u8; 16],
    ) -> Result<[u8; 32]> {
        let mut key_material = [0u8; 32];
        let hk = Hkdf::<Sha256>::new(Some(salt), &self.keys.master_key);
        hk.expand(b"checkpoint-chunk-address-v1", &mut key_material)
            .map_err(|_| CheckpointError::Crypto {
                message: "Failed to derive chunk address key".to_string(),
            })?;

        let mut hasher = blake3::Hasher::new_keyed(&key_material);
        hasher.update(plaintext_hash);
        Ok(*hasher.finalize().as_bytes())
    }

    /// Encrypt master key with passphrase using Argon2
    fn encrypt_master_key(master_key: &[u8; 32], passphrase: &str) -> Result<EncryptedMasterKey> {
        let argon2 = Argon2::default();

        // Generate salt and hash passphrase
        let salt = argon2::password_hash::SaltString::generate(&mut OsRng);

        let password_hash = argon2
            .hash_password(passphrase.as_bytes(), &salt)
            .map_err(|e| CheckpointError::Crypto {
                message: format!("Argon2 hashing failed: {}", e),
            })?;

        // Derive encryption key from password hash
        let mut encryption_key = [0u8; 32];
        let hk = Hkdf::<Sha256>::new(None, password_hash.hash.unwrap().as_bytes());
        hk.expand(b"checkpoint-master-key-encryption-v1", &mut encryption_key)
            .map_err(|_| CheckpointError::Crypto {
                message: "Failed to derive encryption key".to_string(),
            })?;

        // Encrypt master key
        let cipher = XChaCha20Poly1305::new_from_slice(&encryption_key).map_err(|_| {
            CheckpointError::Crypto {
                message: "Failed to create cipher for master key".to_string(),
            }
        })?;

        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let encrypted_key = cipher.encrypt(&nonce, master_key.as_slice())?;

        // Generate verifying key for verification
        let mut signing_seed = [0u8; 32];
        let hk = Hkdf::<Sha256>::new(None, master_key);
        hk.expand(b"checkpoint-signing-key-v1", &mut signing_seed)
            .map_err(|_| CheckpointError::Crypto {
                message: "Failed to derive signing key".to_string(),
            })?;

        let signing_key = SigningKey::from_bytes(&signing_seed);
        let verifying_key = signing_key.verifying_key();

        Ok(EncryptedMasterKey {
            argon2_hash: password_hash.to_string(),
            encrypted_key,
            nonce: nonce.into(),
            verifying_key: *verifying_key.as_bytes(),
        })
    }

    /// Decrypt master key with passphrase
    fn decrypt_master_key(encrypted: &EncryptedMasterKey, passphrase: &str) -> Result<[u8; 32]> {
        // Parse stored Argon2 hash
        let parsed_hash =
            PasswordHash::new(&encrypted.argon2_hash).map_err(|e| CheckpointError::Crypto {
                message: format!("Failed to parse Argon2 hash: {}", e),
            })?;

        // Verify passphrase
        let argon2 = Argon2::default();
        argon2
            .verify_password(passphrase.as_bytes(), &parsed_hash)
            .map_err(|_| CheckpointError::InvalidPassphrase)?;

        // Derive decryption key
        let mut decryption_key = [0u8; 32];
        let hk = Hkdf::<Sha256>::new(None, parsed_hash.hash.unwrap().as_bytes());
        hk.expand(b"checkpoint-master-key-encryption-v1", &mut decryption_key)
            .map_err(|_| CheckpointError::Crypto {
                message: "Failed to derive decryption key".to_string(),
            })?;

        // Decrypt master key
        let cipher = XChaCha20Poly1305::new_from_slice(&decryption_key).map_err(|_| {
            CheckpointError::Crypto {
                message: "Failed to create cipher for master key decryption".to_string(),
            }
        })?;

        let nonce = XNonce::from_slice(&encrypted.nonce);
        let decrypted = cipher.decrypt(nonce, encrypted.encrypted_key.as_slice())?;

        if decrypted.len() != 32 {
            return Err(CheckpointError::Crypto {
                message: "Invalid master key length after decryption".to_string(),
            });
        }

        let mut master_key = [0u8; 32];
        master_key.copy_from_slice(&decrypted);
        Ok(master_key)
    }
}

/// Utilities for generating secure random data
#[allow(dead_code)]
pub struct SecureRandom;

impl SecureRandom {
    #[allow(dead_code)]
    pub fn generate_otp() -> String {
        let mut bytes = [0u8; 6];
        OsRng.fill_bytes(&mut bytes);

        // Convert to 6-digit numeric OTP
        let mut otp = 0u32;
        for &byte in &bytes {
            otp = otp.wrapping_mul(256).wrapping_add(byte as u32);
        }
        format!("{:06}", otp % 1_000_000)
    }

    #[allow(dead_code)]
    pub fn generate_session_key() -> [u8; 32] {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crypto_roundtrip() {
        let passphrase = "test-passphrase-123";
        let (crypto, encrypted_key) =
            CryptoEngine::create_repo(passphrase, EncryptionMode::Private).unwrap();

        // Test chunk encryption/decryption
        let chunk_data = b"Hello, world! This is test chunk data.";
        let chunk_id = blake3::hash(chunk_data);

        let (storage_id, encrypted) = crypto
            .encrypt_chunk(chunk_id.as_bytes(), chunk_data)
            .unwrap();
        let decrypted = crypto.decrypt_chunk(&storage_id, &encrypted).unwrap();

        assert_eq!(chunk_data.to_vec(), decrypted);

        // Test signature
        let data = b"test data to sign";
        let signature = crypto.sign(data);
        crypto.verify(data, &signature).unwrap();

        // Test key loading
        let crypto2 =
            CryptoEngine::load_repo(&encrypted_key, passphrase, EncryptionMode::Private).unwrap();
        let decrypted2 = crypto2.decrypt_chunk(&storage_id, &encrypted).unwrap();
        assert_eq!(chunk_data.to_vec(), decrypted2);
    }
}
