use crate::config::ChunkingConfig;
use crate::error::Result;

use std::collections::VecDeque;
use std::io::Read;

/// Content-defined chunker using rolling hash
pub struct ContentDefinedChunker {
    config: ChunkingConfig,
    /// Rolling hash state
    window: VecDeque<u8>,
    /// Polynomial for rolling hash (Rabin fingerprint)
    polynomial: u64,
    /// Hash value
    hash: u64,
    /// Current chunk buffer
    chunk_buffer: Vec<u8>,
}

/// A chunk produced by the chunker
#[derive(Debug, Clone)]
pub struct Chunk {
    /// BLAKE3 hash of the chunk content
    pub id: [u8; 32],
    /// Chunk data
    pub data: Vec<u8>,
    /// Offset in original stream
    #[allow(dead_code)]
    pub offset: u64,
}

impl ContentDefinedChunker {
    pub fn new(config: ChunkingConfig) -> Self {
        let avg_chunk_size = config.avg_chunk_size;
        let window_size = config.window_size;
        Self {
            config,
            window: VecDeque::with_capacity(window_size),
            polynomial: 0x3DA3358B4DC173, // Good polynomial for Rabin fingerprint
            hash: 0,
            chunk_buffer: Vec::with_capacity(avg_chunk_size * 2),
        }
    }

    /// Chunk data from a reader, yielding chunks as they're found
    #[allow(dead_code)]
    pub fn chunk_stream<R: Read>(&mut self, mut reader: R, base_offset: u64) -> Result<Vec<Chunk>> {
        let mut chunks = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024]; // 64KB read buffer
        let mut eof = false;
        let mut current_chunk_start = base_offset;
        let mut bytes_processed = 0u64;

        while !eof {
            match reader.read(&mut buffer)? {
                0 => eof = true,
                n => {
                    for &byte in &buffer[..n] {
                        self.add_byte(byte);
                        bytes_processed += 1;

                        // Check for chunk boundary
                        if self.should_split()
                            || self.chunk_buffer.len() >= self.config.max_chunk_size
                        {
                            if self.chunk_buffer.len() >= self.config.min_chunk_size {
                                let chunk = self.create_chunk(current_chunk_start)?;
                                chunks.push(chunk);
                                current_chunk_start = base_offset + bytes_processed;
                            }
                        }
                    }
                }
            }
        }

        // Handle final chunk
        if !self.chunk_buffer.is_empty() {
            let chunk = self.create_chunk(current_chunk_start)?;
            chunks.push(chunk);
        }

        Ok(chunks)
    }

    /// Chunk entire data at once (for smaller files)
    pub fn chunk_data(&mut self, data: &[u8], base_offset: u64) -> Result<Vec<Chunk>> {
        let mut chunks = Vec::new();
        let mut current_chunk_start = base_offset;
        let mut bytes_processed = 0usize;

        for &byte in data {
            self.add_byte(byte);
            bytes_processed += 1;

            // Check for chunk boundary
            if self.should_split() || self.chunk_buffer.len() >= self.config.max_chunk_size {
                if self.chunk_buffer.len() >= self.config.min_chunk_size {
                    let chunk = self.create_chunk(current_chunk_start)?;
                    chunks.push(chunk);
                    current_chunk_start = base_offset + bytes_processed as u64;
                }
            }
        }

        // Handle final chunk
        if !self.chunk_buffer.is_empty() {
            let chunk = self.create_chunk(current_chunk_start)?;
            chunks.push(chunk);
        }

        Ok(chunks)
    }

    /// Add a byte to the rolling window and update hash
    fn add_byte(&mut self, byte: u8) {
        self.chunk_buffer.push(byte);

        // Update rolling hash window
        if self.window.len() >= self.config.window_size {
            if let Some(old_byte) = self.window.pop_front() {
                // Remove old byte from hash
                self.hash = self.hash.wrapping_sub(
                    (old_byte as u64).wrapping_mul(
                        self.polynomial
                            .wrapping_pow((self.config.window_size - 1) as u32),
                    ),
                );
            }
        }

        self.window.push_back(byte);

        // Add new byte to hash
        self.hash = self
            .hash
            .wrapping_mul(self.polynomial)
            .wrapping_add(byte as u64);
    }

    /// Determine if we should split at current position
    fn should_split(&self) -> bool {
        if self.chunk_buffer.len() < self.config.min_chunk_size {
            return false;
        }

        // Use mask to get desired average chunk size
        // The mask determines split probability: smaller mask = larger chunks
        let mask = (self.config.avg_chunk_size - 1) as u64;
        (self.hash & mask) == 0
    }

    /// Create chunk from current buffer and reset state
    fn create_chunk(&mut self, offset: u64) -> Result<Chunk> {
        let data = std::mem::take(&mut self.chunk_buffer);
        let id = blake3::hash(&data);

        // Reset chunker state
        self.window.clear();
        self.hash = 0;
        self.chunk_buffer.clear();

        Ok(Chunk {
            id: *id.as_bytes(),
            data,
            offset,
        })
    }

    /// Reset chunker state
    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.window.clear();
        self.hash = 0;
        self.chunk_buffer.clear();
    }
}

/// Fast chunker for already-chunked data or when CDC is not needed
#[allow(dead_code)]
pub struct FixedSizeChunker {
    chunk_size: usize,
}

impl FixedSizeChunker {
    #[allow(dead_code)]
    pub fn new(chunk_size: usize) -> Self {
        Self { chunk_size }
    }

    #[allow(dead_code)]
    pub fn chunk_data(&self, data: &[u8], base_offset: u64) -> Vec<Chunk> {
        data.chunks(self.chunk_size)
            .enumerate()
            .map(|(i, chunk_data)| {
                let id = blake3::hash(chunk_data);
                Chunk {
                    id: *id.as_bytes(),
                    data: chunk_data.to_vec(),
                    offset: base_offset + (i * self.chunk_size) as u64,
                }
            })
            .collect()
    }
}

/// Parallel chunking utilities
pub mod parallel {
    use super::*;
    use std::sync::Arc;
    use tokio::task;

    /// Chunk multiple files in parallel
    #[allow(dead_code)]
    pub async fn chunk_files_parallel(
        files: Vec<(std::path::PathBuf, Vec<u8>)>,
        config: ChunkingConfig,
        max_concurrent: usize,
    ) -> Result<Vec<(std::path::PathBuf, Vec<Chunk>)>> {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(max_concurrent));
        let mut tasks = Vec::new();

        for (path, data) in files {
            let config = config.clone();
            let semaphore = semaphore.clone();

            let task = task::spawn(async move {
                let _permit = semaphore.acquire().await.unwrap();
                let mut chunker = ContentDefinedChunker::new(config);
                let chunks = chunker.chunk_data(&data, 0)?;
                Ok::<_, crate::error::CheckpointError>((path, chunks))
            });

            tasks.push(task);
        }

        let mut results = Vec::new();
        for task in tasks {
            results.push(task.await.unwrap()?);
        }

        Ok(results)
    }
}

/// Utilities for chunk analysis and debugging
pub mod analysis {
    use super::*;
    use std::collections::HashMap;

    #[derive(Debug, Default)]
    #[allow(dead_code)]
    pub struct ChunkingStats {
        pub total_chunks: usize,
        pub total_size: u64,
        pub min_chunk_size: usize,
        pub max_chunk_size: usize,
        pub avg_chunk_size: f64,
        pub dedup_ratio: f64,
        pub size_histogram: HashMap<usize, usize>, // size_bucket -> count
    }

    impl ChunkingStats {
        #[allow(dead_code)]
        pub fn analyze(chunks: &[Chunk]) -> Self {
            if chunks.is_empty() {
                return Self::default();
            }

            let mut stats = Self::default();
            let mut unique_chunks = std::collections::HashSet::new();
            let mut total_unique_size = 0u64;

            stats.total_chunks = chunks.len();
            stats.min_chunk_size = chunks[0].data.len();
            stats.max_chunk_size = chunks[0].data.len();

            for chunk in chunks {
                let size = chunk.data.len();
                stats.total_size += size as u64;
                stats.min_chunk_size = stats.min_chunk_size.min(size);
                stats.max_chunk_size = stats.max_chunk_size.max(size);

                // Histogram buckets: powers of 2
                let bucket = (size / 1024).next_power_of_two().max(1);
                *stats.size_histogram.entry(bucket).or_insert(0) += 1;

                // Deduplication analysis
                if unique_chunks.insert(chunk.id) {
                    total_unique_size += size as u64;
                }
            }

            stats.avg_chunk_size = stats.total_size as f64 / stats.total_chunks as f64;
            stats.dedup_ratio = if stats.total_size > 0 {
                total_unique_size as f64 / stats.total_size as f64
            } else {
                1.0
            };

            stats
        }

        #[allow(dead_code)]
        pub fn print_report(&self) {
            println!("Chunking Statistics:");
            println!("  Total chunks: {}", self.total_chunks);
            println!(
                "  Total size: {} bytes ({:.2} MB)",
                self.total_size,
                self.total_size as f64 / 1024.0 / 1024.0
            );
            println!(
                "  Chunk sizes: {} - {} bytes",
                self.min_chunk_size, self.max_chunk_size
            );
            println!("  Average chunk size: {:.0} bytes", self.avg_chunk_size);
            println!("  Deduplication ratio: {:.2}%", self.dedup_ratio * 100.0);

            if !self.size_histogram.is_empty() {
                println!("  Size distribution:");
                let mut buckets: Vec<_> = self.size_histogram.iter().collect();
                buckets.sort_by_key(|&(size, _)| size);
                for (&size_kb, &count) in buckets {
                    println!("    {:4} KB: {:6} chunks", size_kb, count);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fixed_size_chunking() {
        let chunker = FixedSizeChunker::new(1024);
        let data = vec![42u8; 3000]; // 3KB of data
        let chunks = chunker.chunk_data(&data, 0);

        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].data.len(), 1024);
        assert_eq!(chunks[1].data.len(), 1024);
        assert_eq!(chunks[2].data.len(), 952); // remainder
    }

    #[test]
    fn test_content_defined_chunking() {
        let config = ChunkingConfig {
            min_chunk_size: 100,
            avg_chunk_size: 512,
            max_chunk_size: 2048,
            window_size: 64,
        };

        let mut chunker = ContentDefinedChunker::new(config);
        let data = vec![42u8; 5000]; // 5KB of identical data
        let chunks = chunker.chunk_data(&data, 0).unwrap();

        // With identical data, we should get deterministic chunking
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|c| c.data.len() >= 100));
        assert!(chunks.iter().all(|c| c.data.len() <= 2048));
    }

    #[test]
    fn test_chunking_stats() {
        let chunks = vec![
            Chunk {
                id: [0; 32],
                data: vec![0; 1000],
                offset: 0,
            },
            Chunk {
                id: [1; 32],
                data: vec![1; 2000],
                offset: 1000,
            },
            Chunk {
                id: [0; 32],
                data: vec![0; 1000],
                offset: 3000,
            }, // Duplicate
        ];

        let stats = analysis::ChunkingStats::analyze(&chunks);
        assert_eq!(stats.total_chunks, 3);
        assert_eq!(stats.total_size, 4000);
        assert_eq!(stats.min_chunk_size, 1000);
        assert_eq!(stats.max_chunk_size, 2000);
        assert!((stats.dedup_ratio - 0.75).abs() < 0.01); // 3000/4000 = 0.75
    }
}
