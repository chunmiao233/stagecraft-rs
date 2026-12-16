use std::fmt;
use std::path::Path;

use globset::{Glob, GlobBuilder, GlobMatcher};

use crate::error::{Result, StagecraftError};
use crate::path_bytes::GitPath;

/// A validated and compiled glob pattern.
pub struct CompiledGlob {
    normalized: String,
    matcher: GlobMatcher,
}

/// Alias for callers that refer to a compiled pattern.
pub type CompiledPattern = CompiledGlob;

impl CompiledGlob {
    /// Compiles and validates a glob pattern.
    pub fn new(pattern: &str) -> Result<Self> {
        compile_glob(pattern)
    }

    /// Compiles and validates a glob pattern.
    pub fn from_pattern(pattern: &str) -> Result<Self> {
        compile_glob(pattern)
    }

    /// Compiles and validates a glob pattern.
    pub fn compile(pattern: &str) -> Result<Self> {
        compile_glob(pattern)
    }

    /// Returns the normalized pattern, with leading `./` removed.
    pub fn normalized(&self) -> &str {
        &self.normalized
    }

    /// Returns the normalized pattern.
    pub fn normalized_pattern(&self) -> &str {
        &self.normalized
    }

    /// Returns the normalized pattern.
    pub fn pattern(&self) -> &str {
        &self.normalized
    }

    /// Returns the normalized pattern.
    pub fn as_str(&self) -> &str {
        &self.normalized
    }

    /// Matches a repository-relative Git path against this pattern.
    ///
    /// On Unix, non-UTF-8 Git paths retain their original bytes. On Windows,
    /// paths that cannot be represented as Unicode produce an error.
    pub fn is_match(&self, path: &GitPath) -> Result<bool> {
        let path_buf = path.to_path_buf()?;
        Ok(self.matcher.is_match(path_buf.as_path()))
    }

    /// Matches a repository-relative Git path against this pattern.
    pub fn matches(&self, path: &GitPath) -> Result<bool> {
        self.is_match(path)
    }

    /// Matches raw Git path bytes against this pattern.
    pub fn is_match_bytes(&self, path: &[u8]) -> Result<bool> {
        let git_path = GitPath::from_bytes(path.to_vec());
        self.is_match(&git_path)
    }

    /// Matches a valid UTF-8 repository-relative path against this pattern.
    pub fn is_match_str(&self, path: &str) -> bool {
        self.matcher.is_match(Path::new(path))
    }
}

impl fmt::Debug for CompiledGlob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledGlob")
            .field("pattern", &self.normalized)
            .finish()
    }
}

impl fmt::Display for CompiledGlob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.normalized)
    }
}

/// Validates and compiles a glob pattern.
pub fn compile_glob(pattern: &str) -> Result<CompiledGlob> {
    let normalized = normalize_and_check_unsupported(pattern)?;
    let glob = build_glob(pattern, &normalized)?;
    Ok(CompiledGlob {
        matcher: glob.compile_matcher(),
        normalized,
    })
}

/// Validates and compiles a glob pattern.
pub fn compile(pattern: &str) -> Result<CompiledGlob> {
    compile_glob(pattern)
}

/// Validates a glob pattern, including globset syntax validation.
pub fn validate_glob(pattern: &str) -> Result<()> {
    compile_glob(pattern).map(|_| ())
}

/// Normalizes and validates a glob pattern.
pub fn normalize_glob(pattern: &str) -> Result<String> {
    normalize_and_validate_glob(pattern)
}

/// Normalizes and validates a glob pattern.
pub fn normalize_glob_pattern(pattern: &str) -> Result<String> {
    normalize_and_validate_glob(pattern)
}

/// Normalizes leading `./` components, rejects unsupported constructs, and
/// validates the resulting globset pattern.
pub fn normalize_and_validate_glob(pattern: &str) -> Result<String> {
    let normalized = normalize_and_check_unsupported(pattern)?;
    let _ = build_glob(pattern, &normalized)?;
    Ok(normalized)
}

/// Validates and matches a Git path with a glob pattern.
pub fn matches_glob(pattern: &str, path: &GitPath) -> Result<bool> {
    compile_glob(pattern)?.is_match(path)
}

fn normalize_and_check_unsupported(pattern: &str) -> Result<String> {
    if pattern.as_bytes().contains(&0) {
        return Err(StagecraftError::config(format!(
            "glob pattern {pattern:?} contains a NUL byte"
        )));
    }

    if pattern.contains('\\') {
        return Err(StagecraftError::config(format!(
            "backslash path separators are not supported in glob pattern {pattern:?}"
        )));
    }

    let mut normalized = pattern;
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest;
    }

    if normalized.is_empty() {
        return Err(StagecraftError::config(format!(
            "glob pattern {pattern:?} is empty after removing leading \"./\""
        )));
    }

    if normalized.starts_with('!') {
        return Err(StagecraftError::config(format!(
            "negated glob patterns are not supported: {pattern:?}"
        )));
    }

    if is_absolute_pattern(normalized) {
        return Err(StagecraftError::config(format!(
            "absolute glob patterns are not allowed: {pattern:?}"
        )));
    }

    for segment in normalized.split('/') {
        if segment == ".." {
            return Err(StagecraftError::config(format!(
                "glob pattern must not contain a `..` path segment: {pattern:?}"
            )));
        }
    }

    if contains_extglob(normalized) {
        return Err(StagecraftError::config(format!(
            "extglob syntax is not supported in glob pattern: {pattern:?}"
        )));
    }

    if contains_brace_numeric_sequence(normalized) {
        return Err(StagecraftError::config(format!(
            "brace numeric sequences are not supported in glob pattern: {pattern:?}"
        )));
    }

    Ok(normalized.to_owned())
}

fn build_glob(original: &str, normalized: &str) -> Result<Glob> {
    GlobBuilder::new(normalized)
        .case_insensitive(false)
        .literal_separator(true)
        .build()
        .map_err(|error| {
            StagecraftError::config(format!(
                "invalid glob pattern {original:?} (normalized {normalized:?}): {error}"
            ))
        })
}

fn is_absolute_pattern(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();

    if bytes.first() == Some(&b'/') {
        return true;
    }

    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return bytes.len() == 2 || bytes[2] == b'/' || bytes[2] == b'\\';
    }

    false
}

fn is_extglob_meta(byte: u8) -> bool {
    matches!(byte, b'?' | b'*' | b'+' | b'@' | b'!')
}

fn contains_extglob(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut index = 0usize;
    let mut in_class = false;
    let mut class_can_close = false;

    while index < bytes.len() {
        let byte = bytes[index];

        if in_class {
            if byte == b']' && class_can_close {
                in_class = false;
            } else {
                class_can_close = true;
            }
            index += 1;
            continue;
        }

        if byte == b'[' {
            in_class = true;
            class_can_close = false;
            index += 1;
            if index < bytes.len() && (bytes[index] == b'!' || bytes[index] == b'^') {
                index += 1;
            }
            continue;
        }

        if index + 1 < bytes.len() && is_extglob_meta(byte) && bytes[index + 1] == b'(' {
            return true;
        }

        index += 1;
    }

    false
}

fn contains_brace_numeric_sequence(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut index = 0usize;
    let mut in_class = false;
    let mut class_can_close = false;
    let mut brace_depth = 0usize;

    while index < bytes.len() {
        let byte = bytes[index];

        if in_class {
            if byte == b']' && class_can_close {
                in_class = false;
            } else {
                class_can_close = true;
            }
            index += 1;
            continue;
        }

        if byte == b'[' {
            in_class = true;
            class_can_close = false;
            index += 1;
            if index < bytes.len() && (bytes[index] == b'!' || bytes[index] == b'^') {
                index += 1;
            }
            continue;
        }

        match byte {
            b'{' => {
                brace_depth += 1;
                index += 1;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                index += 1;
            }
            b'.' if brace_depth > 0 && index + 1 < bytes.len() && bytes[index + 1] == b'.' => {
                if is_numeric_range_at(bytes, index) {
                    return true;
                }
                index += 2;
            }
            _ => {
                index += 1;
            }
        }
    }

    false
}

fn is_numeric_range_at(bytes: &[u8], dots: usize) -> bool {
    if dots == 0 || dots + 2 >= bytes.len() {
        return false;
    }

    if !bytes[dots - 1].is_ascii_digit() {
        return false;
    }

    let mut left_start = dots - 1;
    while left_start > 0 && bytes[left_start - 1].is_ascii_digit() {
        left_start -= 1;
    }

    if left_start > 0 && (bytes[left_start - 1] == b'-' || bytes[left_start - 1] == b'+') {
        left_start -= 1;
    }

    if left_start == 0 || !matches!(bytes[left_start - 1], b'{' | b',') {
        return false;
    }

    let mut right_start = dots + 2;
    if right_start >= bytes.len() {
        return false;
    }

    if bytes[right_start] == b'-' || bytes[right_start] == b'+' {
        right_start += 1;
    }

    let mut right_end = right_start;
    while right_end < bytes.len() && bytes[right_end].is_ascii_digit() {
        right_end += 1;
    }

    if right_end == right_start || right_end >= bytes.len() {
        return false;
    }

    match bytes[right_end] {
        b',' | b'}' => true,
        b'.' => right_end + 1 < bytes.len() && bytes[right_end + 1] == b'.',
        _ => false,
    }
}
