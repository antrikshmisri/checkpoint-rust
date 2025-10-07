use criterion::{black_box, criterion_group, criterion_main, Criterion, BenchmarkId};
use checkpoint::chunking::{ContentDefinedChunker, FixedSizeChunker};
use checkpoint::config::ChunkingConfig;

fn benchmark_chunking(c: &mut Criterion) {
    let mut group = c.benchmark_group("chunking");
    
    // Test data sizes
    let sizes = vec![1024 * 1024, 10 * 1024 * 1024, 100 * 1024 * 1024]; // 1MB, 10MB, 100MB
    
    for size in sizes {
        let data: Vec<u8> = (0..size).map(|i| (i % 256) as u8).collect();
        
        // Benchmark content-defined chunking
        group.bench_with_input(
            BenchmarkId::new("content_defined", size),
            &data,
            |b, data| {
                let config = ChunkingConfig::default();
                b.iter(|| {
                    let mut chunker = ContentDefinedChunker::new(config.clone());
                    black_box(chunker.chunk_data(data, 0).unwrap())
                })
            },
        );
        
        // Benchmark fixed-size chunking
        group.bench_with_input(
            BenchmarkId::new("fixed_size", size),
            &data,
            |b, data| {
                let chunker = FixedSizeChunker::new(4 * 1024 * 1024); // 4MB chunks
                b.iter(|| {
                    black_box(chunker.chunk_data(data, 0))
                })
            },
        );
    }
    
    group.finish();
}

fn benchmark_hashing(c: &mut Criterion) {
    let mut group = c.benchmark_group("hashing");
    
    let data: Vec<u8> = (0..10_000_000).map(|i| (i % 256) as u8).collect(); // 10MB
    
    group.bench_function("blake3", |b| {
        b.iter(|| {
            black_box(blake3::hash(&data))
        })
    });
    
    group.finish();
}

criterion_group!(benches, benchmark_chunking, benchmark_hashing);
criterion_main!(benches);