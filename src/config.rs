use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Repository path
    pub repo_path: PathBuf,

    /// Encryption mode
    pub encryption_mode: EncryptionMode,

    /// Content-defined chunking configuration
    pub chunking: ChunkingConfig,

    /// Compression configuration
    pub compression: CompressionConfig,

    /// Concurrency settings
    pub concurrency: ConcurrencyConfig,

    /// Storage settings
    pub storage: StorageConfig,

    /// Ignore patterns
    pub ignore_patterns: Vec<String>,

    /// Enable telemetry
    pub telemetry_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EncryptionMode {
    /// No cross-snapshot dedupe, maximum privacy
    Private,
    /// Cross-snapshot dedupe enabled, convergent encryption
    SpaceEfficient,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkingConfig {
    /// Minimum chunk size (typically 1MB)
    pub min_chunk_size: usize,
    /// Average chunk size (typically 2-8MB)
    pub avg_chunk_size: usize,
    /// Maximum chunk size (typically 16MB)
    pub max_chunk_size: usize,
    /// Rolling hash window size
    pub window_size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressionConfig {
    /// Enable compression
    pub enabled: bool,
    /// Compression level (0-22 for zstd)
    pub level: i32,
    /// Use trained dictionaries
    pub use_dictionaries: bool,
    /// Extensions to skip compression
    pub skip_extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConcurrencyConfig {
    /// Number of worker threads (0 = auto-detect)
    pub worker_threads: usize,
    /// Buffer size for pipeline queues
    pub queue_size: usize,
    /// I/O read buffer size
    pub read_buffer_size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Target packfile size in bytes (64-256MB)
    pub packfile_size: u64,
    /// Enable periodic repacking
    pub auto_repack: bool,
    /// GC threshold (pack utilization below which to repack)
    pub gc_threshold: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repo_path: PathBuf::from(".checkpoint"),
            encryption_mode: EncryptionMode::Private,
            chunking: ChunkingConfig::default(),
            compression: CompressionConfig::default(),
            concurrency: ConcurrencyConfig::default(),
            storage: StorageConfig::default(),
            ignore_patterns: vec![
                ".git/".to_string(),
                ".checkpoint/".to_string(),
                "target/".to_string(),
                "node_modules/".to_string(),
                "*.tmp".to_string(),
                ".DS_Store".to_string(),
            ],
            telemetry_enabled: false,
        }
    }
}

impl Default for ChunkingConfig {
    fn default() -> Self {
        Self {
            min_chunk_size: 1024 * 1024,      // 1MB
            avg_chunk_size: 4 * 1024 * 1024,  // 4MB
            max_chunk_size: 16 * 1024 * 1024, // 16MB
            window_size: 64,
        }
    }
}

impl Default for CompressionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            level: 3,
            use_dictionaries: true,
            skip_extensions: vec![
                "jpg".to_string(),
                "jpeg".to_string(),
                "png".to_string(),
                "gif".to_string(),
                "mp4".to_string(),
                "mkv".to_string(),
                "avi".to_string(),
                "zip".to_string(),
                "gz".to_string(),
                "bz2".to_string(),
                "xz".to_string(),
                "7z".to_string(),
                "rar".to_string(),
            ],
        }
    }
}

impl Default for ConcurrencyConfig {
    fn default() -> Self {
        Self {
            worker_threads: 0, // Auto-detect
            queue_size: 1000,
            read_buffer_size: 1024 * 1024, // 1MB
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            packfile_size: 128 * 1024 * 1024, // 128MB
            auto_repack: true,
            gc_threshold: 0.7, // Repack when less than 70% of space is used
        }
    }
}

impl Config {
    pub fn load_or_default(repo_path: &PathBuf) -> Result<Self> {
        let config_path = repo_path.join("config.json");

        if config_path.exists() {
            let content = std::fs::read_to_string(&config_path)?;
            let mut config: Config = serde_json::from_str(&content)?;
            config.repo_path = repo_path.clone();
            Ok(config)
        } else {
            let mut config = Config::default();
            config.repo_path = repo_path.clone();
            Ok(config)
        }
    }

    pub fn save(&self) -> Result<()> {
        let config_path = self.repo_path.join("config.json");
        let content = serde_json::to_string_pretty(self)?;
        std::fs::write(&config_path, content)?;
        Ok(())
    }

    pub fn effective_worker_threads(&self) -> usize {
        if self.concurrency.worker_threads == 0 {
            num_cpus::get().max(1)
        } else {
            self.concurrency.worker_threads
        }
    }
}
