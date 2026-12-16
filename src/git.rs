use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Output};

use crate::error::{Result, StagecraftError};
use crate::path_bytes::{path_bytes_to_path_buf, sort_paths, GitPath};

/// Raw bytes of the Git index captured at a point in time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexSnapshot {
    /// The index file did not exist.
    Absent,
    /// The index file existed with these exact bytes.
    Present(Vec<u8>),
}

impl IndexSnapshot {
    /// Returns the captured bytes when the index existed.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Absent => None,
            Self::Present(bytes) => Some(bytes.as_slice()),
        }
    }

    /// Returns whether the index file was absent.
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    /// Consumes the snapshot and returns the captured bytes.
    pub fn into_bytes(self) -> Option<Vec<u8>> {
        match self {
            Self::Absent => None,
            Self::Present(bytes) => Some(bytes),
        }
    }
}

/// A validated Git worktree and the paths needed for index operations.
#[derive(Clone, Debug)]
pub struct GitRepository {
    root: PathBuf,
    git_dir: PathBuf,
    index_path: PathBuf,
}

/// Short alias for [`GitRepository`].
pub type Repo = GitRepository;

/// Descriptive alias for [`GitRepository`].
pub type Repository = GitRepository;

impl GitRepository {
    /// Finds the Git worktree containing `start_dir`.
    ///
    /// Bare repositories, paths outside a worktree, and repositories whose
    /// worktree cannot be determined are rejected.
    pub fn discover(start_dir: &Path) -> Result<Self> {
        discover_repository_impl(start_dir)
    }

    /// Returns the absolute worktree root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the resolved Git directory.
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Returns the resolved index path, respecting an inherited
    /// `GIT_INDEX_FILE`.
    pub fn index_path(&self) -> &Path {
        &self.index_path
    }

    /// Returns the staged Added/Copied/Modified/Renamed target paths exactly as
    /// reported by `git diff --cached --name-only --diff-filter=ACMR -z`.
    pub fn staged_acmr_paths(&self) -> Result<Vec<GitPath>> {
        let output = git_checked(
            &self.root,
            [
                "--no-optional-locks",
                "diff",
                "--cached",
                "--name-only",
                "--diff-filter=ACMR",
                "-z",
            ],
            "git diff --cached",
        )?;

        Ok(parse_sorted_nul_paths(&output.stdout))
    }

    /// Alias for [`Self::staged_acmr_paths`].
    pub fn staged_paths(&self) -> Result<Vec<GitPath>> {
        self.staged_acmr_paths()
    }

    /// Rejects the run when the index contains any unmerged stage.
    pub fn ensure_no_unmerged(&self) -> Result<()> {
        let output = git_checked(
            &self.root,
            ["--no-optional-locks", "ls-files", "--unmerged", "-z"],
            "git ls-files --unmerged",
        )?;

        if !output.stdout.is_empty() {
            let record = output.stdout.split(|byte| *byte == 0).next().unwrap_or(&[]);
            let path_bytes = record
                .iter()
                .position(|byte| *byte == b'\t')
                .map(|index| &record[index + 1..])
                .unwrap_or(record);
            let shown = String::from_utf8_lossy(path_bytes);

            return Err(StagecraftError::git(format!(
                "unresolved merge conflict in the Git index (for example {:?}); resolve all conflicts before running stagecraft-rs",
                shown
            )));
        }

        Ok(())
    }

    /// Returns the supplied targets whose staged blob differs from the
    /// worktree bytes, preserving the input order.
    ///
    /// This comparison reads the actual staged blob from the Git object
    /// database and compares it byte-for-byte with the worktree file. It does
    /// not rely on `git diff`, so assume-unchanged and skip-worktree index bits
    /// cannot hide partial staging.
    pub fn changed_paths_among(&self, targets: &[GitPath]) -> Result<Vec<GitPath>> {
        let mut result = Vec::new();

        for target in targets {
            if !self.staged_matches_worktree(target)? {
                result.push(target.clone());
            }
        }

        Ok(result)
    }

    /// Returns whether the staged blob for `path` matches the worktree bytes.
    pub fn staged_matches_worktree(&self, path: &GitPath) -> Result<bool> {
        let object_id = self.staged_blob_id(path)?;
        let staged_blob = self.read_staged_blob(&object_id)?;
        self.worktree_matches_staged_blob(path, &staged_blob)
    }

    /// Rejects the run when any matched staged path also has unstaged changes.
    ///
    /// Callers must have already passed the matched staged paths to this method
    /// before starting any command.
    pub fn ensure_no_partial_staging(&self, targets: &[GitPath]) -> Result<()> {
        let changed = self.changed_paths_among(targets)?;
        if changed.is_empty() {
            return Ok(());
        }

        let rendered = changed
            .iter()
            .map(|path| format!("{:?}", path.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(", ");

        Err(StagecraftError::git(format!(
            "partial staging is not supported for staged file(s) with additional unstaged changes: {}; stage all changes or discard the unstaged changes, then retry",
            rendered
        )))
    }

    /// Stages the exact repository-relative paths using literal pathspecs.
    pub fn stage_paths(&self, paths: &[GitPath]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }

        let mut args = Vec::with_capacity(paths.len() + 3);
        args.push(OsString::from("--literal-pathspecs"));
        args.push(OsString::from("add"));
        args.push(OsString::from("--"));

        for path in paths {
            args.push(path.to_os_string()?);
        }

        git_checked(&self.root, &args, "git add")?;
        Ok(())
    }

    /// Verifies that the index still matches `expected_index`, then stages the
    /// supplied literal paths.
    ///
    /// The index check is performed even when `paths` is empty so an external
    /// index modification is not silently ignored.
    pub fn stage_paths_checked(
        &self,
        paths: &[GitPath],
        expected_index: &IndexSnapshot,
    ) -> Result<()> {
        self.ensure_index_unchanged(expected_index)?;
        self.stage_paths(paths)
    }

    /// Reads the raw index bytes into a snapshot.
    pub fn capture_index_snapshot(&self) -> Result<IndexSnapshot> {
        match self.read_index_file_bytes()? {
            Some(bytes) => Ok(IndexSnapshot::Present(bytes)),
            None => Ok(IndexSnapshot::Absent),
        }
    }

    /// Alias for [`Self::capture_index_snapshot`].
    pub fn capture_index(&self) -> Result<IndexSnapshot> {
        self.capture_index_snapshot()
    }

    /// Returns whether the current raw index bytes match `snapshot`.
    pub fn index_matches(&self, snapshot: &IndexSnapshot) -> Result<bool> {
        Ok(&self.capture_index_snapshot()? == snapshot)
    }

    /// Rejects the run if the raw index bytes differ from `snapshot`.
    pub fn ensure_index_unchanged(&self, snapshot: &IndexSnapshot) -> Result<()> {
        if self.index_matches(snapshot)? {
            Ok(())
        } else {
            Err(StagecraftError::git(
                "the Git index changed while tasks were running; refusing to overwrite it, and the temporary backup must be retained",
            ))
        }
    }

    /// Restores the raw index bytes from `snapshot`.
    pub fn restore_index_snapshot(&self, snapshot: &IndexSnapshot) -> Result<()> {
        match snapshot {
            IndexSnapshot::Absent => match fs::remove_file(&self.index_path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(StagecraftError::git(format!(
                    "failed to remove Git index at {} while restoring the snapshot",
                    self.index_path.display()
                ))
                .with_source(error)),
            },
            IndexSnapshot::Present(bytes) => {
                fs::write(&self.index_path, bytes.as_slice()).map_err(|error| {
                    StagecraftError::git(format!(
                        "failed to restore Git index at {}",
                        self.index_path.display()
                    ))
                    .with_source(error)
                })
            }
        }
    }

    /// Alias for [`Self::restore_index_snapshot`].
    pub fn restore_index(&self, snapshot: &IndexSnapshot) -> Result<()> {
        self.restore_index_snapshot(snapshot)
    }

    /// Converts a repository-relative Git path to an absolute worktree path.
    pub fn worktree_path(&self, path: &GitPath) -> Result<PathBuf> {
        if path.is_empty() {
            return Err(StagecraftError::git(
                "an empty Git path cannot be resolved in the worktree",
            ));
        }

        let relative = PathBuf::from(path.to_os_string()?);
        if relative.is_absolute() {
            return Err(invalid_relative_path_error(path));
        }

        for component in relative.components() {
            match component {
                Component::Normal(_) => {}
                _ => return Err(invalid_relative_path_error(path)),
            }
        }

        Ok(self.root.join(relative))
    }

    /// Reads the raw worktree bytes for a repository-relative path.
    pub fn read_worktree_bytes(&self, path: &GitPath) -> Result<Vec<u8>> {
        let worktree_path = self.worktree_path(path)?;

        fs::read(&worktree_path).map_err(|error| {
            StagecraftError::git(format!(
                "failed to read worktree file {:?}",
                path.to_string_lossy()
            ))
            .with_source(error)
        })
    }

    fn staged_blob_id(&self, path: &GitPath) -> Result<String> {
        let args = vec![
            OsString::from("--no-optional-locks"),
            OsString::from("--literal-pathspecs"),
            OsString::from("ls-files"),
            OsString::from("--stage"),
            OsString::from("-z"),
            OsString::from("--"),
            path.to_os_string()?,
        ];
        let output = git_checked(&self.root, &args, "git ls-files --stage")?;

        let mut records = output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty());

        let record = match records.next() {
            Some(record) => record,
            None => {
                return Err(StagecraftError::git(format!(
                    "staged path {:?} was not found in the Git index",
                    path.to_string_lossy()
                )))
            }
        };

        if records.next().is_some() {
            return Err(StagecraftError::git(format!(
                "multiple Git index entries found for staged path {:?}",
                path.to_string_lossy()
            )));
        }

        let tab = match record.iter().position(|byte| *byte == b'\t') {
            Some(tab) => tab,
            None => return Err(malformed_index_entry(path)),
        };
        let metadata = &record[..tab];
        let recorded_path = &record[tab + 1..];

        if recorded_path != path.as_bytes() {
            return Err(StagecraftError::git(format!(
                "Git index entry path does not match requested staged path {:?}",
                path.to_string_lossy()
            )));
        }

        let mut fields = metadata.split(|byte| *byte == b' ');
        let _mode = fields.next().ok_or_else(|| malformed_index_entry(path))?;
        let object_id = fields.next().ok_or_else(|| malformed_index_entry(path))?;
        let stage = fields.next().ok_or_else(|| malformed_index_entry(path))?;

        if fields.next().is_some() {
            return Err(malformed_index_entry(path));
        }

        if stage != b"0" {
            return Err(StagecraftError::git(format!(
                "staged path {:?} does not have a merged stage-0 index entry",
                path.to_string_lossy()
            )));
        }

        match std::str::from_utf8(object_id) {
            Ok(object_id) => Ok(object_id.to_owned()),
            Err(_) => Err(StagecraftError::git(format!(
                "Git index object id for staged path {:?} is not valid UTF-8",
                path.to_string_lossy()
            ))),
        }
    }

    fn read_staged_blob(&self, object_id: &str) -> Result<Vec<u8>> {
        let output = git_checked(
            &self.root,
            ["--no-optional-locks", "cat-file", "blob", object_id],
            "git cat-file blob",
        )?;
        Ok(output.stdout)
    }

    fn worktree_matches_staged_blob(&self, path: &GitPath, blob: &[u8]) -> Result<bool> {
        let worktree_path = self.worktree_path(path)?;

        match fs::symlink_metadata(&worktree_path) {
            Ok(metadata) => {
                if !metadata.file_type().is_file() {
                    return Ok(false);
                }

                let bytes = match fs::read(&worktree_path) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        let message =
                            format!("failed to read worktree file {:?}", path.to_string_lossy());
                        return Err(StagecraftError::git(message).with_source(error));
                    }
                };

                Ok(bytes.as_slice() == blob)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => {
                let message = format!(
                    "failed to inspect worktree file {:?}",
                    path.to_string_lossy()
                );
                let error = StagecraftError::git(message).with_source(error);
                Err(error)
            }
        }
    }

    fn read_index_file_bytes(&self) -> Result<Option<Vec<u8>>> {
        match fs::read(&self.index_path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StagecraftError::git(format!(
                "failed to read Git index at {}",
                self.index_path.display()
            ))
            .with_source(error)),
        }
    }
}

/// Alias for [`GitRepository::discover`].
pub fn discover_repository(start_dir: &Path) -> Result<GitRepository> {
    GitRepository::discover(start_dir)
}

/// Alias for [`GitRepository::discover`].
pub fn discover(start_dir: &Path) -> Result<GitRepository> {
    GitRepository::discover(start_dir)
}

fn discover_repository_impl(start_dir: &Path) -> Result<GitRepository> {
    let current_dir = env::current_dir().map_err(|error| {
        StagecraftError::git("failed to determine the current working directory").with_source(error)
    })?;

    let start_abs = if start_dir.is_absolute() {
        start_dir.to_path_buf()
    } else {
        current_dir.join(start_dir)
    };

    let metadata = fs::metadata(&start_abs).map_err(|error| {
        StagecraftError::git(format!(
            "cannot access starting directory {}",
            start_abs.display()
        ))
        .with_source(error)
    })?;

    if !metadata.is_dir() {
        return Err(StagecraftError::git(format!(
            "starting path is not a directory: {}",
            start_abs.display()
        )));
    }

    let output = git_output(
        &start_abs,
        [
            "--no-optional-locks",
            "rev-parse",
            "--is-inside-work-tree",
            "--is-bare-repository",
            "--show-toplevel",
            "--git-dir",
            "--git-path",
            "index",
        ],
        "git rev-parse",
    )?;

    if !output.status.success() {
        let lines = output_lines(&output.stdout);
        let inside = lines.first().and_then(|line| parse_rev_bool(line));
        let bare = lines.get(1).and_then(|line| parse_rev_bool(line));

        if bare == Some(true) {
            return Err(StagecraftError::git(
                "bare Git repositories are not supported",
            ));
        }

        if inside == Some(false) {
            return Err(StagecraftError::git(
                "the selected directory is not inside a Git worktree",
            ));
        }

        return Err(git_failure("git rev-parse", &output));
    }

    let lines = output_lines(&output.stdout);
    if lines.len() != 5 {
        return Err(StagecraftError::git(format!(
            "unexpected output from git rev-parse: expected 5 lines, got {}",
            lines.len()
        )));
    }

    let inside = parse_rev_bool(lines[0]).ok_or_else(|| {
        StagecraftError::git("unexpected output from git rev-parse for --is-inside-work-tree")
    })?;
    let bare = parse_rev_bool(lines[1]).ok_or_else(|| {
        StagecraftError::git("unexpected output from git rev-parse for --is-bare-repository")
    })?;

    if bare {
        return Err(StagecraftError::git(
            "bare Git repositories are not supported",
        ));
    }

    if !inside {
        return Err(StagecraftError::git(
            "the selected directory is not inside a Git worktree",
        ));
    }

    let reported_root = path_bytes_to_path_buf(lines[2])?;
    let root = if reported_root.is_absolute() {
        reported_root
    } else {
        start_abs.join(reported_root)
    };

    let reported_git_dir = path_bytes_to_path_buf(lines[3])?;
    let git_dir = if reported_git_dir.is_absolute() {
        reported_git_dir
    } else {
        start_abs.join(reported_git_dir)
    };

    let reported_index = path_bytes_to_path_buf(lines[4])?;
    let reported_index = if reported_index.is_absolute() {
        reported_index
    } else {
        start_abs.join(reported_index)
    };

    let index_path = if let Some(value) = env::var_os("GIT_INDEX_FILE") {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            path
        } else {
            root.join(path)
        }
    } else {
        reported_index
    };

    Ok(GitRepository {
        root,
        git_dir,
        index_path,
    })
}

fn output_lines<'a>(bytes: &'a [u8]) -> Vec<&'a [u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }

    let mut end = bytes.len();
    if bytes[end - 1] == b'\n' {
        end -= 1;
    }

    if end == 0 {
        return Vec::new();
    }

    let body = &bytes[..end];
    body.split(|byte| *byte == b'\n')
        .map(|line| {
            if line.last().copied() == Some(b'\r') {
                &line[..line.len() - 1]
            } else {
                line
            }
        })
        .collect()
}

fn parse_rev_bool(line: &[u8]) -> Option<bool> {
    if line == &b"true"[..] {
        Some(true)
    } else if line == &b"false"[..] {
        Some(false)
    } else {
        None
    }
}

fn parse_sorted_nul_paths(bytes: &[u8]) -> Vec<GitPath> {
    let mut paths = Vec::new();

    for record in bytes.split(|byte| *byte == 0) {
        if !record.is_empty() {
            paths.push(GitPath::from(record.to_vec()));
        }
    }

    sort_paths(&mut paths);
    paths
}

fn malformed_index_entry(path: &GitPath) -> StagecraftError {
    StagecraftError::git(format!(
        "malformed Git index entry for staged path {:?}",
        path.to_string_lossy()
    ))
}

fn invalid_relative_path_error(path: &GitPath) -> StagecraftError {
    StagecraftError::git(format!(
        "path {:?} is not a safe repository-relative path",
        path.to_string_lossy()
    ))
}

fn git_output<I, S>(dir: &Path, args: I, context: &str) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = Command::new("git");
    command.current_dir(dir);
    command.args(args);

    command.output().map_err(|error| {
        StagecraftError::git(format!(
            "failed to execute {}: git could not be started",
            context
        ))
        .with_source(error)
    })
}

fn git_checked<I, S>(dir: &Path, args: I, context: &str) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = git_output(dir, args, context)?;

    if output.status.success() {
        Ok(output)
    } else {
        Err(git_failure(context, &output))
    }
}

fn git_failure(context: &str, output: &Output) -> StagecraftError {
    let status = format_exit_status(&output.status);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();

    if stderr.is_empty() {
        StagecraftError::git(format!("{} failed with {}", context, status))
    } else {
        StagecraftError::git(format!("{} failed with {}: {}", context, status, stderr))
    }
}

fn format_exit_status(status: &ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {}", code),
        None => "abnormal termination".to_string(),
    }
}
