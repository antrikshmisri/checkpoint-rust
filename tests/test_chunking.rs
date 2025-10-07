use checkpoint::{
    chunking::ContentDefinedChunker,
    config::ChunkingConfig,
    error::Result,
};

#[test]
fn test_content_defined_chunking_deterministic() -> Result<()> {
    let config = ChunkingConfig::default();
    let mut chunker1 = ContentDefinedChunker::new(config.clone());
    let mut chunker2 = ContentDefinedChunker::new(config);
    
    let test_data = b"This is test data that should be chunked consistently across multiple runs. It contains enough data to potentially create multiple chunks depending on the rolling hash algorithm.";
    
    // Chunk the same data multiple times
    let chunks1 = chunker1.chunk_data(test_data, 0)?;
    let chunks2 = chunker2.chunk_data(test_data, 0)?;
    
    // Results should be identical (deterministic)
    assert_eq!(chunks1.len(), chunks2.len());
    
    // Verify chunk properties
    for (c1, c2) in chunks1.iter().zip(chunks2.iter()) {
        assert_eq!(c1.id, c2.id);
        assert_eq!(c1.data, c2.data);
    }
    
    // Verify data integrity
    let mut reconstructed = Vec::new();
    for chunk in &chunks1 {
        reconstructed.extend_from_slice(&chunk.data);
    }
    assert_eq!(reconstructed, test_data);
    
    Ok(())
}

#[test] 
fn test_chunking_with_different_sizes() -> Result<()> {
    let config = ChunkingConfig::default();
    let mut chunker = ContentDefinedChunker::new(config);
    
    // Test empty data
    let empty_chunks = chunker.chunk_data(b"", 0)?;
    assert!(empty_chunks.is_empty() || (empty_chunks.len() == 1 && empty_chunks[0].data.is_empty()));
    
    // Test single byte
    let single_chunks = chunker.chunk_data(b"x", 0)?;
    assert_eq!(single_chunks.len(), 1);
    assert_eq!(single_chunks[0].data, b"x");
    
    // Test small data
    let small_data = b"Hello, World!";
    let small_chunks = chunker.chunk_data(small_data, 0)?;
    assert!(!small_chunks.is_empty());
    
    // Verify all chunks are within size limits
    for chunk in &small_chunks {
        assert!(chunk.data.len() <= 64 * 1024 * 1024); // Max chunk size
    }
    
    Ok(())
}

#[test]
fn test_large_data_chunking() -> Result<()> {
    let config = ChunkingConfig::default();
    let mut chunker = ContentDefinedChunker::new(config);
    
    // Create 1MB of test data
    let large_data = vec![42u8; 1024 * 1024];
    
    let chunks = chunker.chunk_data(&large_data, 0)?;
    
    // Should create at least one chunk
    assert!(!chunks.is_empty());
    
    // Verify no chunk exceeds maximum size
    for chunk in &chunks {
        assert!(chunk.data.len() <= 64 * 1024 * 1024);
    }
    
    // Verify data integrity
    let mut reconstructed = Vec::new();
    for chunk in &chunks {
        reconstructed.extend_from_slice(&chunk.data);
    }
    assert_eq!(reconstructed, large_data);
    
    Ok(())
}

#[test]
fn test_chunking_config_defaults() {
    let config = ChunkingConfig::default();
    
    assert!(config.min_chunk_size > 0);
    assert!(config.avg_chunk_size > config.min_chunk_size);
    assert!(config.max_chunk_size > config.avg_chunk_size);
    assert!(config.window_size > 0);
    
    // Test reasonable defaults
    assert!(config.min_chunk_size >= 1024 * 1024);       // At least 1MB
    assert!(config.max_chunk_size <= 64 * 1024 * 1024);  // At most 64MB
}

#[test]
fn test_hash_consistency() -> Result<()> {
    let config = ChunkingConfig::default();
    let mut chunker = ContentDefinedChunker::new(config);
    
    let data1 = b"First piece of data";
    let data2 = b"Second piece of data";
    let data1_copy = b"First piece of data"; // Same as data1
    
    let chunks1 = chunker.chunk_data(data1, 0)?;
    let chunks2 = chunker.chunk_data(data2, 0)?;
    let chunks1_copy = chunker.chunk_data(data1_copy, 0)?;
    
    // Different data should produce different hashes
    if !chunks1.is_empty() && !chunks2.is_empty() {
        assert_ne!(chunks1[0].id, chunks2[0].id);
    }
    
    // Same data should produce same hash
    assert_eq!(chunks1.len(), chunks1_copy.len());
    for (c1, c2) in chunks1.iter().zip(chunks1_copy.iter()) {
        assert_eq!(c1.id, c2.id);
    }
    
    Ok(())
}

#[test]
fn test_chunk_boundary_detection() -> Result<()> {
    let config = ChunkingConfig::default();
    let mut chunker = ContentDefinedChunker::new(config);
    
    // Create data with repeated patterns that might trigger chunk boundaries
    let mut pattern_data = Vec::new();
    for i in 0..1000 {
        pattern_data.extend_from_slice(format!("pattern{:04} ", i).as_bytes());
    }
    
    let chunks = chunker.chunk_data(&pattern_data, 0)?;
    
    // Verify chunks reconstruct original data
    let mut reconstructed = Vec::new();
    for chunk in &chunks {
        reconstructed.extend_from_slice(&chunk.data);
    }
    assert_eq!(reconstructed, pattern_data);
    
    // Verify chunk boundaries are content-defined (not fixed size)
    if chunks.len() > 1 {
        let mut has_different_sizes = false;
        let first_size = chunks[0].data.len();
        for chunk in &chunks {
            if chunk.data.len() != first_size {
                has_different_sizes = true;
                break;
            }
        }
        // Content-defined chunking should produce variable-sized chunks
        assert!(has_different_sizes || chunks.len() == 1);
    }
    
    Ok(())
}