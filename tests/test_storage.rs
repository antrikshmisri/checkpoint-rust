use std::sync::Arc;

use checkpoint::{
    chunking::Chunk,
    config::{EncryptionMode, StorageConfig},
    crypto::CryptoEngine,
    error::Result,
    storage::ContentStore,
};

#[tokio::test]
async fn private_mode_deduplicates_chunks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo_path = tmp.path().join("repo");

    let (crypto, key) = CryptoEngine::create_repo("test-passphrase", EncryptionMode::Private)?;
    let store = ContentStore::create(&repo_path, StorageConfig::default(), Arc::new(crypto))?;

    let data = b"payload that should dedupe";
    let chunk = Chunk {
        id: blake3::hash(data).into(),
        data: data.to_vec(),
        offset: 0,
    };

    let (first_id, _loc, first_duplicate) = store.store_chunk(&chunk).await?;
    assert!(!first_duplicate, "first store must allocate new chunk");

    let (second_id, _loc, second_duplicate) = store.store_chunk(&chunk).await?;
    assert!(second_duplicate, "second store should hit dedupe path");
    assert_eq!(
        first_id, second_id,
        "storage identifiers must remain stable"
    );

    drop(store);

    // Re-open the store with a freshly loaded crypto engine to mimic a new process.
    let reopened_crypto = Arc::new(CryptoEngine::load_repo(
        &key,
        "test-passphrase",
        EncryptionMode::Private,
    )?);
    let reopened = ContentStore::open(&repo_path, StorageConfig::default(), reopened_crypto)?;

    let (third_id, _loc, third_duplicate) = reopened.store_chunk(&chunk).await?;
    assert!(third_duplicate, "reopened store must still dedupe");
    assert_eq!(
        first_id, third_id,
        "storage identifier must be stable across sessions"
    );

    Ok(())
}
