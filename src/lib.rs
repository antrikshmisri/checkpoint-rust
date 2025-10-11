//! Checkpoint - Fast, secure backup with content-defined chunking
//!
//! This library provides the core functionality for the checkpoint backup system,
//! including chunking, encryption, storage, and configuration management.

pub mod chunking;
pub mod config;
pub mod crypto;
pub mod error;
pub mod stats;
pub mod storage;

// Re-export commonly used types
pub use error::{CheckpointError, Result};
