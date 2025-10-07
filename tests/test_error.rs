use checkpoint::error::{CheckpointError, Result};
use std::io;

#[test]
fn test_io_error_conversion() {
    let io_error = io::Error::new(io::ErrorKind::NotFound, "File not found");
    let checkpoint_error: CheckpointError = io_error.into();
    
    match checkpoint_error {
        CheckpointError::Io(_) => {}, // Expected
        _ => panic!("Expected IO error variant"),
    }
}

#[test]
fn test_crypto_error_creation() {
    let crypto_error = CheckpointError::Crypto {
        message: "Test crypto error".to_string()
    };
    
    let error_string = format!("{}", crypto_error);
    assert!(error_string.contains("Test crypto error"));
    assert!(error_string.contains("Cryptography error"));
}

#[test]
fn test_repo_error_variants() {
    let repo_not_found = CheckpointError::RepoNotFound {
        path: "/test/path".to_string()
    };
    
    let repo_exists = CheckpointError::RepoExists {
        path: "/test/path".to_string()
    };
    
    // Verify error messages contain path
    assert!(format!("{}", repo_not_found).contains("/test/path"));
    assert!(format!("{}", repo_exists).contains("/test/path"));
    
    // Verify they are different variants
    assert_ne!(
        std::mem::discriminant(&repo_not_found),
        std::mem::discriminant(&repo_exists)
    );
}

#[test]
fn test_checkpoint_error_variants() {
    let checkpoint_not_found = CheckpointError::CheckpointNotFound {
        name: "test_checkpoint".to_string()
    };
    
    let checkpoint_exists = CheckpointError::CheckpointExists {
        name: "test_checkpoint".to_string()
    };
    
    let invalid_name = CheckpointError::InvalidCheckpointName {
        name: "invalid/name".to_string()
    };
    
    // Verify error messages
    assert!(format!("{}", checkpoint_not_found).contains("test_checkpoint"));
    assert!(format!("{}", checkpoint_exists).contains("test_checkpoint"));
    assert!(format!("{}", invalid_name).contains("invalid/name"));
    
    // Verify all are different variants
    assert_ne!(
        std::mem::discriminant(&checkpoint_not_found),
        std::mem::discriminant(&checkpoint_exists)
    );
    assert_ne!(
        std::mem::discriminant(&checkpoint_exists),
        std::mem::discriminant(&invalid_name)
    );
}

#[test]
fn test_repo_locked_error() {
    let repo_locked = CheckpointError::RepoLocked {
        pid: 1234,
        hostname: "testhost".to_string()
    };
    
    let error_msg = format!("{}", repo_locked);
    assert!(error_msg.contains("1234"));
    assert!(error_msg.contains("testhost"));
    assert!(error_msg.contains("locked"));
}

#[test]
fn test_corruption_error() {
    let corruption = CheckpointError::Corruption {
        message: "Data integrity check failed".to_string()
    };
    
    let error_msg = format!("{}", corruption);
    assert!(error_msg.contains("Data integrity check failed"));
    assert!(error_msg.contains("Corruption"));
}

#[test]
fn test_error_debug_format() {
    let crypto_error = CheckpointError::Crypto {
        message: "test message".to_string()
    };
    
    let debug_string = format!("{:?}", crypto_error);
    assert!(debug_string.contains("Crypto"));
    assert!(debug_string.contains("test message"));
}

#[test]
fn test_result_type_usage() {
    fn test_function_success() -> Result<i32> {
        Ok(42)
    }
    
    fn test_function_error() -> Result<i32> {
        Err(CheckpointError::Crypto {
            message: "test error".to_string()
        })
    }
    
    // Test successful result
    let success_result = test_function_success();
    assert!(success_result.is_ok());
    assert_eq!(success_result.unwrap(), 42);
    
    // Test error result
    let error_result = test_function_error();
    assert!(error_result.is_err());
    
    match error_result {
        Err(CheckpointError::Crypto { message }) => {
            assert_eq!(message, "test error");
        }
        _ => panic!("Unexpected error type"),
    }
}

#[test]
fn test_error_chain_with_io() {
    let io_error = io::Error::new(io::ErrorKind::PermissionDenied, "Access denied");
    let checkpoint_error: CheckpointError = io_error.into();
    
    // Verify error source chain
    match checkpoint_error {
        CheckpointError::Io(ref err) => {
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(err.to_string(), "Access denied");
        }
        _ => panic!("Expected IO error"),
    }
}

#[test]
fn test_error_propagation() {
    fn inner_function() -> Result<()> {
        Err(CheckpointError::Network {
            message: "Connection failed".to_string()
        })
    }
    
    fn outer_function() -> Result<()> {
        inner_function()?;
        Ok(())
    }
    
    let result = outer_function();
    assert!(result.is_err());
    
    match result {
        Err(CheckpointError::Network { message }) => {
            assert_eq!(message, "Connection failed");
        }
        _ => panic!("Error was not propagated correctly"),
    }
}

#[test]
fn test_error_send_sync() {
    // Verify that our error types implement Send + Sync
    // This is important for async/concurrent usage
    
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<CheckpointError>();
    
    // Test that errors can be passed across thread boundaries
    let error = CheckpointError::Crypto {
        message: "thread test".to_string()
    };
    
    let handle = std::thread::spawn(move || {
        format!("{}", error)
    });
    
    let result = handle.join().unwrap();
    assert!(result.contains("thread test"));
}

#[test]
fn test_json_error_conversion() {
    // Test that serde_json errors convert properly
    let json_result = serde_json::from_str::<serde_json::Value>("invalid json");
    assert!(json_result.is_err());
    
    // Test conversion through ? operator
    fn test_json_parsing() -> Result<serde_json::Value> {
        let value: serde_json::Value = serde_json::from_str("invalid json")?;
        Ok(value)
    }
    
    let result = test_json_parsing();
    assert!(result.is_err());
    
    match result {
        Err(CheckpointError::Serialization(_)) => {}, // Expected
        _ => panic!("Expected serialization error"),
    }
}

#[test]
fn test_unsupported_platform_error() {
    let platform_error = CheckpointError::UnsupportedPlatform {
        feature: "extended attributes".to_string()
    };
    
    let error_msg = format!("{}", platform_error);
    assert!(error_msg.contains("extended attributes"));
    assert!(error_msg.contains("Unsupported platform"));
}