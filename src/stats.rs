use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Statistics tracking for checkpoint operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointStats {
    // Operation counters
    pub operations: OperationStats,
    // Storage metrics
    pub storage: StorageStats,
    // Performance metrics
    pub performance: PerformanceStats,
    // Deduplication metrics
    pub deduplication: DeduplicationStats,
    // Compression metrics
    pub compression: CompressionStats,
    // Encryption metrics
    pub encryption: EncryptionStats,
    // Session info
    pub session: SessionStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationStats {
    pub total_operations: u64,
    pub successful_operations: u64,
    pub failed_operations: u64,
    pub create_operations: u64,
    pub restore_operations: u64,
    pub verify_operations: u64,
    pub gc_operations: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageStats {
    pub total_size_processed: u64,
    pub total_size_stored: u64,
    pub total_chunks_created: u64,
    pub total_chunks_stored: u64,
    pub total_files_processed: u64,
    pub active_packfiles: u64,
    pub total_packfile_size: u64,
    pub index_size: u64,
    pub manifest_count: u64,
    pub average_chunk_size: f64,
    pub largest_chunk_size: u64,
    pub smallest_chunk_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerformanceStats {
    pub total_processing_time: Duration,
    pub average_operation_time: Duration,
    pub chunking_time: Duration,
    pub hashing_time: Duration,
    pub encryption_time: Duration,
    pub compression_time: Duration,
    pub io_time: Duration,
    pub network_time: Duration,
    pub throughput_mb_per_sec: f64,
    pub chunks_per_second: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeduplicationStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub duplicate_chunks_found: u64,
    pub unique_chunks: u64,
    pub deduplication_ratio: f64, // 0.0 = no dedup, 1.0 = perfect dedup
    pub space_saved_bytes: u64,
    pub space_saved_percentage: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressionStats {
    pub bytes_before_compression: u64,
    pub bytes_after_compression: u64,
    pub compression_ratio: f64,
    pub compression_time: Duration,
    pub compressed_chunks: u64,
    pub uncompressed_chunks: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptionStats {
    pub chunks_encrypted: u64,
    pub chunks_decrypted: u64,
    pub encryption_time: Duration,
    pub decryption_time: Duration,
    pub signatures_created: u64,
    pub signatures_verified: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionStats {
    pub session_start: SystemTime,
    pub last_operation: SystemTime,
    pub uptime: Duration,
    pub memory_usage_mb: f64,
    pub cpu_usage_percentage: f64,
}

/// Thread-safe statistics collector
pub struct StatsCollector {
    stats: Arc<Mutex<CheckpointStats>>,
    session_start: Instant,
    #[cfg(not(test))]
    flush_state: Arc<Mutex<FlushState>>,
}

#[cfg(not(test))]
struct FlushState {
    last_flush: Instant,
    dirty: bool,
}

impl StatsCollector {
    #[cfg(not(test))]
    const FLUSH_INTERVAL: Duration = Duration::from_secs(2);

    pub fn new() -> Self {
        let now = SystemTime::now();
        let collector = Self {
            stats: Arc::new(Mutex::new(CheckpointStats {
                operations: OperationStats::default(),
                storage: StorageStats::default(),
                performance: PerformanceStats::default(),
                deduplication: DeduplicationStats::default(),
                compression: CompressionStats::default(),
                encryption: EncryptionStats::default(),
                session: SessionStats {
                    session_start: now,
                    last_operation: now,
                    uptime: Duration::from_secs(0),
                    memory_usage_mb: 0.0,
                    cpu_usage_percentage: 0.0,
                },
            })),
            session_start: Instant::now(),
            #[cfg(not(test))]
            flush_state: Arc::new(Mutex::new(FlushState {
                last_flush: Instant::now(),
                dirty: false,
            })),
        };

        // Try to load persistent stats (skip in tests)
        #[cfg(not(test))]
        if let Ok(persistent_stats) = collector.load_persistent_stats() {
            let mut stats = collector.stats.lock().unwrap();
            // Merge persistent stats with current session
            stats.operations = persistent_stats.operations;
            stats.storage = persistent_stats.storage;
            stats.performance = persistent_stats.performance;
            stats.deduplication = persistent_stats.deduplication;
            stats.compression = persistent_stats.compression;
            stats.encryption = persistent_stats.encryption;
            // Keep current session info but update start if this is the first session
        }

        collector
    }

    fn get_stats_file_path() -> std::path::PathBuf {
        if let Ok(current_dir) = std::env::current_dir() {
            if let Some(repo_path) = Self::find_repo_path_from(&current_dir) {
                return repo_path.join("stats.json");
            }
        }
        // Fallback to temp directory
        std::env::temp_dir().join("checkpoint-stats.json")
    }

    fn find_repo_path_from(start_path: &std::path::Path) -> Option<std::path::PathBuf> {
        let mut current = start_path;
        while let Some(parent) = current.parent() {
            let repo_path = current.join(".checkpoint");
            if repo_path.exists() && repo_path.is_dir() {
                return Some(repo_path);
            }
            current = parent;
        }
        None
    }

    #[cfg(not(test))]
    fn load_persistent_stats(&self) -> Result<CheckpointStats, Box<dyn std::error::Error>> {
        let stats_path = Self::get_stats_file_path();
        let contents = std::fs::read_to_string(stats_path)?;
        let stats: CheckpointStats = serde_json::from_str(&contents)?;
        Ok(stats)
    }

    #[cfg(not(test))]
    fn save_persistent_stats(&self) -> Result<(), Box<dyn std::error::Error>> {
        let stats_path = Self::get_stats_file_path();
        if let Some(parent) = stats_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let stats = self.stats.lock().unwrap().clone();
        let contents = serde_json::to_string_pretty(&stats)?;
        std::fs::write(stats_path, contents)?;
        Ok(())
    }

    #[cfg(not(test))]
    fn flush_now(&self) {
        if self.save_persistent_stats().is_ok() {
            if let Ok(mut state) = self.flush_state.lock() {
                state.dirty = false;
                state.last_flush = Instant::now();
            }
        }
    }

    #[cfg(test)]
    fn flush_now(&self) {}

    #[cfg(not(test))]
    fn mark_dirty(&self) {
        if let Ok(mut state) = self.flush_state.lock() {
            state.dirty = true;
            if state.last_flush.elapsed() >= Self::FLUSH_INTERVAL {
                drop(state);
                self.flush_now();
            }
        }
    }

    #[cfg(test)]
    fn mark_dirty(&self) {}

    /// Record a checkpoint operation
    pub fn record_operation(&self, op_type: OperationType, success: bool, duration: Duration) {
        let mut stats = self.stats.lock().unwrap();
        stats.operations.total_operations += 1;

        if success {
            stats.operations.successful_operations += 1;
        } else {
            stats.operations.failed_operations += 1;
        }

        match op_type {
            OperationType::Create => stats.operations.create_operations += 1,
            OperationType::Restore => stats.operations.restore_operations += 1,
            OperationType::Verify => stats.operations.verify_operations += 1,
            OperationType::GarbageCollect => stats.operations.gc_operations += 1,
        }

        stats.performance.total_processing_time += duration;
        let total_ops = stats.operations.total_operations as u128;
        stats.performance.average_operation_time = if total_ops > 0 {
            let total_nanos = stats.performance.total_processing_time.as_nanos();
            let avg_nanos = total_nanos / total_ops;
            let clamped = std::cmp::min(avg_nanos, u64::MAX as u128);
            Duration::from_nanos(clamped as u64)
        } else {
            Duration::from_secs(0)
        };
        stats.session.last_operation = SystemTime::now();
        stats.session.uptime = self.session_start.elapsed();

        drop(stats); // Release the lock
        self.flush_now();
    }

    /// Record file processing stats
    pub fn record_file_processed(&self, size: u64) {
        let mut stats = self.stats.lock().unwrap();
        stats.storage.total_files_processed += 1;
        stats.storage.total_size_processed += size;

        drop(stats); // Release the lock
        self.mark_dirty();
    }

    /// Record chunk creation/storage
    pub fn record_chunk(&self, size: u64, is_duplicate: bool, processing_time: Duration) {
        let mut stats = self.stats.lock().unwrap();

        if is_duplicate {
            stats.deduplication.cache_hits += 1;
            stats.deduplication.duplicate_chunks_found += 1;
            stats.deduplication.space_saved_bytes += size;
        } else {
            stats.deduplication.cache_misses += 1;
            stats.deduplication.unique_chunks += 1;
            stats.storage.total_chunks_created += 1;
            stats.storage.total_chunks_stored += 1;
            stats.storage.total_size_stored += size;

            // Update chunk size stats
            if stats.storage.smallest_chunk_size == 0 || size < stats.storage.smallest_chunk_size {
                stats.storage.smallest_chunk_size = size;
            }
            if size > stats.storage.largest_chunk_size {
                stats.storage.largest_chunk_size = size;
            }

            stats.storage.average_chunk_size =
                stats.storage.total_size_stored as f64 / stats.storage.total_chunks_stored as f64;
        }

        // Update deduplication ratio
        let total_chunks = stats.deduplication.cache_hits + stats.deduplication.cache_misses;
        if total_chunks > 0 {
            stats.deduplication.deduplication_ratio =
                stats.deduplication.cache_hits as f64 / total_chunks as f64;

            let original_size = stats.storage.total_size_processed;
            if original_size > 0 {
                stats.deduplication.space_saved_percentage =
                    (stats.deduplication.space_saved_bytes as f64 / original_size as f64) * 100.0;
            }
        }

        stats.performance.chunking_time += processing_time;

        // Update throughput
        let total_time = stats.performance.total_processing_time.as_secs_f64();
        if total_time > 0.0 {
            stats.performance.throughput_mb_per_sec =
                (stats.storage.total_size_processed as f64 / 1024.0 / 1024.0) / total_time;
            stats.performance.chunks_per_second =
                stats.storage.total_chunks_created as f64 / total_time;
        }

        drop(stats); // Release the lock
        self.mark_dirty();
    }

    /// Record hashing operation
    #[allow(dead_code)]
    pub fn record_hashing(&self, duration: Duration) {
        let mut stats = self.stats.lock().unwrap();
        stats.performance.hashing_time += duration;
    }

    /// Record compression stats
    #[allow(dead_code)]
    pub fn record_compression(
        &self,
        before_size: u64,
        after_size: u64,
        duration: Duration,
        compressed: bool,
    ) {
        let mut stats = self.stats.lock().unwrap();

        if compressed {
            stats.compression.compressed_chunks += 1;
            stats.compression.bytes_before_compression += before_size;
            stats.compression.bytes_after_compression += after_size;
        } else {
            stats.compression.uncompressed_chunks += 1;
        }

        stats.compression.compression_time += duration;

        // Update compression ratio
        if stats.compression.bytes_before_compression > 0 {
            stats.compression.compression_ratio = stats.compression.bytes_after_compression as f64
                / stats.compression.bytes_before_compression as f64;
        }
    }

    /// Record encryption operation
    #[allow(dead_code)]
    pub fn record_encryption(&self, duration: Duration, operation: EncryptionOperation) {
        let mut stats = self.stats.lock().unwrap();

        match operation {
            EncryptionOperation::Encrypt => {
                stats.encryption.chunks_encrypted += 1;
                stats.encryption.encryption_time += duration;
            }
            EncryptionOperation::Decrypt => {
                stats.encryption.chunks_decrypted += 1;
                stats.encryption.decryption_time += duration;
            }
            EncryptionOperation::Sign => {
                stats.encryption.signatures_created += 1;
            }
            EncryptionOperation::Verify => {
                stats.encryption.signatures_verified += 1;
            }
        }

        stats.performance.encryption_time += duration;
    }

    /// Record I/O operation
    #[allow(dead_code)]
    pub fn record_io(&self, duration: Duration) {
        let mut stats = self.stats.lock().unwrap();
        stats.performance.io_time += duration;
    }

    /// Update storage info
    #[allow(dead_code)]
    pub fn update_storage_info(
        &self,
        packfiles: u64,
        packfile_size: u64,
        index_size: u64,
        manifest_count: u64,
    ) {
        let mut stats = self.stats.lock().unwrap();
        stats.storage.active_packfiles = packfiles;
        stats.storage.total_packfile_size = packfile_size;
        stats.storage.index_size = index_size;
        stats.storage.manifest_count = manifest_count;
    }

    /// Get current stats (thread-safe)
    pub fn get_stats(&self) -> CheckpointStats {
        let mut stats = self.stats.lock().unwrap().clone();

        // Update session info
        stats.session.uptime = self.session_start.elapsed();

        // Get memory usage (simplified)
        #[cfg(target_os = "macos")]
        {
            stats.session.memory_usage_mb = self.get_memory_usage_mb();
        }

        stats
    }

    /// Reset all statistics
    pub fn reset(&self) {
        let mut stats = self.stats.lock().unwrap();
        *stats = CheckpointStats {
            operations: OperationStats::default(),
            storage: StorageStats::default(),
            performance: PerformanceStats::default(),
            deduplication: DeduplicationStats::default(),
            compression: CompressionStats::default(),
            encryption: EncryptionStats::default(),
            session: SessionStats {
                session_start: SystemTime::now(),
                last_operation: SystemTime::now(),
                uptime: Duration::from_secs(0),
                memory_usage_mb: 0.0,
                cpu_usage_percentage: 0.0,
            },
        };

        drop(stats); // Release the lock

        // Clear persistent stats file
        let stats_path = Self::get_stats_file_path();
        let _ = std::fs::remove_file(stats_path);
    }

    /// Print detailed statistics report
    pub fn print_detailed_report(&self) {
        let stats = self.get_stats();

        println!("🔥 CHECKPOINT PERFORMANCE STATISTICS");
        println!("=====================================");

        // Operations Overview
        println!("\n📊 OPERATIONS:");
        println!("  Total Operations: {}", stats.operations.total_operations);
        println!(
            "  ✅ Successful: {} ({:.1}%)",
            stats.operations.successful_operations,
            if stats.operations.total_operations > 0 {
                (stats.operations.successful_operations as f64
                    / stats.operations.total_operations as f64)
                    * 100.0
            } else {
                0.0
            }
        );
        println!("  ❌ Failed: {}", stats.operations.failed_operations);
        println!("  📝 Creates: {}", stats.operations.create_operations);
        println!("  🔄 Restores: {}", stats.operations.restore_operations);
        println!("  ✅ Verifies: {}", stats.operations.verify_operations);
        println!("  🗑️  GC Operations: {}", stats.operations.gc_operations);

        // Storage Stats
        println!("\n💾 STORAGE:");
        println!("  Files Processed: {}", stats.storage.total_files_processed);
        println!(
            "  Data Processed: {:.2} MB",
            stats.storage.total_size_processed as f64 / 1024.0 / 1024.0
        );
        println!(
            "  Data Stored: {:.2} MB",
            stats.storage.total_size_stored as f64 / 1024.0 / 1024.0
        );
        println!("  Total Chunks: {}", stats.storage.total_chunks_created);
        println!(
            "  Avg Chunk Size: {:.1} KB",
            stats.storage.average_chunk_size / 1024.0
        );
        println!(
            "  Chunk Range: {} B - {} KB",
            stats.storage.smallest_chunk_size,
            stats.storage.largest_chunk_size / 1024
        );
        println!("  Active Packfiles: {}", stats.storage.active_packfiles);
        println!(
            "  Packfile Size: {:.2} MB",
            stats.storage.total_packfile_size as f64 / 1024.0 / 1024.0
        );
        println!(
            "  Index Size: {:.2} KB",
            stats.storage.index_size as f64 / 1024.0
        );
        println!("  Checkpoints: {}", stats.storage.manifest_count);

        // Performance
        println!("\n⚡ PERFORMANCE:");
        println!(
            "  Total Time: {:.2}s",
            stats.performance.total_processing_time.as_secs_f64()
        );
        println!(
            "  Avg Operation: {:.2}s",
            stats.performance.average_operation_time.as_secs_f64()
        );
        println!(
            "  Throughput: {:.1} MB/s",
            stats.performance.throughput_mb_per_sec
        );
        println!("  Chunks/sec: {:.1}", stats.performance.chunks_per_second);

        // Time breakdown
        println!("\n⏱️  TIME BREAKDOWN:");
        println!(
            "  Chunking: {:.2}s ({:.1}%)",
            stats.performance.chunking_time.as_secs_f64(),
            self.percentage(
                stats.performance.chunking_time,
                stats.performance.total_processing_time
            )
        );
        println!(
            "  Hashing: {:.2}s ({:.1}%)",
            stats.performance.hashing_time.as_secs_f64(),
            self.percentage(
                stats.performance.hashing_time,
                stats.performance.total_processing_time
            )
        );
        println!(
            "  Encryption: {:.2}s ({:.1}%)",
            stats.performance.encryption_time.as_secs_f64(),
            self.percentage(
                stats.performance.encryption_time,
                stats.performance.total_processing_time
            )
        );
        println!(
            "  Compression: {:.2}s ({:.1}%)",
            stats.performance.compression_time.as_secs_f64(),
            self.percentage(
                stats.performance.compression_time,
                stats.performance.total_processing_time
            )
        );
        println!(
            "  I/O: {:.2}s ({:.1}%)",
            stats.performance.io_time.as_secs_f64(),
            self.percentage(
                stats.performance.io_time,
                stats.performance.total_processing_time
            )
        );

        // Deduplication
        println!("\n🔄 DEDUPLICATION:");
        println!(
            "  Cache Hits: {} ({:.1}%)",
            stats.deduplication.cache_hits,
            if stats.deduplication.cache_hits + stats.deduplication.cache_misses > 0 {
                (stats.deduplication.cache_hits as f64
                    / (stats.deduplication.cache_hits + stats.deduplication.cache_misses) as f64)
                    * 100.0
            } else {
                0.0
            }
        );
        println!("  Cache Misses: {}", stats.deduplication.cache_misses);
        println!(
            "  Duplicate Chunks: {}",
            stats.deduplication.duplicate_chunks_found
        );
        println!("  Unique Chunks: {}", stats.deduplication.unique_chunks);
        println!(
            "  Dedup Ratio: {:.1}%",
            stats.deduplication.deduplication_ratio * 100.0
        );
        println!(
            "  Space Saved: {:.2} MB ({:.1}%)",
            stats.deduplication.space_saved_bytes as f64 / 1024.0 / 1024.0,
            stats.deduplication.space_saved_percentage
        );

        // Compression
        if stats.compression.compressed_chunks > 0 {
            println!("\n📦 COMPRESSION:");
            println!(
                "  Compressed Chunks: {}",
                stats.compression.compressed_chunks
            );
            println!(
                "  Uncompressed Chunks: {}",
                stats.compression.uncompressed_chunks
            );
            println!(
                "  Before: {:.2} MB",
                stats.compression.bytes_before_compression as f64 / 1024.0 / 1024.0
            );
            println!(
                "  After: {:.2} MB",
                stats.compression.bytes_after_compression as f64 / 1024.0 / 1024.0
            );
            println!(
                "  Compression Ratio: {:.1}%",
                (1.0 - stats.compression.compression_ratio) * 100.0
            );
            println!(
                "  Compression Time: {:.2}s",
                stats.compression.compression_time.as_secs_f64()
            );
        }

        // Encryption
        println!("\n🔐 ENCRYPTION:");
        println!("  Chunks Encrypted: {}", stats.encryption.chunks_encrypted);
        println!("  Chunks Decrypted: {}", stats.encryption.chunks_decrypted);
        println!(
            "  Signatures Created: {}",
            stats.encryption.signatures_created
        );
        println!(
            "  Signatures Verified: {}",
            stats.encryption.signatures_verified
        );
        println!(
            "  Encryption Time: {:.2}s",
            stats.encryption.encryption_time.as_secs_f64()
        );
        println!(
            "  Decryption Time: {:.2}s",
            stats.encryption.decryption_time.as_secs_f64()
        );

        // Session
        println!("\n🖥️  SESSION:");
        println!("  Uptime: {:.1}s", stats.session.uptime.as_secs_f64());
        println!("  Memory Usage: {:.1} MB", stats.session.memory_usage_mb);
        println!(
            "  Started: {}",
            format_timestamp(stats.session.session_start)
        );
        println!(
            "  Last Operation: {}",
            format_timestamp(stats.session.last_operation)
        );
    }

    fn percentage(&self, part: Duration, total: Duration) -> f64 {
        if total.as_secs_f64() > 0.0 {
            (part.as_secs_f64() / total.as_secs_f64()) * 100.0
        } else {
            0.0
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(dead_code)]
    fn get_memory_usage_mb(&self) -> f64 {
        // Simple memory usage estimate - could be improved with process memory stats
        0.0 // Placeholder
    }

    #[cfg(not(target_os = "macos"))]
    #[allow(dead_code)]
    fn get_memory_usage_mb(&self) -> f64 {
        0.0 // Placeholder for other platforms
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum OperationType {
    Create,
    Restore,
    Verify,
    GarbageCollect,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum EncryptionOperation {
    Encrypt,
    Decrypt,
    Sign,
    Verify,
}

// Default implementations
impl Default for OperationStats {
    fn default() -> Self {
        Self {
            total_operations: 0,
            successful_operations: 0,
            failed_operations: 0,
            create_operations: 0,
            restore_operations: 0,
            verify_operations: 0,
            gc_operations: 0,
        }
    }
}

impl Default for StorageStats {
    fn default() -> Self {
        Self {
            total_size_processed: 0,
            total_size_stored: 0,
            total_chunks_created: 0,
            total_chunks_stored: 0,
            total_files_processed: 0,
            active_packfiles: 0,
            total_packfile_size: 0,
            index_size: 0,
            manifest_count: 0,
            average_chunk_size: 0.0,
            largest_chunk_size: 0,
            smallest_chunk_size: 0,
        }
    }
}

impl Default for PerformanceStats {
    fn default() -> Self {
        Self {
            total_processing_time: Duration::from_secs(0),
            average_operation_time: Duration::from_secs(0),
            chunking_time: Duration::from_secs(0),
            hashing_time: Duration::from_secs(0),
            encryption_time: Duration::from_secs(0),
            compression_time: Duration::from_secs(0),
            io_time: Duration::from_secs(0),
            network_time: Duration::from_secs(0),
            throughput_mb_per_sec: 0.0,
            chunks_per_second: 0.0,
        }
    }
}

impl Default for DeduplicationStats {
    fn default() -> Self {
        Self {
            cache_hits: 0,
            cache_misses: 0,
            duplicate_chunks_found: 0,
            unique_chunks: 0,
            deduplication_ratio: 0.0,
            space_saved_bytes: 0,
            space_saved_percentage: 0.0,
        }
    }
}

impl Default for CompressionStats {
    fn default() -> Self {
        Self {
            bytes_before_compression: 0,
            bytes_after_compression: 0,
            compression_ratio: 0.0,
            compression_time: Duration::from_secs(0),
            compressed_chunks: 0,
            uncompressed_chunks: 0,
        }
    }
}

impl Default for EncryptionStats {
    fn default() -> Self {
        Self {
            chunks_encrypted: 0,
            chunks_decrypted: 0,
            encryption_time: Duration::from_secs(0),
            decryption_time: Duration::from_secs(0),
            signatures_created: 0,
            signatures_verified: 0,
        }
    }
}

impl Drop for StatsCollector {
    fn drop(&mut self) {
        #[cfg(not(test))]
        {
            let should_flush = self
                .flush_state
                .lock()
                .map(|state| state.dirty)
                .unwrap_or(false);
            if should_flush {
                let _ = self.save_persistent_stats();
            }
        }
    }
}

fn format_timestamp(time: SystemTime) -> String {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => {
            let secs = duration.as_secs();
            let datetime = chrono::DateTime::from_timestamp(secs as i64, 0)
                .unwrap_or_else(|| chrono::DateTime::from_timestamp(0, 0).unwrap());
            datetime.format("%Y-%m-%d %H:%M:%S").to_string()
        }
        Err(_) => "Invalid timestamp".to_string(),
    }
}

/// Global stats collector instance
use std::sync::OnceLock;

static GLOBAL_STATS: OnceLock<StatsCollector> = OnceLock::new();

pub fn get_global_stats() -> &'static StatsCollector {
    GLOBAL_STATS.get_or_init(|| StatsCollector::new())
}

/// Convenience macros for recording stats
#[macro_export]
macro_rules! record_operation {
    ($op_type:expr, $success:expr, $duration:expr) => {
        crate::stats::get_global_stats().record_operation($op_type, $success, $duration);
    };
}

#[macro_export]
macro_rules! record_chunk {
    ($size:expr, $is_duplicate:expr, $duration:expr) => {
        crate::stats::get_global_stats().record_chunk($size, $is_duplicate, $duration);
    };
}

#[macro_export]
macro_rules! record_file_processed {
    ($size:expr) => {
        crate::stats::get_global_stats().record_file_processed($size);
    };
}
