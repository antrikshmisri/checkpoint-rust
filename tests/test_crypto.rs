use checkpoint::{config::EncryptionMode, crypto::CryptoEngine, error::Result};

#[test]
fn test_crypto_engine_creation() -> Result<()> {
    // Test private mode
    let (private_crypto, _key) =
        CryptoEngine::create_repo("test_password", EncryptionMode::Private)?;

    // Test space-efficient mode
    let (space_crypto, _key) =
        CryptoEngine::create_repo("test_password", EncryptionMode::SpaceEfficient)?;

    // Verify both engines can sign data
    let test_data = b"Test data for signing";
    let private_sig = private_crypto.sign(test_data);
    let space_sig = space_crypto.sign(test_data);

    // Verify signatures work
    assert!(private_crypto.verify(test_data, &private_sig).is_ok());
    assert!(space_crypto.verify(test_data, &space_sig).is_ok());

    // Cross-verification should fail
    assert!(private_crypto.verify(test_data, &space_sig).is_err());
    assert!(space_crypto.verify(test_data, &private_sig).is_err());

    Ok(())
}

#[test]
fn test_chunk_encryption_decryption() -> Result<()> {
    let (crypto, _) = CryptoEngine::create_repo("test_password", EncryptionMode::Private)?;

    let test_data = b"Secret chunk data that needs encryption";
    let chunk_id: [u8; 32] = blake3::hash(test_data).into();

    // Encrypt chunk
    let (storage_id, encrypted) = crypto.encrypt_chunk(&chunk_id, test_data)?;

    // Storage identifiers in private mode should not leak the plaintext hash
    assert_ne!(storage_id, chunk_id);

    // Verify encryption changed the data
    assert_ne!(encrypted.data, test_data);
    assert!(!encrypted.data.is_empty());

    // Decrypt chunk
    let decrypted = crypto.decrypt_chunk(&storage_id, &encrypted)?;

    // Verify decryption recovered original data
    assert_eq!(decrypted, test_data);

    Ok(())
}

#[test]
fn test_encryption_modes_produce_different_results() -> Result<()> {
    let test_data = b"Test data for encryption modes";
    let chunk_id: [u8; 32] = blake3::hash(test_data).into();

    // Test both encryption modes with same password
    let (private_crypto, _) = CryptoEngine::create_repo("password", EncryptionMode::Private)?;
    let (space_crypto, _) = CryptoEngine::create_repo("password", EncryptionMode::SpaceEfficient)?;

    // Encrypt with both modes
    let (private_id, private_encrypted) = private_crypto.encrypt_chunk(&chunk_id, test_data)?;
    let (space_id, space_encrypted) = space_crypto.encrypt_chunk(&chunk_id, test_data)?;

    // Verify different encryption results (due to different key derivation)
    assert_ne!(private_encrypted.data, space_encrypted.data);

    // Verify each mode can decrypt its own data
    assert_eq!(
        private_crypto.decrypt_chunk(&private_id, &private_encrypted)?,
        test_data
    );
    assert_eq!(
        space_crypto.decrypt_chunk(&space_id, &space_encrypted)?,
        test_data
    );

    Ok(())
}

#[test]
fn test_signature_generation_and_verification() -> Result<()> {
    let (crypto, _) =
        CryptoEngine::create_repo("signature_test_password", EncryptionMode::Private)?;

    let test_data = b"Data to be signed and verified";
    let signature = crypto.sign(test_data);

    // Verify signature is valid for correct data
    assert!(crypto.verify(test_data, &signature).is_ok());

    // Verify signature fails for different data
    let different_data = b"Different data that wasn't signed";
    assert!(crypto.verify(different_data, &signature).is_err());

    Ok(())
}

#[test]
fn test_cross_mode_decryption_fails() -> Result<()> {
    let test_data = b"Test data for cross-mode verification";
    let chunk_id: [u8; 32] = blake3::hash(test_data).into();

    let (private_crypto, _) = CryptoEngine::create_repo("password", EncryptionMode::Private)?;
    let (space_crypto, _) = CryptoEngine::create_repo("password", EncryptionMode::SpaceEfficient)?;

    // Encrypt with private mode
    let (private_id, private_encrypted) = private_crypto.encrypt_chunk(&chunk_id, test_data)?;

    // Encrypt with space-efficient mode
    let (space_id, space_encrypted) = space_crypto.encrypt_chunk(&chunk_id, test_data)?;

    // Cross-mode decryption should fail (different key derivation)
    assert!(private_crypto
        .decrypt_chunk(&space_id, &space_encrypted)
        .is_err());
    assert!(space_crypto
        .decrypt_chunk(&private_id, &private_encrypted)
        .is_err());

    Ok(())
}

#[test]
fn test_empty_data_encryption() -> Result<()> {
    let (crypto, _) = CryptoEngine::create_repo("password_for_empty", EncryptionMode::Private)?;

    let empty_data = b"";
    let chunk_id: [u8; 32] = blake3::hash(empty_data).into();

    // Encrypt empty data
    let (storage_id, encrypted) = crypto.encrypt_chunk(&chunk_id, empty_data)?;

    // Decrypt and verify
    let decrypted = crypto.decrypt_chunk(&storage_id, &encrypted)?;
    assert_eq!(decrypted, empty_data);

    Ok(())
}

#[test]
fn test_large_data_encryption() -> Result<()> {
    let (crypto, _) =
        CryptoEngine::create_repo("password_for_large_data", EncryptionMode::Private)?;

    // Create 1MB of test data
    let large_data = vec![42u8; 1024 * 1024];
    let chunk_id: [u8; 32] = blake3::hash(&large_data).into();

    // Encrypt large data
    let (storage_id, encrypted) = crypto.encrypt_chunk(&chunk_id, &large_data)?;

    // Decrypt and verify
    let decrypted = crypto.decrypt_chunk(&storage_id, &encrypted)?;
    assert_eq!(decrypted, large_data);

    Ok(())
}

#[test]
fn test_different_passwords_produce_different_keys() -> Result<()> {
    let test_data = b"Same plaintext for different passwords";
    let chunk_id: [u8; 32] = blake3::hash(test_data).into();

    let (crypto1, _) = CryptoEngine::create_repo("password1", EncryptionMode::Private)?;
    let (crypto2, _) = CryptoEngine::create_repo("password2", EncryptionMode::Private)?;

    let (id1, encrypted1) = crypto1.encrypt_chunk(&chunk_id, test_data)?;
    let (id2, encrypted2) = crypto2.encrypt_chunk(&chunk_id, test_data)?;

    // Different passwords should produce different encrypted results
    assert_ne!(encrypted1.data, encrypted2.data);

    // Each should decrypt correctly with their respective engines
    assert_eq!(crypto1.decrypt_chunk(&id1, &encrypted1)?, test_data);
    assert_eq!(crypto2.decrypt_chunk(&id2, &encrypted2)?, test_data);

    // Cross-decryption should fail
    assert!(crypto1.decrypt_chunk(&id2, &encrypted2).is_err());
    assert!(crypto2.decrypt_chunk(&id1, &encrypted1).is_err());

    Ok(())
}

#[test]
fn test_verifying_key_consistency() -> Result<()> {
    let (crypto1, _) = CryptoEngine::create_repo("same_password", EncryptionMode::Private)?;
    let (crypto2, _) = CryptoEngine::create_repo("same_password", EncryptionMode::Private)?;

    // Different instances should have different verifying keys (different random seeds)
    assert_ne!(
        crypto1.verifying_key().as_bytes(),
        crypto2.verifying_key().as_bytes()
    );

    Ok(())
}
