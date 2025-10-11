use crate::chunking::Chunk;
use crate::config::StorageConfig;
use crate::crypto::{CryptoEngine, EncryptedChunk};
use crate::error::{CheckpointError, Result};
use lmdb::{Database, Environment, Transaction, WriteFlags};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::sync::Semaphore;

/// Repository layout:
/// .checkpoint/
/// ├── config.json
/// ├── master.key (encrypted)
/// ├── index.db (LMDB)
/// ├── objects/
/// │   ├── pack-<id>.pack
/// │   ├── pack-<id>.idx
/// │   └── loose/ (temporary loose objects)
/// └── manifests/
///     ├── <checkpoint-name>.json
///     └── refs/
///         └── current -> <checkpoint-name>

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackIndex {
    /// Pack file ID
    pub pack_id: String,
    /// Chunk ID -> (offset, size) mapping
    pub chunks: HashMap<[u8; 32], (u64, u32)>,
    /// Pack file size
    pub pack_size: u64,
    /// Creation timestamp
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkLocation {
    /// Pack file containing the chunk
    pub pack_id: String,
    /// Offset within pack file
    pub offset: u64,
    /// Compressed size in pack
    pub size: u32,
    /// Reference count for GC
    pub ref_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileManifest {
    /// File path relative to checkpoint root
    pub path: PathBuf,
    /// File size
    pub size: u64,
    /// Modification time (Unix timestamp)
    pub mtime: u64,
    /// Unix permissions
    pub mode: u32,
    /// Extended attributes
    pub xattrs: HashMap<String, Vec<u8>>,
    /// Ordered list of chunk IDs that comprise this file
    pub chunks: Vec<[u8; 32]>,
    /// File type
    pub file_type: FileType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileType {
    Regular,
    Directory,
    Symlink { target: String },
    Special, // Device files, FIFOs, etc.
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointManifest {
    /// Unique checkpoint ID
    pub id: String,
    /// Human-readable checkpoint name
    pub name: String,
    /// Creation timestamp
    pub created_at: u64,
    /// Parent checkpoint ID (for incremental checkpoints)
    pub parent: Option<String>,
    /// Root directory of the checkpoint
    pub root_path: PathBuf,
    /// List of all files in the checkpoint
    pub files: Vec<FileManifest>,
    /// Merkle root of all chunk IDs
    pub merkle_root: [u8; 32],
    /// Ed25519 signature of the manifest
    #[serde(with = "serde_bytes")]
    pub signature: [u8; 64],
    /// Optional user message
    pub message: Option<String>,
}

pub struct ContentStore {
    repo_path: PathBuf,
    config: StorageConfig,
    crypto: Arc<CryptoEngine>,

    /// LMDB environment for chunk index
    lmdb_env: Environment,
    /// Chunk location database
    chunks_db: Database,
    /// Pack index database  
    packs_db: Database,

    /// Current active pack writer
    active_pack: Arc<RwLock<Option<PackWriter>>>,

    /// Write concurrency control
    write_semaphore: Arc<Semaphore>,
}

struct PackWriter {
    pack_id: String,
    file: BufWriter<File>,
    index: PackIndex,
    current_offset: u64,
}

impl ContentStore {
    pub fn create(
        repo_path: &Path,
        config: StorageConfig,
        crypto: Arc<CryptoEngine>,
    ) -> Result<Self> {
        let objects_dir = repo_path.join("objects");
        std::fs::create_dir_all(&objects_dir)?;
        std::fs::create_dir_all(objects_dir.join("loose"))?;
        std::fs::create_dir_all(repo_path.join("manifests"))?;
        std::fs::create_dir_all(repo_path.join("manifests/refs"))?;

        Self::open_impl(repo_path, config, crypto)
    }

    pub fn open(
        repo_path: &Path,
        config: StorageConfig,
        crypto: Arc<CryptoEngine>,
    ) -> Result<Self> {
        if !repo_path.join("objects").exists() {
            return Err(CheckpointError::RepoNotFound {
                path: repo_path.to_string_lossy().to_string(),
            });
        }

        Self::open_impl(repo_path, config, crypto)
    }

    fn open_impl(
        repo_path: &Path,
        config: StorageConfig,
        crypto: Arc<CryptoEngine>,
    ) -> Result<Self> {
        // Create index.db directory if needed
        let index_path = repo_path.join("index.db");
        std::fs::create_dir_all(&index_path)?;

        // Open LMDB environment
        let lmdb_env = Environment::new()
            .set_max_dbs(10)
            .set_map_size(1024 * 1024 * 1024) // 1GB
            .open(&index_path)?;

        let chunks_db = lmdb_env.create_db(Some("chunks"), lmdb::DatabaseFlags::empty())?;
        let packs_db = lmdb_env.create_db(Some("packs"), lmdb::DatabaseFlags::empty())?;

        Ok(ContentStore {
            repo_path: repo_path.to_path_buf(),
            config,
            crypto,
            lmdb_env,
            chunks_db,
            packs_db,
            active_pack: Arc::new(RwLock::new(None)),
            write_semaphore: Arc::new(Semaphore::new(1)), // Serialize pack writes
        })
    }

    /// Store a chunk and return its location
    pub async fn store_chunk(&self, chunk: &Chunk) -> Result<([u8; 32], ChunkLocation, bool)> {
        if self.crypto.is_space_efficient() {
            if let Some(location) = self.get_chunk_location(&chunk.id)? {
                self.increment_ref_count(&chunk.id)?;
                return Ok((chunk.id, location, true));
            }
        }

        let (storage_id, encrypted) = self.crypto.encrypt_chunk(&chunk.id, &chunk.data)?;

        if let Some(location) = self.get_chunk_location(&storage_id)? {
            self.increment_ref_count(&storage_id)?;
            return Ok((storage_id, location, true));
        }

        if storage_id != chunk.id {
            if let Some(location) = self.get_chunk_location(&chunk.id)? {
                self.increment_ref_count(&chunk.id)?;
                return Ok((chunk.id, location, true));
            }
        }

        let compressed = self.compress_chunk(&encrypted)?;

        let permit =
            self.write_semaphore
                .acquire()
                .await
                .map_err(|_| CheckpointError::Corruption {
                    message: "Content store closed while acquiring write lock".to_string(),
                })?;

        let location = self.add_to_pack(&storage_id, &compressed).await?;
        self.update_chunk_index(&storage_id, &location)?;

        drop(permit);

        Ok((storage_id, location, false))
    }

    /// Retrieve a chunk by ID
    /// Get multiple chunks in one call
    pub fn get_chunks(&self, chunk_ids: &[[u8; 32]]) -> Result<Vec<Option<Vec<u8>>>> {
        if chunk_ids.is_empty() {
            return Ok(Vec::new());
        }

        // Group chunks by pack file for efficient I/O
        let mut pack_groups: std::collections::HashMap<
            String,
            Vec<(usize, &[u8; 32], ChunkLocation)>,
        > = std::collections::HashMap::new();
        let mut results = vec![None; chunk_ids.len()];

        // Get all chunk locations
        for (idx, chunk_id) in chunk_ids.iter().enumerate() {
            if let Some(location) = self.get_chunk_location(chunk_id)? {
                pack_groups
                    .entry(location.pack_id.clone())
                    .or_insert_with(Vec::new)
                    .push((idx, chunk_id, location));
            }
        }

        // Read chunks from each pack file in one go
        for (pack_id, chunks_in_pack) in pack_groups {
            self.flush_active_pack_if_needed(&pack_id)?;
            let pack_path = self
                .repo_path
                .join("objects")
                .join(format!("pack-{}.pack", pack_id));
            let mut file = File::open(&pack_path)?;

            // Sort by offset for sequential reads
            let mut chunks_sorted = chunks_in_pack;
            chunks_sorted.sort_by_key(|(_, _, loc)| loc.offset);

            for (idx, chunk_id, location) in chunks_sorted {
                file.seek(SeekFrom::Start(location.offset))?;

                let mut compressed = vec![0u8; location.size as usize];
                file.read_exact(&mut compressed)?;

                // Decompress and decrypt
                let encrypted = self.decompress_chunk(&compressed)?;
                let plaintext = self.crypto.decrypt_chunk(chunk_id, &encrypted)?;

                results[idx] = Some(plaintext);
            }
        }

        Ok(results)
    }

    pub fn get_chunk(&self, chunk_id: &[u8; 32]) -> Result<Option<Vec<u8>>> {
        let location = match self.get_chunk_location(chunk_id)? {
            Some(loc) => loc,
            None => return Ok(None),
        };

        self.flush_active_pack_if_needed(&location.pack_id)?;
        // Read from pack file
        let pack_path = self
            .repo_path
            .join("objects")
            .join(format!("pack-{}.pack", location.pack_id));
        let mut file = File::open(&pack_path)?;
        file.seek(SeekFrom::Start(location.offset))?;

        let mut compressed = vec![0u8; location.size as usize];
        file.read_exact(&mut compressed)?;

        // Decompress
        let encrypted = self.decompress_chunk(&compressed)?;

        // Decrypt
        let plaintext = self.crypto.decrypt_chunk(chunk_id, &encrypted)?;

        Ok(Some(plaintext))
    }

    fn flush_active_pack_if_needed(&self, pack_id: &str) -> Result<()> {
        if let Ok(mut guard) = self.active_pack.write() {
            if let Some(writer) = guard.as_mut() {
                if writer.pack_id == pack_id {
                    writer.file.flush()?;
                }
            }
        }
        Ok(())
    }

    /// Store a complete checkpoint manifest
    pub fn store_manifest(&self, manifest: &CheckpointManifest) -> Result<()> {
        let manifest_path = self
            .repo_path
            .join("manifests")
            .join(format!("{}.json", manifest.name));

        // Serialize and sign manifest
        let manifest_data = serde_json::to_vec_pretty(manifest)?;

        // Write atomically
        let temp_path = manifest_path.with_extension("tmp");
        std::fs::write(&temp_path, &manifest_data)?;
        std::fs::rename(&temp_path, &manifest_path)?;

        Ok(())
    }

    /// Load a checkpoint manifest
    pub fn load_manifest(&self, name: &str) -> Result<CheckpointManifest> {
        let manifest_path = self
            .repo_path
            .join("manifests")
            .join(format!("{}.json", name));

        if !manifest_path.exists() {
            return Err(CheckpointError::CheckpointNotFound {
                name: name.to_string(),
            });
        }

        let manifest_data = std::fs::read(&manifest_path)?;
        let manifest: CheckpointManifest = serde_json::from_slice(&manifest_data)?;

        // Verify signature
        let unsigned_manifest = CheckpointManifest {
            signature: [0; 64],
            ..manifest.clone()
        };
        let unsigned_data = serde_json::to_vec(&unsigned_manifest)?;
        let signature =
            ed25519_dalek::Signature::try_from(&manifest.signature[..]).map_err(|e| {
                CheckpointError::Crypto {
                    message: format!("Invalid signature: {}", e),
                }
            })?;
        self.crypto.verify(&unsigned_data, &signature)?;

        Ok(manifest)
    }

    /// List all available checkpoints
    pub fn list_checkpoints(&self) -> Result<Vec<String>> {
        let manifests_dir = self.repo_path.join("manifests");
        let mut checkpoints = Vec::new();

        for entry in std::fs::read_dir(&manifests_dir)? {
            let entry = entry?;
            let path = entry.path();

            if path.is_file() && path.extension().map_or(false, |ext| ext == "json") {
                if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                    checkpoints.push(name.to_string());
                }
            }
        }

        checkpoints.sort();
        Ok(checkpoints)
    }

    /// Get current checkpoint reference
    pub fn get_current_checkpoint(&self) -> Result<Option<String>> {
        let current_ref = self.repo_path.join("manifests/refs/current");

        if current_ref.exists() {
            let content = std::fs::read_to_string(&current_ref)?;
            Ok(Some(content.trim().to_string()))
        } else {
            Ok(None)
        }
    }

    /// Set current checkpoint reference
    pub fn set_current_checkpoint(&self, name: &str) -> Result<()> {
        let current_ref = self.repo_path.join("manifests/refs/current");
        let temp_ref = current_ref.with_extension("tmp");

        std::fs::write(&temp_ref, name)?;
        std::fs::rename(&temp_ref, &current_ref)?;

        Ok(())
    }

    /// Garbage collection - remove unreferenced chunks
    pub fn gc(&self) -> Result<GCStats> {
        let mut stats = GCStats::default();

        // Mark phase: find all referenced chunks
        let mut referenced_chunks = HashSet::new();

        for checkpoint_name in self.list_checkpoints()? {
            let manifest = self.load_manifest(&checkpoint_name)?;
            stats.manifests_processed += 1;

            for file in &manifest.files {
                for &chunk_id in &file.chunks {
                    referenced_chunks.insert(chunk_id);
                }
            }
        }

        stats.chunks_referenced = referenced_chunks.len();

        // Sweep phase: remove unreferenced chunks
        let txn = self.lmdb_env.begin_ro_txn()?;
        let mut cursor = txn.open_ro_cursor(self.chunks_db)?;

        let mut chunks_to_remove = Vec::new();

        use lmdb::Cursor;
        for (key, _value) in cursor.iter() {
            let mut chunk_id = [0u8; 32];
            if key.len() == 32 {
                chunk_id.copy_from_slice(key);
                if !referenced_chunks.contains(&chunk_id) {
                    chunks_to_remove.push(chunk_id);
                }
            }
        }

        drop(cursor);
        drop(txn);

        // Remove unreferenced chunks
        let mut write_txn = self.lmdb_env.begin_rw_txn()?;
        for chunk_id in &chunks_to_remove {
            write_txn.del(self.chunks_db, &chunk_id, None)?;
            stats.chunks_removed += 1;
        }
        write_txn.commit()?;

        // TODO: Repack fragmented pack files

        Ok(stats)
    }

    /// Compress encrypted chunk data if beneficial
    fn compress_chunk(&self, encrypted: &EncryptedChunk) -> Result<Vec<u8>> {
        const COMPRESSED_FLAG: u8 = 1;
        const UNCOMPRESSED_FLAG: u8 = 0;

        let serialized = rmp_serde::to_vec(encrypted)?;
        let compressed = zstd::stream::encode_all(Cursor::new(&serialized), 3).map_err(|e| {
            CheckpointError::Compression {
                message: format!("zstd encode failed: {}", e),
            }
        })?;

        if compressed.len() + 5 < serialized.len() * 9 / 10 {
            let mut out = Vec::with_capacity(1 + 4 + compressed.len());
            out.push(COMPRESSED_FLAG);
            out.extend_from_slice(&(serialized.len() as u32).to_be_bytes());
            out.extend_from_slice(&compressed);
            Ok(out)
        } else {
            let mut out = Vec::with_capacity(1 + serialized.len());
            out.push(UNCOMPRESSED_FLAG);
            out.extend_from_slice(&serialized);
            Ok(out)
        }
    }

    /// Decompress chunk data
    fn decompress_chunk(&self, data: &[u8]) -> Result<EncryptedChunk> {
        if data.is_empty() {
            return Err(CheckpointError::Corruption {
                message: "Empty chunk payload".to_string(),
            });
        }

        match data[0] {
            0 => rmp_serde::from_slice(&data[1..]).map_err(CheckpointError::from),
            1 => {
                if data.len() < 5 {
                    return Err(CheckpointError::Corruption {
                        message: "Corrupt chunk header".to_string(),
                    });
                }

                let mut len_bytes = [0u8; 4];
                len_bytes.copy_from_slice(&data[1..5]);
                let original_len = u32::from_be_bytes(len_bytes);
                let decompressed =
                    zstd::stream::decode_all(Cursor::new(&data[5..])).map_err(|e| {
                        CheckpointError::Compression {
                            message: format!("zstd decode failed: {}", e),
                        }
                    })?;

                if decompressed.len() != original_len as usize {
                    return Err(CheckpointError::Corruption {
                        message: "Decompressed chunk length mismatch".to_string(),
                    });
                }

                rmp_serde::from_slice(&decompressed).map_err(CheckpointError::from)
            }
            _ => {
                // Backwards compatibility with older payloads
                match zstd::stream::decode_all(Cursor::new(data)) {
                    Ok(decompressed) => rmp_serde::from_slice(&decompressed)
                        .map_err(CheckpointError::from)
                        .or_else(|_| rmp_serde::from_slice(data).map_err(CheckpointError::from)),
                    Err(_) => rmp_serde::from_slice(data).map_err(CheckpointError::from),
                }
            }
        }
    }

    /// Add chunk to current pack file
    async fn add_to_pack(&self, chunk_id: &[u8; 32], data: &[u8]) -> Result<ChunkLocation> {
        let mut active_pack = self.active_pack.write().unwrap();

        // Create new pack if needed
        if active_pack.is_none()
            || active_pack.as_ref().unwrap().current_offset + data.len() as u64
                > self.config.packfile_size
        {
            if let Some(old_pack) = active_pack.take() {
                self.finalize_pack(old_pack)?;
            }
            *active_pack = Some(self.create_new_pack()?);
        }

        let pack_writer = active_pack.as_mut().unwrap();
        let offset = pack_writer.current_offset;

        // Write chunk data
        pack_writer.file.write_all(data)?;
        pack_writer.current_offset += data.len() as u64;

        // Update pack index
        pack_writer
            .index
            .chunks
            .insert(*chunk_id, (offset, data.len() as u32));

        Ok(ChunkLocation {
            pack_id: pack_writer.pack_id.clone(),
            offset,
            size: data.len() as u32,
            ref_count: 1,
        })
    }

    /// Create a new pack file
    fn create_new_pack(&self) -> Result<PackWriter> {
        let pack_id = format!("{:016x}", rand::random::<u64>());
        let pack_path = self
            .repo_path
            .join("objects")
            .join(format!("pack-{}.pack", pack_id));

        let file = BufWriter::new(
            OpenOptions::new()
                .create(true)
                .write(true)
                .open(&pack_path)?,
        );

        let index = PackIndex {
            pack_id: pack_id.clone(),
            chunks: HashMap::new(),
            pack_size: 0,
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        };

        Ok(PackWriter {
            pack_id,
            file,
            index,
            current_offset: 0,
        })
    }

    /// Finalize and flush a pack file
    fn finalize_pack(&self, mut pack: PackWriter) -> Result<()> {
        // Flush and sync pack file
        pack.file.flush()?;
        let file = pack
            .file
            .into_inner()
            .map_err(|e| CheckpointError::Io(e.into_error()))?;
        file.sync_all()?;

        // Update pack size
        pack.index.pack_size = pack.current_offset;

        // Write pack index
        let index_path = self
            .repo_path
            .join("objects")
            .join(format!("pack-{}.idx", pack.pack_id));
        let index_data = rmp_serde::to_vec(&pack.index)?;
        std::fs::write(&index_path, &index_data)?;

        // Update pack database
        let mut txn = self.lmdb_env.begin_rw_txn()?;
        let pack_data = rmp_serde::to_vec(&pack.index)?;
        txn.put(
            self.packs_db,
            &pack.pack_id,
            &pack_data,
            WriteFlags::empty(),
        )?;
        txn.commit()?;

        Ok(())
    }

    /// Get chunk location from index
    fn get_chunk_location(&self, chunk_id: &[u8; 32]) -> Result<Option<ChunkLocation>> {
        let txn = self.lmdb_env.begin_ro_txn()?;

        match txn.get(self.chunks_db, &chunk_id) {
            Ok(data) => {
                let location: ChunkLocation = rmp_serde::from_slice(data)?;
                Ok(Some(location))
            }
            Err(lmdb::Error::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Update chunk index
    fn update_chunk_index(&self, chunk_id: &[u8; 32], location: &ChunkLocation) -> Result<()> {
        let mut txn = self.lmdb_env.begin_rw_txn()?;
        let location_data = rmp_serde::to_vec(location)?;
        txn.put(
            self.chunks_db,
            &chunk_id,
            &location_data,
            WriteFlags::empty(),
        )?;
        txn.commit()?;
        Ok(())
    }

    /// Increment reference count for a chunk
    fn increment_ref_count(&self, chunk_id: &[u8; 32]) -> Result<()> {
        let mut txn = self.lmdb_env.begin_rw_txn()?;

        if let Ok(data) = txn.get(self.chunks_db, &chunk_id) {
            let mut location: ChunkLocation = rmp_serde::from_slice(data)?;
            location.ref_count += 1;
            let updated_data = rmp_serde::to_vec(&location)?;
            txn.put(
                self.chunks_db,
                &chunk_id,
                &updated_data,
                WriteFlags::empty(),
            )?;
        }

        txn.commit()?;
        Ok(())
    }
}

impl Drop for ContentStore {
    fn drop(&mut self) {
        // Finalize any active pack
        if let Ok(mut active_pack) = self.active_pack.write() {
            if let Some(pack) = active_pack.take() {
                let _ = self.finalize_pack(pack);
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct GCStats {
    pub manifests_processed: usize,
    pub chunks_referenced: usize,
    pub chunks_removed: usize,
    #[allow(dead_code)]
    pub bytes_reclaimed: u64,
}

/// Repository lock management
pub struct RepoLock {
    lock_path: PathBuf,
}

impl RepoLock {
    pub fn acquire(repo_path: &Path) -> Result<Self> {
        let lock_path = repo_path.join("lock");

        // Check for existing lock
        if lock_path.exists() {
            let content = std::fs::read_to_string(&lock_path)?;
            let parts: Vec<&str> = content.trim().split(':').collect();

            if parts.len() == 2 {
                let pid: u32 = parts[0].parse().unwrap_or(0);
                let hostname = parts[1];

                // Check if process is still running (platform-specific)
                #[cfg(unix)]
                {
                    use std::process::Command;
                    let output = Command::new("ps").arg("-p").arg(pid.to_string()).output();
                    if let Ok(output) = output {
                        if output.status.success() && !output.stdout.is_empty() {
                            return Err(CheckpointError::RepoLocked {
                                pid,
                                hostname: hostname.to_string(),
                            });
                        }
                    }
                }
            }

            // Remove stale lock
            let _ = std::fs::remove_file(&lock_path);
        }

        // Create new lock
        let pid = std::process::id();
        let hostname = hostname::get()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        let lock_content = format!("{}:{}", pid, hostname);
        std::fs::write(&lock_path, &lock_content)?;

        Ok(RepoLock { lock_path })
    }
}

impl Drop for RepoLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_content_store_private_mode_dedup_is_blinded() {
        let temp_dir = TempDir::new().unwrap();
        let repo_path = temp_dir.path().join("test-repo");
        std::fs::create_dir_all(&repo_path).unwrap();

        let passphrase = "test-passphrase";
        let (crypto, _) =
            CryptoEngine::create_repo(passphrase, crate::config::EncryptionMode::Private).unwrap();
        let crypto = Arc::new(crypto);

        let config = StorageConfig::default();
        let store = ContentStore::create(&repo_path, config, crypto).unwrap();

        let chunk_data = b"Hello, world!";
        let chunk = Chunk {
            id: *blake3::hash(chunk_data).as_bytes(),
            data: chunk_data.to_vec(),
            offset: 0,
        };

        let (first_id, location, was_duplicate) = store.store_chunk(&chunk).await.unwrap();
        assert_eq!(location.pack_id.len(), 16); // hex string
        assert!(!was_duplicate);

        let retrieved = store
            .get_chunk(&first_id)
            .unwrap_or_else(|e| panic!("Failed to get chunk: {:?}", e))
            .unwrap_or_else(|| panic!("Chunk not found"));
        assert_eq!(retrieved, chunk.data);

        let (second_id, _location2, was_duplicate2) = store.store_chunk(&chunk).await.unwrap();
        assert!(was_duplicate2);
        assert_eq!(first_id, second_id);
    }

    #[tokio::test]
    async fn test_content_store_space_efficient_dedup() {
        let temp_dir = TempDir::new().unwrap();
        let repo_path = temp_dir.path().join("test-repo-dedup");
        std::fs::create_dir_all(&repo_path).unwrap();

        let passphrase = "test-passphrase";
        let (crypto, _) =
            CryptoEngine::create_repo(passphrase, crate::config::EncryptionMode::SpaceEfficient)
                .unwrap();
        let crypto = Arc::new(crypto);

        let config = StorageConfig::default();
        let store = ContentStore::create(&repo_path, config, crypto).unwrap();

        let chunk_data = b"Hello, world!";
        let chunk = Chunk {
            id: *blake3::hash(chunk_data).as_bytes(),
            data: chunk_data.to_vec(),
            offset: 0,
        };

        let (first_id, _location, was_duplicate) = store.store_chunk(&chunk).await.unwrap();
        assert!(!was_duplicate);

        let (second_id, _location2, was_duplicate2) = store.store_chunk(&chunk).await.unwrap();
        assert!(was_duplicate2);
        assert_eq!(first_id, second_id);
    }
}
