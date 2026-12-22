use std::path::Path;

use secs_types::ipc::{ErrorCode, IpcError};

pub(crate) fn is_link_or_junction(metadata: &std::fs::Metadata) -> bool {
    secs_graph::files::is_link_or_reparse(metadata)
}

/// What tells one version of a file from another without reading it. `None`
/// when there is no file there.
pub(crate) type FileIdentity = (u64, std::time::SystemTime);

pub(crate) fn file_identity(path: &Path) -> Option<FileIdentity> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

pub(crate) fn io_failure(path: &Path, error: &std::io::Error, code: ErrorCode) -> IpcError {
    let detail = error.to_string();
    let lowercase = detail.to_ascii_lowercase();
    let denied = error.kind() == std::io::ErrorKind::PermissionDenied
        || lowercase.contains("permission denied")
        || lowercase.contains("access is denied");
    IpcError::new(
        if denied {
            ErrorCode::PermissionDenied
        } else {
            code
        },
        detail,
    )
    .with_param("path", path.to_string_lossy())
}

/// A file that could not be read. `reason` picks the sentence about access to
/// a file; the code's own is about writing to a folder.
pub(crate) fn read_failed(path: &Path, error: std::io::Error) -> IpcError {
    let error = IpcError::io(ErrorCode::ProjectIo, path, error);
    if error.code == ErrorCode::PermissionDenied {
        error.with_param("reason", "permission_denied")
    } else {
        error
    }
}

/// The largest settings or target-curve file the service reads or writes.
pub(crate) const SMALL_FILE_LIMIT: u64 = 1024 * 1024;

/// Reads a file of at most [`SMALL_FILE_LIMIT`] bytes.
pub(crate) fn read_small(path: &Path) -> Result<Vec<u8>, IpcError> {
    use std::io::Read as _;

    let failed = |error| read_failed(path, error);
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(failed)?
        .take(SMALL_FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > SMALL_FILE_LIMIT {
        return Err(bad_file(path, "file exceeds 1 MiB"));
    }
    Ok(bytes)
}

/// A file that was read but does not hold what it should.
pub(crate) fn bad_file(path: &Path, detail: impl ToString) -> IpcError {
    IpcError::new(ErrorCode::ProjectIo, detail.to_string())
        .with_param("path", path.to_string_lossy())
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8], code: ErrorCode) -> Result<(), IpcError> {
    secs_types::fs::write_atomic_bytes(path, bytes).map_err(|error| io_failure(path, &error, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_denied_write_is_permission_denied_for_every_caller_td208() {
        let path = Path::new("settings.json");
        for code in [ErrorCode::ProjectIo, ErrorCode::ApplyFailed] {
            let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let error = io_failure(path, &denied, code);
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.params["path"], path.to_string_lossy());
        }

        let denied = std::io::Error::other("Access is denied. (os error 5)");
        let error = io_failure(path, &denied, ErrorCode::ProjectIo);
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(error.params["path"], path.to_string_lossy());

        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        for code in [ErrorCode::ProjectIo, ErrorCode::ApplyFailed] {
            let error = io_failure(path, &missing, code);
            assert_eq!(error.code, code);
            assert_eq!(error.params["path"], path.to_string_lossy());
        }
    }
}
