use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tempfile::{Builder, NamedTempFile, TempDir};

use crate::error::{Result, StagecraftError};
use crate::path_bytes::GitPath;

const BACKUP_DIR_PREFIX: &str = "stagecraft-rs-backup-";
const INDEX_BACKUP_NAME: &str = "index.original";
const FILES_BACKUP_DIR: &str = "files";

#[derive(Debug)]
struct FileBackup {
    relative_display: String,
    workspace_path: PathBuf,
    backup_path: PathBuf,
    permissions: fs::Permissions,
}

/// A temporary backup of the Git index and of every target file's worktree
/// bytes.
///
/// The backup must be finalized explicitly:
///
/// - call [`BackupSession::complete_success`] after the task succeeds;
/// - call [`BackupSession::rollback`] after a task or staging failure;
/// - call [`BackupSession::preserve_backup`] when intentionally retaining it.
///
/// If the value is dropped without being finalized, its directory is
/// preserved and its path is written to standard error instead of being
/// silently deleted.
pub struct BackupSession {
    tempdir: Option<TempDir>,
    backup_path: PathBuf,
    index_path: PathBuf,
    original_index: Vec<u8>,
    index_permissions: fs::Permissions,
    files: Vec<FileBackup>,
}

/// Convenience alias for the backup session type.
pub type Backup = BackupSession;

impl BackupSession {
    /// Creates a backup session.
    ///
    /// `index_path` must identify the active Git index file. `git_root` is the
    /// worktree root, and `targets` are repository-relative staged paths whose
    /// worktree bytes must be preserved.
    pub fn create(index_path: &Path, git_root: &Path, targets: &[GitPath]) -> Result<Self> {
        let original_index = fs::read(index_path).map_err(|error| {
            git_io_error(
                format!("failed to read Git index {}", index_path.display()),
                error,
            )
        })?;

        let index_metadata = fs::metadata(index_path).map_err(|error| {
            git_io_error(
                format!("failed to inspect Git index {}", index_path.display()),
                error,
            )
        })?;
        let index_permissions = index_metadata.permissions();

        let tempdir = Builder::new()
            .prefix(BACKUP_DIR_PREFIX)
            .tempdir()
            .map_err(|error| task_io_error("failed to create temporary backup directory", error))?;

        let backup_path = tempdir.path().to_path_buf();
        let index_backup_path = backup_path.join(INDEX_BACKUP_NAME);
        fs::write(&index_backup_path, &original_index).map_err(|error| {
            task_io_error(
                format!(
                    "failed to write index backup to {}",
                    index_backup_path.display()
                ),
                error,
            )
        })?;

        let files_backup_dir = backup_path.join(FILES_BACKUP_DIR);
        if !targets.is_empty() {
            fs::create_dir_all(&files_backup_dir).map_err(|error| {
                task_io_error(
                    format!(
                        "failed to create file backup directory {}",
                        files_backup_dir.display()
                    ),
                    error,
                )
            })?;
        }

        let mut files = Vec::with_capacity(targets.len());
        for (position, target) in targets.iter().enumerate() {
            let relative_display = target.to_string_lossy().into_owned();
            let relative_path = target.to_path_buf().map_err(|error| {
                error.with_context(format!(
                    "failed to convert staged path '{}' for backup",
                    relative_display
                ))
            })?;
            let workspace_path = git_root.join(relative_path);

            let metadata = fs::symlink_metadata(&workspace_path).map_err(|error| {
                git_io_error(
                    format!(
                        "failed to inspect staged file '{}' at {}",
                        relative_display,
                        workspace_path.display()
                    ),
                    error,
                )
            })?;

            if !metadata.file_type().is_file() {
                return Err(StagecraftError::git(format!(
                    "staged path '{}' is not a regular file and cannot be backed up",
                    relative_display
                )));
            }

            let permissions = metadata.permissions();
            let bytes = fs::read(&workspace_path).map_err(|error| {
                task_io_error(
                    format!(
                        "failed to read staged file '{}' at {}",
                        relative_display,
                        workspace_path.display()
                    ),
                    error,
                )
            })?;

            let file_backup_path = files_backup_dir.join(format!("{position:08}.orig"));
            fs::write(&file_backup_path, &bytes).map_err(|error| {
                task_io_error(
                    format!(
                        "failed to write backup for '{}' to {}",
                        relative_display,
                        file_backup_path.display()
                    ),
                    error,
                )
            })?;

            files.push(FileBackup {
                relative_display,
                workspace_path,
                backup_path: file_backup_path,
                permissions,
            });
        }

        Ok(Self {
            tempdir: Some(tempdir),
            backup_path,
            index_path: index_path.to_path_buf(),
            original_index,
            index_permissions,
            files,
        })
    }

    /// Alias for [`BackupSession::create`].
    pub fn new(index_path: &Path, git_root: &Path, targets: &[GitPath]) -> Result<Self> {
        Self::create(index_path, git_root, targets)
    }

    /// Returns the directory holding this backup.
    pub fn backup_dir(&self) -> &Path {
        &self.backup_path
    }

    /// Returns the Git index path captured by this backup.
    pub fn index_path(&self) -> &Path {
        &self.index_path
    }

    /// Returns the number of target files backed up.
    pub fn target_count(&self) -> usize {
        self.files.len()
    }

    /// Reads the current Git index and reports whether its bytes differ from
    /// the startup snapshot.
    pub fn index_changed_externally(&self) -> Result<bool> {
        let current = fs::read(&self.index_path).map_err(|error| {
            git_io_error(
                format!(
                    "failed to read Git index {} while checking for external changes; backup directory: {}",
                    self.index_path.display(),
                    self.backup_path.display()
                ),
                error,
            )
        })?;

        Ok(current.as_slice() != self.original_index.as_slice())
    }

    /// Verifies that the Git index still equals the startup snapshot.
    ///
    /// This does not consume the session. Callers that propagate the error
    /// should let the session drop, or call [`BackupSession::preserve_backup`],
    /// so the backup directory is retained.
    pub fn verify_index_unchanged(&self) -> Result<()> {
        if self.index_changed_externally()? {
            return Err(StagecraftError::git(format!(
                "Git index {} changed externally during the task; refusing to overwrite it; backup directory: {}",
                self.index_path.display(),
                self.backup_path.display()
            )));
        }
        Ok(())
    }

    /// Verifies the index before staging command results.
    ///
    /// On success the same session is returned so it can later be finalized.
    /// On any verification failure the backup is preserved and an error
    /// containing its path is returned.
    pub fn prepare_for_staging(self) -> Result<Self> {
        match self.index_changed_externally() {
            Ok(false) => Ok(self),
            Ok(true) => {
                let index_path = self.index_path.clone();
                let backup_path = self.preserve_backup();
                Err(StagecraftError::git(format!(
                    "Git index {} changed externally during the task; refusing to overwrite it; backup preserved at {}",
                    index_path.display(),
                    backup_path.display()
                )))
            }
            Err(error) => {
                let backup_path = self.preserve_backup();
                Err(error.with_context(format!("backup preserved at {}", backup_path.display())))
            }
        }
    }

    /// Removes the temporary backup after a successful task and successful
    /// staging.
    pub fn complete_success(mut self) -> Result<()> {
        let Some(tempdir) = self.tempdir.take() else {
            return Ok(());
        };

        let backup_path = tempdir.path().to_path_buf();
        tempdir.close().map_err(|error| {
            task_io_error(
                format!(
                    "task succeeded, but failed to remove temporary backup directory {}",
                    backup_path.display()
                ),
                error,
            )
        })
    }

    /// Restores every target file's worktree bytes and the original Git index.
    ///
    /// The caller should attach the original task or staging error as outer
    /// context when this method also returns an error. If restoration is
    /// incomplete, or if the index changed externally and therefore cannot be
    /// overwritten, the backup directory is preserved and its path is included
    /// in the returned error.
    pub fn rollback(mut self) -> Result<()> {
        let mut failures = Vec::new();

        for file in &self.files {
            if let Err(error) = restore_file(file) {
                failures.push(error);
            }
        }

        if let Err(error) = self.restore_index() {
            failures.push(error);
        }

        if failures.is_empty() {
            if let Some(tempdir) = self.tempdir.take() {
                let backup_path = tempdir.path().to_path_buf();
                if let Err(error) = tempdir.close() {
                    return Err(task_io_error(
                        format!(
                            "rollback succeeded, but failed to remove temporary backup directory {}",
                            backup_path.display()
                        ),
                        error,
                    ));
                }
            }
            Ok(())
        } else {
            if let Some(tempdir) = self.tempdir.take() {
                let _ = tempdir.into_path();
            }

            Err(StagecraftError::task(format!(
                "rollback incomplete: {}; backup preserved at {}",
                failures.join("; "),
                self.backup_path.display()
            )))
        }
    }

    /// Consumes the session while keeping the backup directory on disk.
    pub fn preserve_backup(mut self) -> PathBuf {
        if let Some(tempdir) = self.tempdir.take() {
            let _ = tempdir.into_path();
        }
        self.backup_path.clone()
    }

    fn restore_index(&self) -> std::result::Result<(), String> {
        let current = fs::read(&self.index_path).map_err(|error| {
            format!(
                "failed to read Git index {} before restoring it: {}",
                self.index_path.display(),
                error
            )
        })?;

        if current.as_slice() != self.original_index.as_slice() {
            return Err(format!(
                "Git index {} changed externally during the task; refusing to overwrite it",
                self.index_path.display()
            ));
        }

        write_index_atomically(
            &self.index_path,
            &self.original_index,
            &self.index_permissions,
        )
        .map_err(|error| {
            format!(
                "failed to restore Git index {}: {}",
                self.index_path.display(),
                error
            )
        })
    }
}

impl Drop for BackupSession {
    fn drop(&mut self) {
        if let Some(tempdir) = self.tempdir.take() {
            let backup_path = tempdir.path().to_path_buf();
            let _ = tempdir.into_path();

            let stderr = io::stderr();
            let mut lock = stderr.lock();
            let _ = writeln!(
                lock,
                "stagecraft-rs: unfinished backup preserved at {}",
                backup_path.display()
            );
        }
    }
}

fn restore_file(file: &FileBackup) -> std::result::Result<(), String> {
    let bytes = fs::read(&file.backup_path).map_err(|error| {
        format!(
            "failed to read backup for '{}' from {}: {}",
            file.relative_display,
            file.backup_path.display(),
            error
        )
    })?;

    if let Some(parent) = file.workspace_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "failed to recreate parent directory {} for '{}': {}",
                    parent.display(),
                    file.relative_display,
                    error
                )
            })?;
        }
    }

    match fs::symlink_metadata(&file.workspace_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                fs::remove_file(&file.workspace_path).map_err(|error| {
                    format!(
                        "failed to remove replacement symlink for '{}' at {}: {}",
                        file.relative_display,
                        file.workspace_path.display(),
                        error
                    )
                })?;
            } else if !metadata.is_file() {
                return Err(format!(
                    "target '{}' at {} is no longer a regular file; refusing to replace it",
                    file.relative_display,
                    file.workspace_path.display()
                ));
            } else {
                let mut permissions = metadata.permissions();
                permissions.set_readonly(false);
                fs::set_permissions(&file.workspace_path, permissions).map_err(|error| {
                    format!(
                        "failed to make target '{}' writable at {}: {}",
                        file.relative_display,
                        file.workspace_path.display(),
                        error
                    )
                })?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "failed to inspect target '{}' at {} before restoring it: {}",
                file.relative_display,
                file.workspace_path.display(),
                error
            ));
        }
    }

    fs::write(&file.workspace_path, bytes).map_err(|error| {
        format!(
            "failed to restore target '{}' at {}: {}",
            file.relative_display,
            file.workspace_path.display(),
            error
        )
    })?;

    fs::set_permissions(&file.workspace_path, file.permissions.clone()).map_err(|error| {
        format!(
            "failed to restore permissions for '{}' at {}: {}",
            file.relative_display,
            file.workspace_path.display(),
            error
        )
    })?;

    Ok(())
}

fn write_index_atomically(
    index_path: &Path,
    bytes: &[u8],
    permissions: &fs::Permissions,
) -> io::Result<()> {
    let parent = index_path.parent().unwrap_or_else(|| Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };

    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    fs::set_permissions(temp.path(), permissions.clone())?;
    temp.persist(index_path).map_err(|error| error.error)?;
    Ok(())
}

fn git_io_error(message: impl Into<String>, error: io::Error) -> StagecraftError {
    StagecraftError::git(message).with_source(error)
}

fn task_io_error(message: impl Into<String>, error: io::Error) -> StagecraftError {
    StagecraftError::task(message).with_source(error)
}
