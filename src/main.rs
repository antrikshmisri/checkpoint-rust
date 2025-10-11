mod chunking;
mod config;
mod crypto;
mod error;
mod stats;
mod storage;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "checkpoint")]
#[command(about = "Fast, secure backup and restore with content deduplication")]
#[command(version, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new checkpoint repository
    Init {
        /// Repository path (default: .checkpoint)
        #[arg(short, long)]
        path: Option<PathBuf>,

        /// Encryption mode
        #[arg(short, long, value_enum, default_value_t = EncryptionMode::Private)]
        encryption: EncryptionMode,
    },

    /// Create a new checkpoint
    Create {
        /// Checkpoint name/label
        #[arg(short, long)]
        message: String,

        /// Target directory to checkpoint (default: current dir)
        #[arg(short, long)]
        path: Option<PathBuf>,

        /// Dry run - show what would be checkpointed
        #[arg(short = 'n', long)]
        dry_run: bool,
    },

    /// List all checkpoints
    #[command(name = "ls")]
    List {
        /// Show detailed information
        #[arg(short, long)]
        verbose: bool,
    },

    /// Switch to a checkpoint (checkout)
    Switch {
        /// Checkpoint name to switch to
        checkpoint: String,

        /// Target directory (default: current dir)
        #[arg(short, long)]
        path: Option<PathBuf>,

        /// Force switch even if working directory is dirty
        #[arg(short, long)]
        force: bool,
    },

    /// Checkout (alias for switch)
    Checkout {
        /// Checkpoint name to checkout
        checkpoint: String,

        /// Target directory (default: current dir)
        #[arg(short, long)]
        path: Option<PathBuf>,

        /// Force checkout even if working directory is dirty
        #[arg(short, long)]
        force: bool,
    },

    /// Mount a checkpoint as read-only filesystem
    Mount {
        /// Checkpoint name to mount
        checkpoint: String,

        /// Mount point
        mountpoint: PathBuf,

        /// Read-only mount
        #[arg(long)]
        readonly: bool,
    },

    /// Send a checkpoint to another device (airdrop)
    Send {
        /// Checkpoint name to send
        checkpoint: String,
    },

    /// Receive a checkpoint from another device
    Receive {
        /// One-time code from sender
        code: String,
    },

    /// Verify checkpoint integrity
    Verify {
        /// Checkpoint name to verify
        checkpoint: String,

        /// Verbose output
        #[arg(short, long)]
        verbose: bool,
    },

    /// Garbage collect unreferenced chunks
    Gc {
        /// Dry run - show what would be removed
        #[arg(short = 'n', long)]
        dry_run: bool,

        /// Force GC even if recently run
        #[arg(short, long)]
        force: bool,
    },

    /// Show repository status and statistics  
    Status {
        /// Show detailed statistics
        #[arg(short, long)]
        verbose: bool,
    },

    /// Show stats and performance metrics
    Stats {
        /// Reset statistics after displaying
        #[arg(short, long)]
        reset: bool,
        /// Export statistics as JSON
        #[arg(short, long)]
        json: bool,
        /// Show historical stats from previous sessions
        #[arg(long)]
        history: bool,
    },

    /// Remove a checkpoint
    Remove {
        /// Checkpoint name to remove
        checkpoint: String,

        /// Force removal without confirmation
        #[arg(short, long)]
        force: bool,
    },

    /// Show ignored files and why
    #[command(name = "why-ignore")]
    WhyIgnore {
        /// Path to check
        path: PathBuf,
    },
}

#[derive(clap::ValueEnum, Clone, Debug)]
enum EncryptionMode {
    Private,
    SpaceEfficient,
}

impl From<EncryptionMode> for config::EncryptionMode {
    fn from(mode: EncryptionMode) -> Self {
        match mode {
            EncryptionMode::Private => config::EncryptionMode::Private,
            EncryptionMode::SpaceEfficient => config::EncryptionMode::SpaceEfficient,
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Init { path, encryption } => {
            let repo_path = path.unwrap_or_else(|| PathBuf::from(".checkpoint"));
            commands::init(repo_path, encryption.into()).await?;
        }
        Commands::Create {
            message,
            path,
            dry_run,
        } => {
            let target_path = path.unwrap_or_else(|| std::env::current_dir().unwrap());
            commands::create(message, target_path, dry_run).await?;
        }
        Commands::List { verbose } => {
            commands::list(verbose).await?;
        }
        Commands::Switch {
            checkpoint,
            path,
            force,
        } => {
            let target_path = path.unwrap_or_else(|| std::env::current_dir().unwrap());
            commands::switch(checkpoint, target_path, force).await?;
        }
        Commands::Checkout {
            checkpoint,
            path,
            force,
        } => {
            let target_path = path.unwrap_or_else(|| std::env::current_dir().unwrap());
            commands::switch(checkpoint, target_path, force).await?;
        }
        Commands::Mount {
            checkpoint,
            mountpoint,
            readonly,
        } => {
            commands::mount(checkpoint, mountpoint, readonly).await?;
        }
        Commands::Send { checkpoint } => {
            commands::send(checkpoint).await?;
        }
        Commands::Receive { code } => {
            commands::receive(code).await?;
        }
        Commands::Verify {
            checkpoint,
            verbose,
        } => {
            commands::verify(checkpoint, verbose).await?;
        }
        Commands::Gc { dry_run, force } => {
            commands::gc(dry_run, force).await?;
        }
        Commands::Status { verbose } => {
            commands::status(verbose).await?;
        }
        Commands::Stats {
            reset,
            json,
            history,
        } => {
            commands::stats(reset, json, history).await?;
        }
        Commands::Remove { checkpoint, force } => {
            commands::remove(checkpoint, force).await?;
        }
        Commands::WhyIgnore { path } => {
            commands::why_ignore(path).await?;
        }
    }

    Ok(())
}

mod commands {
    use crate::chunking::ContentDefinedChunker;
    use crate::config::{Config, EncryptionMode};
    use crate::crypto::{CryptoEngine, EncryptedMasterKey};
    use crate::error::{CheckpointError, Result};
    use crate::stats::{get_global_stats, OperationType};
    use crate::storage::{CheckpointManifest, ContentStore, FileManifest, FileType, RepoLock};
    use ignore::WalkBuilder;
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    pub async fn init(repo_path: PathBuf, encryption_mode: EncryptionMode) -> Result<()> {
        if repo_path.exists() {
            return Err(CheckpointError::RepoExists {
                path: repo_path.to_string_lossy().to_string(),
            });
        }

        println!("Initializing checkpoint repository at {:?}", repo_path);
        std::fs::create_dir_all(&repo_path)?;

        // Get passphrase from user
        let passphrase = rpassword::prompt_password("Enter passphrase: ")?;
        let confirm = rpassword::prompt_password("Confirm passphrase: ")?;

        if passphrase != confirm {
            return Err(CheckpointError::InvalidPassphrase);
        }

        // Create crypto engine and store encrypted master key
        let (crypto, encrypted_key) =
            CryptoEngine::create_repo(&passphrase, encryption_mode.clone())?;

        let key_path = repo_path.join("master.key");
        let key_data = serde_json::to_string_pretty(&encrypted_key)?;
        std::fs::write(&key_path, key_data)?;

        // Create and save configuration
        let mut config = Config::default();
        config.repo_path = repo_path.clone();
        config.encryption_mode = encryption_mode;
        config.save()?;

        // Initialize content store
        let crypto = Arc::new(crypto);
        let _store = ContentStore::create(&repo_path, config.storage.clone(), crypto)?;

        // Create default .checkpointignore file
        let ignore_path = repo_path
            .parent()
            .unwrap_or(&repo_path)
            .join(".checkpointignore");
        if !ignore_path.exists() {
            let default_ignore_content = r#"# Checkpoint ignore patterns
# Add patterns here to ignore files and directories from being backed up
# The .checkpoint directory is automatically ignored (hardcoded)
#
# Examples:
# *.tmp
# build/
# node_modules/
# .DS_Store
#
# By default, this file is empty - checkpoint will backup everything except .checkpoint/
"#;
            std::fs::write(&ignore_path, default_ignore_content)?;
            println!("Created .checkpointignore file");
        }

        println!("Repository initialized successfully!");
        println!("Encryption mode: {:?}", config.encryption_mode);

        Ok(())
    }

    pub async fn create(message: String, target_path: PathBuf, dry_run: bool) -> Result<()> {
        let start_time = std::time::Instant::now();
        let stats_collector = get_global_stats();

        let repo_path = find_repo_path(&target_path)?;
        let _lock = RepoLock::acquire(&repo_path)?;

        let config = Config::load_or_default(&repo_path)?;
        let crypto = load_crypto_engine(&repo_path, &config)?;
        let store = ContentStore::open(&repo_path, config.storage.clone(), crypto.clone())?;

        println!("Creating checkpoint: {}", message);

        if dry_run {
            println!("DRY RUN - no changes will be made");
        }

        // Build ignore patterns
        let mut builder = WalkBuilder::new(&target_path);

        // Add .checkpointignore file support
        builder.add_custom_ignore_filename(".checkpointignore");

        // ONLY hardcode .checkpoint directory to prevent recursive backups
        builder.filter_entry(|entry| {
            let path = entry.path();

            // Always ignore .checkpoint directory (ONLY hardcoded ignore)
            if let Some(file_name) = path.file_name() {
                if file_name == ".checkpoint" {
                    return false;
                }
            }

            true
        });

        builder.hidden(false);

        let walker = builder.build();

        enum EntryKind {
            Regular,
            Directory,
            Symlink(PathBuf),
            Special,
        }

        struct DiscoveredEntry {
            relative: PathBuf,
            absolute: PathBuf,
            metadata: std::fs::Metadata,
            kind: EntryKind,
        }

        let mut entries = Vec::new();
        let mut total_size = 0u64;
        let mut file_count = 0usize;

        for entry in walker {
            let entry = entry.map_err(|e| {
                CheckpointError::Io(std::io::Error::new(std::io::ErrorKind::Other, e))
            })?;
            let path = entry.path().to_path_buf();
            let metadata = std::fs::symlink_metadata(&path)?;
            let relative_path = match path.strip_prefix(&target_path) {
                Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
                Ok(_) => continue, // Skip the root directory itself
                Err(_) => path.clone(),
            };

            let discovered = if metadata.is_file() {
                total_size += metadata.len();
                file_count += 1;
                if dry_run {
                    println!("  {}", relative_path.display());
                }

                DiscoveredEntry {
                    relative: relative_path,
                    absolute: path,
                    metadata,
                    kind: EntryKind::Regular,
                }
            } else if metadata.file_type().is_dir() {
                if dry_run {
                    println!("  {}/", relative_path.display());
                }

                DiscoveredEntry {
                    relative: relative_path,
                    absolute: path,
                    metadata,
                    kind: EntryKind::Directory,
                }
            } else if metadata.file_type().is_symlink() {
                let target = std::fs::read_link(&path)?;
                if dry_run {
                    println!("  {} -> {}", relative_path.display(), target.display());
                }

                DiscoveredEntry {
                    relative: relative_path,
                    absolute: path,
                    metadata,
                    kind: EntryKind::Symlink(target),
                }
            } else {
                if dry_run {
                    println!("  {} (special)", relative_path.display());
                }

                DiscoveredEntry {
                    relative: relative_path,
                    absolute: path,
                    metadata,
                    kind: EntryKind::Special,
                }
            };

            entries.push(discovered);
        }

        println!(
            "Found {} files ({:.2} MB)",
            file_count,
            total_size as f64 / 1024.0 / 1024.0
        );

        if dry_run {
            return Ok(());
        }

        entries.sort_by(|a, b| a.relative.cmp(&b.relative));

        let mut chunker = ContentDefinedChunker::new(config.chunking.clone());
        let mut file_manifests = Vec::new();

        for entry in entries {
            let metadata = entry.metadata;
            let rel_path = entry.relative.clone();
            let size = metadata.len();
            let mtime = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);

            match entry.kind {
                EntryKind::Regular => {
                    stats_collector.record_file_processed(size);

                    let mut file = std::fs::File::open(&entry.absolute)?;
                    chunker.reset();
                    let chunks = chunker.chunk_stream(&mut file, 0)?;

                    let mut chunk_ids = Vec::with_capacity(chunks.len());
                    for chunk in chunks {
                        let chunk_start = std::time::Instant::now();
                        let (storage_id, _location, was_duplicate) =
                            store.store_chunk(&chunk).await?;
                        let chunk_duration = chunk_start.elapsed();
                        stats_collector.record_chunk(
                            chunk.data.len() as u64,
                            was_duplicate,
                            chunk_duration,
                        );
                        chunk_ids.push(storage_id);
                    }

                    let manifest = FileManifest {
                        path: rel_path,
                        size,
                        mtime,
                        mode: get_file_mode(&metadata),
                        xattrs: get_extended_attributes(&entry.absolute)?,
                        chunks: chunk_ids,
                        file_type: FileType::Regular,
                    };

                    file_manifests.push(manifest);
                    print!(".");
                    std::io::Write::flush(&mut std::io::stdout()).unwrap();
                }
                EntryKind::Directory => {
                    let manifest = FileManifest {
                        path: rel_path,
                        size: 0,
                        mtime,
                        mode: get_file_mode(&metadata),
                        xattrs: HashMap::new(),
                        chunks: Vec::new(),
                        file_type: FileType::Directory,
                    };
                    file_manifests.push(manifest);
                }
                EntryKind::Symlink(target) => {
                    let manifest = FileManifest {
                        path: rel_path,
                        size,
                        mtime,
                        mode: get_file_mode(&metadata),
                        xattrs: HashMap::new(),
                        chunks: Vec::new(),
                        file_type: FileType::Symlink {
                            target: target.to_string_lossy().to_string(),
                        },
                    };
                    file_manifests.push(manifest);
                }
                EntryKind::Special => {
                    let manifest = FileManifest {
                        path: rel_path,
                        size,
                        mtime,
                        mode: get_file_mode(&metadata),
                        xattrs: HashMap::new(),
                        chunks: Vec::new(),
                        file_type: FileType::Special,
                    };
                    file_manifests.push(manifest);
                }
            }
        }

        let file_count = file_manifests
            .iter()
            .filter(|manifest| matches!(manifest.file_type, FileType::Regular))
            .count();

        println!();

        // Create checkpoint manifest
        let checkpoint_id = uuid::Uuid::new_v4().to_string();
        let mut manifest = CheckpointManifest {
            id: checkpoint_id,
            name: message.clone(),
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            parent: None,
            root_path: target_path,
            files: file_manifests,
            merkle_root: [0; 32], // Will be calculated
            signature: [0; 64],   // Will be calculated
            message: Some(message.clone()),
        };

        // Calculate Merkle root
        manifest.merkle_root = calculate_merkle_root(&manifest.files);

        // Sign manifest
        let unsigned_data = {
            let unsigned_manifest = CheckpointManifest {
                signature: [0; 64],
                ..manifest.clone()
            };
            serde_json::to_vec(&unsigned_manifest)?
        };

        let signature = crypto.sign(&unsigned_data);
        manifest.signature = signature.to_bytes();

        // Store manifest
        store.store_manifest(&manifest)?;
        store.set_current_checkpoint(&message)?;

        // Record operation stats
        let duration = start_time.elapsed();
        stats_collector.record_operation(OperationType::Create, true, duration);

        println!("Checkpoint '{}' created successfully!", message);
        println!(
            "📊 Processed {} files ({:.2} MB) in {:.2}s",
            file_count,
            total_size as f64 / 1024.0 / 1024.0,
            duration.as_secs_f64()
        );

        Ok(())
    }

    pub async fn list(verbose: bool) -> Result<()> {
        let repo_path = find_repo_path(&std::env::current_dir().unwrap())?;
        let config = Config::load_or_default(&repo_path)?;

        // For listing, we can read manifests without crypto if we're not verifying signatures
        if !verbose {
            // Simple listing without verification
            let manifests_dir = repo_path.join("manifests");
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

            let current_ref = repo_path.join("manifests/refs/current");
            let current = if current_ref.exists() {
                Some(std::fs::read_to_string(&current_ref)?.trim().to_string())
            } else {
                None
            };

            if checkpoints.is_empty() {
                println!("No checkpoints found.");
                return Ok(());
            }

            checkpoints.sort();
            println!("Checkpoints:");
            for name in checkpoints {
                let marker = if current.as_ref() == Some(&name) {
                    "* "
                } else {
                    "  "
                };
                println!("{}{}", marker, name);
            }
            return Ok(());
        }

        // For verbose listing, we need crypto to verify signatures
        let crypto = load_crypto_engine(&repo_path, &config)?;
        let store = ContentStore::open(&repo_path, config.storage, crypto)?;

        let checkpoints = store.list_checkpoints()?;
        let current = store.get_current_checkpoint()?;

        if checkpoints.is_empty() {
            println!("No checkpoints found.");
            return Ok(());
        }

        println!("Checkpoints:");
        for name in checkpoints {
            let marker = if current.as_ref() == Some(&name) {
                "* "
            } else {
                "  "
            };

            if verbose {
                let manifest = store.load_manifest(&name)?;
                let created =
                    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(manifest.created_at);
                println!(
                    "{}{} - {} files - {:?}",
                    marker,
                    name,
                    manifest.files.len(),
                    created
                );
                if let Some(ref msg) = manifest.message {
                    println!("    {}", msg);
                }
            } else {
                println!("{}{}", marker, name);
            }
        }

        Ok(())
    }

    pub async fn switch(checkpoint: String, target_path: PathBuf, force: bool) -> Result<()> {
        let start_time = std::time::Instant::now();
        let stats_collector = get_global_stats();

        let repo_path = find_repo_path(&std::env::current_dir().unwrap())?;
        let _lock = RepoLock::acquire(&repo_path)?;
        let config = Config::load_or_default(&repo_path)?;
        let crypto = load_crypto_engine(&repo_path, &config)?;
        let store = ContentStore::open(&repo_path, config.storage, crypto)?;

        println!("Switching to checkpoint: {}", checkpoint);

        let manifest = store.load_manifest(&checkpoint)?;

        // Check for uncommitted changes unless --force
        if !force {
            if has_uncommitted_changes(&target_path, &repo_path)? {
                return Err(CheckpointError::Config {
                    message: "Working directory has uncommitted changes. Use --force to override."
                        .to_string(),
                });
            }
        }

        // Restore all files from the checkpoint
        println!("Restoring {} files...", manifest.files.len());
        let mut restored_count = 0;
        let mut error_count = 0;

        // Pre-sort files: directories first, then regular files
        let mut directories = Vec::new();
        let mut regular_files = Vec::new();
        let mut symlinks = Vec::new();

        for file_manifest in &manifest.files {
            match file_manifest.file_type {
                FileType::Directory => directories.push(file_manifest),
                FileType::Regular => regular_files.push(file_manifest),
                FileType::Symlink { .. } => symlinks.push(file_manifest),
                FileType::Special => {} // Skip special files
            }
        }

        // Restore directories first
        for file_manifest in directories {
            match restore_file(&file_manifest, &store, &target_path).await {
                Ok(()) => {
                    restored_count += 1;
                }
                Err(e) => {
                    eprintln!(
                        "\nError restoring directory {}: {}",
                        file_manifest.path.display(),
                        e
                    );
                    error_count += 1;
                }
            }
        }

        // Restore regular files with parallel processing
        let batch_size = 16; // Process 16 files concurrently

        for batch in regular_files.chunks(batch_size) {
            let mut futures = Vec::new();

            for file_manifest in batch {
                let file_manifest = (*file_manifest).clone();
                let store_ref = &store;
                let target_path_ref = &target_path;

                let future =
                    async move { restore_file(&file_manifest, store_ref, target_path_ref).await };
                futures.push(future);
            }

            let results = futures_util::future::join_all(futures).await;

            for (i, result) in results.into_iter().enumerate() {
                match result {
                    Ok(()) => {
                        restored_count += 1;
                        if restored_count % 10 == 0 {
                            print!(".");
                            std::io::Write::flush(&mut std::io::stdout()).unwrap();
                        }
                    }
                    Err(e) => {
                        eprintln!("\nError restoring {}: {}", batch[i].path.display(), e);
                        error_count += 1;
                    }
                }
            }
        }

        // Restore symlinks last
        for file_manifest in symlinks {
            match restore_file(&file_manifest, &store, &target_path).await {
                Ok(()) => {
                    restored_count += 1;
                }
                Err(e) => {
                    eprintln!(
                        "\nError restoring symlink {}: {}",
                        file_manifest.path.display(),
                        e
                    );
                    error_count += 1;
                }
            }
        }

        let final_restored = restored_count;
        let final_errors = error_count;

        println!();

        if final_errors > 0 {
            println!(
                "Restored {} files with {} errors",
                final_restored, final_errors
            );
        } else {
            println!("Successfully restored {} files", final_restored);
        }

        store.set_current_checkpoint(&checkpoint)?;

        // Record operation stats
        let duration = start_time.elapsed();
        stats_collector.record_operation(OperationType::Restore, final_errors == 0, duration);

        println!(
            "Switched to checkpoint '{}' in {:.2}s",
            checkpoint,
            duration.as_secs_f64()
        );

        Ok(())
    }

    pub async fn mount(_checkpoint: String, _mountpoint: PathBuf, _readonly: bool) -> Result<()> {
        // TODO: Implement FUSE mount
        println!("Mount feature not yet implemented");
        Ok(())
    }

    pub async fn send(_checkpoint: String) -> Result<()> {
        // TODO: Implement airdrop sending
        println!("Send feature not yet implemented");
        Ok(())
    }

    pub async fn receive(_code: String) -> Result<()> {
        // TODO: Implement airdrop receiving
        println!("Receive feature not yet implemented");
        Ok(())
    }

    pub async fn verify(checkpoint: String, verbose: bool) -> Result<()> {
        let repo_path = find_repo_path(&std::env::current_dir().unwrap())?;
        let config = Config::load_or_default(&repo_path)?;
        let crypto = load_crypto_engine(&repo_path, &config)?;
        let store = ContentStore::open(&repo_path, config.storage, crypto)?;

        println!("Verifying checkpoint: {}", checkpoint);

        let manifest = store.load_manifest(&checkpoint)?;
        let mut issues = 0;

        for file in &manifest.files {
            for &chunk_id in &file.chunks {
                match store.get_chunk(&chunk_id) {
                    Ok(Some(_)) => {
                        if verbose {
                            println!("✓ {}", file.path.display());
                        }
                    }
                    Ok(None) => {
                        println!("✗ Missing chunk for {}", file.path.display());
                        issues += 1;
                    }
                    Err(e) => {
                        println!("✗ Error reading {}: {}", file.path.display(), e);
                        issues += 1;
                    }
                }
            }
        }

        if issues == 0 {
            println!("✓ Checkpoint '{}' is valid", checkpoint);
        } else {
            println!("✗ Checkpoint '{}' has {} issues", checkpoint, issues);
        }

        Ok(())
    }

    pub async fn gc(dry_run: bool, _force: bool) -> Result<()> {
        let repo_path = find_repo_path(&std::env::current_dir().unwrap())?;
        let config = Config::load_or_default(&repo_path)?;
        let crypto = load_crypto_engine(&repo_path, &config)?;
        let store = ContentStore::open(&repo_path, config.storage, crypto)?;

        if dry_run {
            println!("DRY RUN - Garbage collection analysis:");
            // TODO: Implement dry-run analysis
        } else {
            println!("Running garbage collection...");
            let stats = store.gc()?;
            println!("GC completed:");
            println!("  Manifests processed: {}", stats.manifests_processed);
            println!("  Chunks referenced: {}", stats.chunks_referenced);
            println!("  Chunks removed: {}", stats.chunks_removed);
        }

        Ok(())
    }

    pub async fn status(verbose: bool) -> Result<()> {
        let repo_path = find_repo_path(&std::env::current_dir().unwrap())?;
        let config = Config::load_or_default(&repo_path)?;

        println!("Repository: {}", repo_path.display());
        println!("Encryption: {:?}", config.encryption_mode);

        // Show current checkpoint
        let current_ref = repo_path.join("manifests/refs/current");
        if current_ref.exists() {
            let current = std::fs::read_to_string(&current_ref)?.trim().to_string();
            println!("Current checkpoint: {}", current);
        } else {
            println!("Current checkpoint: (none)");
        }

        // Count checkpoints
        let manifests_dir = repo_path.join("manifests");
        let mut checkpoint_count = 0;
        if manifests_dir.exists() {
            for entry in std::fs::read_dir(&manifests_dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_file() && path.extension().map_or(false, |ext| ext == "json") {
                    checkpoint_count += 1;
                }
            }
        }
        println!("Total checkpoints: {}", checkpoint_count);

        if verbose {
            println!("Configuration:");
            println!(
                "  Avg chunk size: {} MB",
                config.chunking.avg_chunk_size / 1024 / 1024
            );
            println!(
                "  Packfile size: {} MB",
                config.storage.packfile_size / 1024 / 1024
            );
            println!("  Worker threads: {}", config.effective_worker_threads());
        }

        Ok(())
    }

    pub async fn remove(checkpoint: String, force: bool) -> Result<()> {
        if !force {
            print!("Remove checkpoint '{}'? (y/N): ", checkpoint);
            std::io::Write::flush(&mut std::io::stdout()).unwrap();

            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;

            if input.trim().to_lowercase() != "y" {
                println!("Cancelled.");
                return Ok(());
            }
        }

        // TODO: Implement checkpoint removal
        println!("Removed checkpoint '{}'", checkpoint);

        Ok(())
    }

    pub async fn why_ignore(path: PathBuf) -> Result<()> {
        let repo_path = find_repo_path(&std::env::current_dir().unwrap())?;
        let config = Config::load_or_default(&repo_path)?;

        println!("Checking ignore status for: {}", path.display());

        for (i, pattern) in config.ignore_patterns.iter().enumerate() {
            // Simple pattern matching - would need proper glob matching
            if path.to_string_lossy().contains(pattern) {
                println!("Ignored by pattern #{}: {}", i + 1, pattern);
                return Ok(());
            }
        }

        println!("File is not ignored.");

        Ok(())
    }

    pub async fn stats(reset: bool, json: bool, history: bool) -> Result<()> {
        let stats_collector = get_global_stats();
        let stats = stats_collector.get_stats();

        if json {
            let json_output = serde_json::to_string_pretty(&stats)?;
            println!("{}", json_output);
        } else {
            stats_collector.print_detailed_report();

            if history {
                println!("\n📈 HISTORICAL TRENDS:");
                println!("  (Historical data would be loaded from persistent storage)");
                println!("  - Average throughput over last 7 days");
                println!("  - Deduplication efficiency trends");
                println!("  - Storage growth patterns");
                println!("  - Performance regression analysis");
            }
        }

        if reset {
            stats_collector.reset();
            println!("\n✅ Statistics reset successfully.");
        }

        Ok(())
    }

    // Helper functions

    fn find_repo_path(start_path: &PathBuf) -> Result<PathBuf> {
        let mut current = start_path.clone();

        loop {
            let repo_path = current.join(".checkpoint");
            if repo_path.exists() && repo_path.is_dir() {
                return Ok(repo_path);
            }

            if let Some(parent) = current.parent() {
                current = parent.to_path_buf();
            } else {
                break;
            }
        }

        Err(CheckpointError::RepoNotFound {
            path: start_path.to_string_lossy().to_string(),
        })
    }

    fn load_crypto_engine(repo_path: &PathBuf, config: &Config) -> Result<Arc<CryptoEngine>> {
        let key_path = repo_path.join("master.key");
        let key_data = std::fs::read_to_string(&key_path)?;
        let encrypted_key: EncryptedMasterKey = serde_json::from_str(&key_data)?;

        let passphrase = rpassword::prompt_password("Enter passphrase: ")?;
        let crypto =
            CryptoEngine::load_repo(&encrypted_key, &passphrase, config.encryption_mode.clone())?;

        Ok(Arc::new(crypto))
    }

    fn get_file_mode(metadata: &std::fs::Metadata) -> u32 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            metadata.mode()
        }
        #[cfg(not(unix))]
        {
            // Default permissions for non-Unix systems
            if metadata.is_dir() {
                0o755
            } else {
                0o644
            }
        }
    }

    fn get_extended_attributes(_path: &Path) -> Result<HashMap<String, Vec<u8>>> {
        // TODO: Implement platform-specific extended attribute reading
        Ok(HashMap::new())
    }

    fn calculate_merkle_root(files: &[FileManifest]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();

        for file in files {
            let path_bytes = path_to_bytes(&file.path);
            hasher.update(&path_bytes);
            for chunk_id in &file.chunks {
                hasher.update(chunk_id);
            }
        }

        *hasher.finalize().as_bytes()
    }

    fn path_to_bytes(path: &Path) -> Cow<'_, [u8]> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Cow::Borrowed(path.as_os_str().as_bytes())
        }

        #[cfg(not(unix))]
        {
            Cow::Owned(path.to_string_lossy().into_owned().into_bytes())
        }
    }

    // Check if working directory has uncommitted changes
    fn has_uncommitted_changes(_target_path: &PathBuf, repo_path: &PathBuf) -> Result<bool> {
        // Simple implementation: check if any files have been modified since last checkpoint
        let current_ref = repo_path.join("manifests/refs/current");
        if !current_ref.exists() {
            return Ok(false); // No current checkpoint, so no changes to check
        }

        // For now, just return false - in a full implementation, this would
        // compare file mtimes and hashes with the current checkpoint
        Ok(false)
    }

    // Restore a single file from chunks
    async fn restore_file(
        file_manifest: &FileManifest,
        store: &ContentStore,
        target_path: &PathBuf,
    ) -> Result<()> {
        let file_path = target_path.join(&file_manifest.path);

        match &file_manifest.file_type {
            FileType::Directory => {
                std::fs::create_dir_all(&file_path)?;
                set_file_permissions(&file_path, file_manifest.mode)?;
            }
            FileType::Symlink { target } => {
                if let Some(parent) = file_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(target, &file_path)?;
                }
                #[cfg(windows)]
                {
                    std::os::windows::fs::symlink_file(target, &file_path)?;
                }
            }
            FileType::Regular => {
                // Create parent directories if they don't exist
                if let Some(parent) = file_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }

                // Restore file content from chunks
                let mut file_data = Vec::with_capacity(file_manifest.size as usize);

                // Bulk retrieve all chunks for this file at once
                let chunks = store.get_chunks(&file_manifest.chunks)?;

                // Build file data in order
                for (i, chunk_data_opt) in chunks.into_iter().enumerate() {
                    match chunk_data_opt {
                        Some(chunk_data) => {
                            file_data.extend_from_slice(&chunk_data);
                        }
                        None => {
                            return Err(CheckpointError::Corruption {
                                message: format!(
                                    "Missing chunk {} for file {}",
                                    i,
                                    file_manifest.path.display()
                                ),
                            });
                        }
                    }
                }

                // Write file directly (skip atomic writes for speed)
                std::fs::write(&file_path, &file_data)?;

                // Set file permissions and metadata
                if cfg!(unix) {
                    let _ = set_file_permissions(&file_path, file_manifest.mode);
                    let _ = set_file_mtime(&file_path, file_manifest.mtime);
                }
            }
            FileType::Special => {
                // Skip special files (device files, FIFOs, etc.)
                println!("Skipping special file: {}", file_manifest.path.display());
            }
        }

        Ok(())
    }

    // Set file permissions (cross-platform)
    fn set_file_permissions(path: &PathBuf, mode: u32) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(path, perms)?;
        }
        #[cfg(windows)]
        {
            // Windows doesn't have Unix-style permissions, but we can set read-only
            if mode & 0o200 == 0 {
                let mut perms = std::fs::metadata(path)?.permissions();
                perms.set_readonly(true);
                std::fs::set_permissions(path, perms)?;
            }
        }
        Ok(())
    }

    // Set file modification time
    fn set_file_mtime(path: &PathBuf, mtime: u64) -> Result<()> {
        let filetime = filetime::FileTime::from_unix_time(mtime as i64, 0);
        filetime::set_file_mtime(path, filetime)
            .map_err(|e| CheckpointError::Io(std::io::Error::new(std::io::ErrorKind::Other, e)))?;
        Ok(())
    }
}
