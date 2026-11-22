use std::fs::File;
use std::io::Read;
use std::path::Path;

use mai_core::ports::PortError;
use sha2::{Digest, Sha256};

const BUFFER_SIZE: usize = 1024 * 1024;

/// Computes the SHA-256 hex digest of `path` using a fixed 1 MiB streaming buffer.
pub fn compute_sha256(path: &Path) -> Result<String, PortError> {
    let mut file = File::open(path)
        .map_err(|e| PortError::Io(format!("failed to open {} for sha256: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BUFFER_SIZE];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| PortError::Io(format!("failed to read {} for sha256: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}
