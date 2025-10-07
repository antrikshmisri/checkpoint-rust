use checkpoint::stats::{StatsCollector, OperationType};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[test] 
fn test_stats_initialization() {
    // Just test that we can create a collector and access stats
    let collector = StatsCollector::new();
    let stats = collector.get_stats();
    // Don't test exact values due to persistent state - just ensure we can read stats
    let _ = stats.operations.total_operations;
    let _ = stats.storage.total_size_processed;
}

#[test]
fn test_file_processing_stats() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_files = initial_stats.storage.total_files_processed;
    let initial_size = initial_stats.storage.total_size_processed;
    
    // Process some files
    collector.record_file_processed(100);
    collector.record_file_processed(200);
    collector.record_file_processed(300);
    
    let stats = collector.get_stats();
    assert_eq!(stats.storage.total_files_processed, initial_files + 3);
    assert_eq!(stats.storage.total_size_processed, initial_size + 600);
}

#[test]
fn test_bytes_processing_stats() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_size = initial_stats.storage.total_size_processed;
    
    // Process some files with different sizes
    collector.record_file_processed(1024);
    collector.record_file_processed(2048);
    collector.record_file_processed(512);
    
    let stats = collector.get_stats();
    assert_eq!(stats.storage.total_size_processed, initial_size + 3584); // 1024 + 2048 + 512
}

#[test]
fn test_operation_recording() {
    let collector = StatsCollector::new();
    let operation_type = OperationType::Create;
    let duration = Duration::from_millis(100);
    
    let initial_stats = collector.get_stats();
    let initial_ops = initial_stats.operations.total_operations;
    let initial_success = initial_stats.operations.successful_operations;
    let initial_creates = initial_stats.operations.create_operations;
    
    // Record a successful operation
    collector.record_operation(operation_type, true, duration);
    
    let stats = collector.get_stats();
    assert_eq!(stats.operations.total_operations, initial_ops + 1);
    assert_eq!(stats.operations.successful_operations, initial_success + 1);
    assert_eq!(stats.operations.create_operations, initial_creates + 1);
}

#[test]
fn test_combined_statistics() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_files = initial_stats.storage.total_files_processed;
    let initial_size = initial_stats.storage.total_size_processed;
    let initial_ops = initial_stats.operations.total_operations;
    
    // Process files and record operations
    collector.record_file_processed(1024);
    collector.record_operation(OperationType::Create, true, Duration::from_millis(50));
    
    let stats = collector.get_stats();
    assert_eq!(stats.storage.total_files_processed, initial_files + 1);
    assert_eq!(stats.storage.total_size_processed, initial_size + 1024);
    assert_eq!(stats.operations.total_operations, initial_ops + 1);
}

#[test]
fn test_failed_operations() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_total = initial_stats.operations.total_operations;
    let initial_failed = initial_stats.operations.failed_operations;
    let initial_success = initial_stats.operations.successful_operations;
    
    // Record failed operations
    collector.record_operation(OperationType::Create, false, Duration::from_millis(10));
    collector.record_operation(OperationType::Restore, false, Duration::from_millis(20));
    
    let stats = collector.get_stats();
    assert_eq!(stats.operations.total_operations, initial_total + 2);
    assert_eq!(stats.operations.failed_operations, initial_failed + 2);
    assert_eq!(stats.operations.successful_operations, initial_success);
}

#[test]
fn test_operation_type_counters() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_creates = initial_stats.operations.create_operations;
    let initial_restores = initial_stats.operations.restore_operations;
    let initial_verifies = initial_stats.operations.verify_operations;
    let initial_gcs = initial_stats.operations.gc_operations;
    
    // Record different operation types
    collector.record_operation(OperationType::Create, true, Duration::from_millis(10));
    collector.record_operation(OperationType::Restore, true, Duration::from_millis(20));
    collector.record_operation(OperationType::Verify, true, Duration::from_millis(30));
    collector.record_operation(OperationType::GarbageCollect, true, Duration::from_millis(40));
    
    let stats = collector.get_stats();
    assert_eq!(stats.operations.create_operations, initial_creates + 1);
    assert_eq!(stats.operations.restore_operations, initial_restores + 1);
    assert_eq!(stats.operations.verify_operations, initial_verifies + 1);
    assert_eq!(stats.operations.gc_operations, initial_gcs + 1);
}

#[test]
fn test_chunk_recording() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_unique = initial_stats.deduplication.unique_chunks;
    let initial_duplicates = initial_stats.deduplication.duplicate_chunks_found;
    let initial_stored = initial_stats.storage.total_size_stored;
    let initial_saved = initial_stats.deduplication.space_saved_bytes;
    
    // Record unique chunks
    collector.record_chunk(1024, false, Duration::from_millis(10));
    collector.record_chunk(2048, false, Duration::from_millis(15));
    
    // Record duplicate chunk
    collector.record_chunk(1024, true, Duration::from_millis(5));
    
    let stats = collector.get_stats();
    assert_eq!(stats.deduplication.unique_chunks, initial_unique + 2);
    assert_eq!(stats.deduplication.duplicate_chunks_found, initial_duplicates + 1);
    assert_eq!(stats.deduplication.space_saved_bytes, initial_saved + 1024);
    assert_eq!(stats.storage.total_size_stored, initial_stored + 3072); // 1024 + 2048
}

#[test]
fn test_performance_metrics() {
    let collector = StatsCollector::new();
    
    let initial_stats = collector.get_stats();
    let initial_ops = initial_stats.operations.total_operations;
    let initial_time = initial_stats.performance.total_processing_time;
    
    // Record operations with different durations
    collector.record_operation(OperationType::Create, true, Duration::from_millis(100));
    collector.record_operation(OperationType::Create, true, Duration::from_millis(200));
    
    let stats = collector.get_stats();
    assert_eq!(stats.operations.total_operations, initial_ops + 2);
    assert_eq!(stats.performance.total_processing_time, initial_time + Duration::from_millis(300));
    
    let expected_avg = (initial_time + Duration::from_millis(300)) / (initial_ops + 2) as u32;
    assert_eq!(stats.performance.average_operation_time, expected_avg);
}

#[test]
fn test_concurrent_stats_collection() {
    let collector = Arc::new(StatsCollector::new());
    
    let initial_stats = collector.get_stats();
    let initial_files = initial_stats.storage.total_files_processed;
    let initial_size = initial_stats.storage.total_size_processed;
    
    let mut handles = vec![];
    
    // Spawn 10 threads that each process files concurrently
    for i in 0..10 {
        let collector_clone = Arc::clone(&collector);
        let handle = thread::spawn(move || {
            collector_clone.record_file_processed(100 * (i as u64 + 1));
        });
        handles.push(handle);
    }
    
    // Wait for all threads to complete
    for handle in handles {
        handle.join().unwrap();
    }
    
    let stats = collector.get_stats();
    assert_eq!(stats.storage.total_files_processed, initial_files + 10);
    // Sum should be 100 + 200 + 300 + ... + 1000 = 5500
    let expected_bytes: u64 = (1..=10).map(|i| 100 * i).sum();
    assert_eq!(stats.storage.total_size_processed, initial_size + expected_bytes);
}