use checkpoint::{
    config::{Config, EncryptionMode, ChunkingConfig, CompressionConfig, ConcurrencyConfig, StorageConfig},
    error::Result,
};
use tempfile::TempDir;

#[test]
fn test_config_creation_and_defaults() -> Result<()> {
    let temp_dir = TempDir::new()?;
    let repo_path = temp_dir.path().to_path_buf();
    
    let config = Config::load_or_default(&repo_path)?;
    
    // Verify basic config properties
    assert_eq!(config.repo_path, repo_path);
    assert!(matches!(config.encryption_mode, EncryptionMode::Private));
    assert!(!config.ignore_patterns.is_empty());
    
    Ok(())
}

#[test]
fn test_config_save_and_load() -> Result<()> {
    let temp_dir = TempDir::new()?;
    let repo_path = temp_dir.path().to_path_buf();
    
    // Create and modify config
    let mut config = Config::load_or_default(&repo_path)?;
    config.telemetry_enabled = true;
    config.encryption_mode = EncryptionMode::SpaceEfficient;
    
    // Save config
    config.save()?;
    
    // Load config again and verify changes persisted
    let loaded_config = Config::load_or_default(&repo_path)?;
    assert_eq!(loaded_config.telemetry_enabled, true);
    assert!(matches!(loaded_config.encryption_mode, EncryptionMode::SpaceEfficient));
    assert_eq!(loaded_config.repo_path, repo_path);
    
    Ok(())
}

#[test]
fn test_encryption_mode_variants() {
    // Test that both encryption modes can be created
    let private_mode = EncryptionMode::Private;
    let space_efficient_mode = EncryptionMode::SpaceEfficient;
    
    // Verify they are different
    assert_ne!(
        std::mem::discriminant(&private_mode),
        std::mem::discriminant(&space_efficient_mode)
    );
}

#[test]
fn test_chunking_config_customization() {
    let mut config = ChunkingConfig::default();
    
    // Test that we can modify values
    let original_min = config.min_chunk_size;
    config.min_chunk_size = original_min * 2;
    assert_eq!(config.min_chunk_size, original_min * 2);
    
    // Verify constraints still make sense
    assert!(config.min_chunk_size <= config.avg_chunk_size);
}

#[test]
fn test_compression_config_defaults() {
    let config = CompressionConfig::default();
    
    // Verify reasonable defaults
    assert!(config.level >= 0 && config.level <= 22); // zstd levels
    assert!(!config.skip_extensions.is_empty()); // Should have some default extensions
}

#[test]
fn test_concurrency_config_defaults() {
    let config = ConcurrencyConfig::default();
    
    assert!(config.queue_size > 0);
    assert!(config.read_buffer_size > 0);
    // worker_threads can be 0 (auto-detect)
}

#[test]
fn test_storage_config_defaults() {
    let config = StorageConfig::default();
    
    assert!(config.packfile_size > 0);
    assert!(config.gc_threshold > 0.0 && config.gc_threshold <= 1.0);
}

#[test]
fn test_effective_worker_threads() -> Result<()> {
    let temp_dir = TempDir::new()?;
    let repo_path = temp_dir.path().to_path_buf();
    
    let config = Config::load_or_default(&repo_path)?;
    let threads = config.effective_worker_threads();
    
    // Should return at least 1 thread
    assert!(threads >= 1);
    
    // Should not exceed reasonable limits
    assert!(threads <= 256);
    
    Ok(())
}

#[test]
fn test_config_ignore_patterns() -> Result<()> {
    let temp_dir = TempDir::new()?;
    let repo_path = temp_dir.path().to_path_buf();
    
    let config = Config::load_or_default(&repo_path)?;
    
    // Should have some default ignore patterns
    assert!(!config.ignore_patterns.is_empty());
    
    // Should include .checkpoint directory
    assert!(config.ignore_patterns.iter().any(|p| p.contains(".checkpoint")));
    
    Ok(())
}

#[test]
fn test_config_serialization() -> Result<()> {
    let temp_dir = TempDir::new()?;
    let repo_path = temp_dir.path().to_path_buf();
    
    let original_config = Config::load_or_default(&repo_path)?;
    
    // Test that config can be serialized and deserialized
    let serialized = serde_json::to_string(&original_config)?;
    assert!(!serialized.is_empty());
    
    let deserialized: Config = serde_json::from_str(&serialized)?;
    assert_eq!(deserialized.repo_path, original_config.repo_path);
    assert_eq!(deserialized.telemetry_enabled, original_config.telemetry_enabled);
    
    Ok(())
}