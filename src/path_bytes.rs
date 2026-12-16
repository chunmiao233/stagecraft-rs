use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::{Result, StagecraftError};

/// A repository-relative Git path kept as raw bytes.
///
/// Git paths are not necessarily valid UTF-8 on Unix, so the bytes are retained
/// verbatim. Ordering is lexicographic byte ordering.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GitPath {
    bytes: Vec<u8>,
}

/// Alias for callers that refer to the byte representation directly.
pub type PathBytes = GitPath;

impl GitPath {
    /// Creates a Git path from owned bytes.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Creates a Git path from any byte container.
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
        }
    }

    /// Returns the raw Git path bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the path and returns its raw bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Returns the path length in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Returns whether the path is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Returns a lossy textual representation suitable for diagnostics.
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.bytes)
    }

    /// Converts the path to an OS string suitable for command arguments.
    ///
    /// On Unix, the raw bytes are preserved. On Windows, the path must be
    /// representable as UTF-8-derived Unicode; otherwise an error is returned.
    pub fn to_os_string(&self) -> Result<OsString> {
        path_bytes_to_os_string(&self.bytes)
    }

    /// Converts the path to an owned filesystem path.
    pub fn to_path_buf(&self) -> Result<PathBuf> {
        path_bytes_to_path_buf(&self.bytes)
    }
}

impl AsRef<[u8]> for GitPath {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl From<Vec<u8>> for GitPath {
    fn from(bytes: Vec<u8>) -> Self {
        Self::new(bytes)
    }
}

impl From<&[u8]> for GitPath {
    fn from(bytes: &[u8]) -> Self {
        Self::new(bytes.to_vec())
    }
}

impl From<GitPath> for Vec<u8> {
    fn from(path: GitPath) -> Self {
        path.into_bytes()
    }
}

impl std::convert::TryFrom<GitPath> for OsString {
    type Error = StagecraftError;

    fn try_from(path: GitPath) -> Result<Self> {
        path.to_os_string()
    }
}

impl std::convert::TryFrom<&GitPath> for OsString {
    type Error = StagecraftError;

    fn try_from(path: &GitPath) -> Result<Self> {
        path.to_os_string()
    }
}

/// Stably sorts paths by their raw byte representation.
pub fn sort_paths<T>(paths: &mut [T])
where
    T: AsRef<[u8]>,
{
    paths.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
}

/// Stably sorts a collection of raw Git paths by byte order.
pub fn sort_git_paths(paths: &mut [Vec<u8>]) {
    sort_paths(paths);
}

/// Converts raw Git path bytes to an OS string for use as a process argument.
///
/// Unix preserves the original bytes. Windows rejects bytes that cannot be
/// represented as valid Unicode. NUL bytes are rejected on every platform
/// because they cannot be passed as process arguments.
pub fn path_bytes_to_os_string(bytes: &[u8]) -> Result<OsString> {
    if bytes.contains(&0) {
        return Err(StagecraftError::git(format!(
            "path {:?} contains a NUL byte and cannot be passed as an argument",
            String::from_utf8_lossy(bytes)
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;

        Ok(OsString::from_vec(bytes.to_vec()))
    }

    #[cfg(windows)]
    {
        let text = std::str::from_utf8(bytes).map_err(|error| {
            StagecraftError::git(format!(
                "Windows cannot represent Git path {:?} as a process argument: {error}",
                String::from_utf8_lossy(bytes)
            ))
        })?;
        Ok(OsString::from(text))
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = bytes;
        Err(StagecraftError::git(
            "this platform cannot convert raw Git path bytes to process arguments",
        ))
    }
}

/// Converts raw Git path bytes to an OS string for use as an argv element.
pub fn path_bytes_to_arg(bytes: &[u8]) -> Result<OsString> {
    path_bytes_to_os_string(bytes)
}

/// Converts raw Git path bytes to an owned filesystem path.
pub fn path_bytes_to_path_buf(bytes: &[u8]) -> Result<PathBuf> {
    Ok(PathBuf::from(path_bytes_to_os_string(bytes)?))
}
