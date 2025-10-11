use thiserror::Error;

#[derive(Error, Debug)]
#[allow(dead_code)]
pub enum CheckpointError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("MessagePack error: {0}")]
    MessagePack(#[from] rmp_serde::encode::Error),

    #[error("MessagePack decode error: {0}")]
    MessagePackDecode(#[from] rmp_serde::decode::Error),

    #[error("Database error: {0}")]
    Database(#[from] lmdb::Error),

    #[error("Compression error: {message}")]
    Compression { message: String },

    #[error("Cryptography error: {message}")]
    Crypto { message: String },

    #[error("Repository not found at {path}")]
    RepoNotFound { path: String },

    #[error("Repository already exists at {path}")]
    RepoExists { path: String },

    #[error("Checkpoint '{name}' not found")]
    CheckpointNotFound { name: String },

    #[error("Checkpoint '{name}' already exists")]
    CheckpointExists { name: String },

    #[error("Invalid checkpoint name: {name}")]
    InvalidCheckpointName { name: String },

    #[error("Repository is locked by process {pid} on {hostname}")]
    RepoLocked { pid: u32, hostname: String },

    #[error("Corruption detected: {message}")]
    Corruption { message: String },

    #[error("Unsupported platform feature: {feature}")]
    UnsupportedPlatform { feature: String },

    #[error("Network error: {message}")]
    Network { message: String },

    #[error("Authentication failed")]
    AuthFailed,

    #[error("Invalid passphrase")]
    InvalidPassphrase,

    #[error("Configuration error: {message}")]
    Config { message: String },
}

impl From<chacha20poly1305::Error> for CheckpointError {
    fn from(err: chacha20poly1305::Error) -> Self {
        CheckpointError::Crypto {
            message: format!("ChaCha20Poly1305 error: {:?}", err),
        }
    }
}

impl From<ed25519_dalek::SignatureError> for CheckpointError {
    fn from(err: ed25519_dalek::SignatureError) -> Self {
        CheckpointError::Crypto {
            message: format!("Ed25519 signature error: {}", err),
        }
    }
}

pub type Result<T> = std::result::Result<T, CheckpointError>;
