use std::env;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;

use crate::backup::BackupSession;
use crate::cli::Cli;
use crate::command::{run_command, CommandSpec};
use crate::config::{self, LoadedConfig};
use crate::debug::DebugLog;
use crate::error::{Result, StagecraftError};
use crate::git::GitRepository;
use crate::path_bytes::{sort_paths, GitPath};

const ROLLBACK_BOUNDARY: &str = "restored target files and the Git index to their pre-run snapshots; changes to non-target files and other repository paths were not reverted";

struct GroupPlan {
    pattern: String,
    commands: Vec<CommandSpec>,
    paths: Vec<GitPath>,
}

/// Runs stagecraft-rs using the parsed command-line options.
pub fn run(cli: Cli) -> Result<()> {
    let debug = DebugLog::new(cli.debug);
    let started = Instant::now();
    let result = run_inner(cli, debug);
    debug.elapsed("total run", started.elapsed());
    result
}

/// Alias for [`run`].
pub fn run_cli(cli: Cli) -> Result<()> {
    run(cli)
}

/// Alias for [`run`].
pub fn execute(cli: Cli) -> Result<()> {
    run(cli)
}

/// Runs stagecraft-rs from borrowed command-line options.
pub fn run_from_cli(cli: &Cli) -> Result<()> {
    run(cli.clone())
}

fn run_inner(cli: Cli, debug: DebugLog) -> Result<()> {
    let start_dir = match cli.cwd.as_ref() {
        Some(path) => path.clone(),
        None => env::current_dir().map_err(|error| {
            StagecraftError::git("failed to determine the current working directory")
                .with_source(error)
        })?,
    };

    let explicit_config = match cli.config.as_deref() {
        Some(path) => Some(config::load_explicit_config(path)?),
        None => None,
    };

    let repository = GitRepository::discover(&start_dir)?;
    let loaded = match explicit_config {
        Some(loaded) => loaded,
        None => config::discover_config(&start_dir, repository.root())?,
    };

    log_config_source(&debug, &loaded);
    repository.ensure_no_unmerged()?;

    if loaded.groups().is_empty() {
        return Ok(());
    }

    let concurrent = loaded.concurrent();
    let staged_paths = repository.staged_acmr_paths()?;
    let mut plans = Vec::with_capacity(loaded.groups().len());
    let mut targets: Vec<GitPath> = Vec::new();

    for group in loaded.groups() {
        let mut matched = Vec::new();
        for staged_path in &staged_paths {
            if group.matches(staged_path)? {
                matched.push(staged_path.clone());
            }
        }
        sort_paths(&mut matched);
        targets.extend(matched.iter().cloned());

        let mut commands = Vec::with_capacity(group.commands().len());
        for command_line in group.commands() {
            commands.push(CommandSpec::parse(command_line)?);
        }

        let plan = GroupPlan {
            pattern: group.pattern().to_owned(),
            commands,
            paths: matched,
        };
        log_group_matches(&debug, &plan)?;
        plans.push(plan);
    }

    sort_paths(&mut targets);
    targets.dedup();

    if targets.is_empty() {
        return Ok(());
    }

    for target in &targets {
        let _ = repository.worktree_path(target)?;
    }

    repository.ensure_no_partial_staging(&targets)?;

    let backup = BackupSession::create(repository.index_path(), repository.root(), &targets)?;

    match execute_plans(plans, repository.root(), concurrent, debug) {
        Ok(()) => finalize_success(&repository, backup, &targets),
        Err(error) => Err(rollback_after_command_failure(backup, error)),
    }
}

fn log_config_source(debug: &DebugLog, loaded: &LoadedConfig) {
    if let Some(source) = loaded.source() {
        debug.config_source(source.path());
    } else {
        debug.config_source(Path::new("<none>"));
    }
}

fn log_group_matches(debug: &DebugLog, plan: &GroupPlan) -> Result<()> {
    if !debug.enabled() {
        return Ok(());
    }

    let mut paths = Vec::with_capacity(plan.paths.len());
    for path in &plan.paths {
        paths.push(path.to_path_buf()?);
    }

    debug.matched_files(&plan.pattern, paths.iter().map(|path| path.as_path()));
    Ok(())
}

fn execute_plans(
    plans: Vec<GroupPlan>,
    cwd: &Path,
    concurrent: bool,
    debug: DebugLog,
) -> Result<()> {
    let mut active = Vec::new();
    for plan in plans {
        if !plan.paths.is_empty() && !plan.commands.is_empty() {
            active.push(plan);
        }
    }

    if active.is_empty() {
        return Ok(());
    }

    if !concurrent || active.len() == 1 {
        let cancelled = AtomicBool::new(false);
        for plan in &active {
            run_group(plan, cwd, debug, &cancelled)?;
        }
        return Ok(());
    }

    execute_concurrent(active, cwd, debug)
}

fn execute_concurrent(plans: Vec<GroupPlan>, cwd: &Path, debug: DebugLog) -> Result<()> {
    let cancelled = std::sync::Arc::new(AtomicBool::new(false));
    let root = cwd.to_path_buf();
    let mut handles = Vec::with_capacity(plans.len());
    let mut spawn_error: Option<StagecraftError> = None;

    for plan in plans {
        let pattern = plan.pattern.clone();
        let cancel = std::sync::Arc::clone(&cancelled);
        let dir = root.clone();

        let spawn_result = thread::Builder::new()
            .name("stagecraft-glob".to_owned())
            .spawn(move || run_group(&plan, &dir, debug, &cancel));

        match spawn_result {
            Ok(handle) => handles.push(handle),
            Err(error) => {
                cancelled.store(true, Ordering::SeqCst);
                let message = format!("failed to start worker thread for glob group {pattern:?}");
                spawn_error = Some(StagecraftError::task(message).with_source(error));
                break;
            }
        }
    }

    let mut first_error = spawn_error;
    for handle in handles {
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            Err(_) => {
                cancelled.store(true, Ordering::SeqCst);
                if first_error.is_none() {
                    first_error = Some(StagecraftError::task("glob group worker panicked"));
                }
            }
        }
    }

    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn run_group(plan: &GroupPlan, cwd: &Path, debug: DebugLog, cancel: &AtomicBool) -> Result<()> {
    let started = Instant::now();
    let mut outcome = Ok(());

    for command in &plan.commands {
        if cancel.load(Ordering::SeqCst) {
            break;
        }

        if let Err(error) = run_command(command, cwd, &plan.paths, debug) {
            cancel.store(true, Ordering::SeqCst);
            let context = format!("glob group {:?} failed", plan.pattern);
            outcome = Err(error.with_context(context));
            break;
        }
    }

    let label = format!("glob group {:?}", plan.pattern);
    debug.elapsed(&label, started.elapsed());
    outcome
}

fn finalize_success(
    repository: &GitRepository,
    backup: BackupSession,
    targets: &[GitPath],
) -> Result<()> {
    let backup = backup.prepare_for_staging()?;

    let changed = match repository.changed_paths_among(targets) {
        Ok(changed) => changed,
        Err(error) => return Err(rollback_after_command_failure(backup, error)),
    };

    if let Err(error) = repository.stage_paths(&changed) {
        return Err(rollback_after_command_failure(backup, error));
    }

    backup.complete_success()
}

fn rollback_after_command_failure(
    backup: BackupSession,
    original: StagecraftError,
) -> StagecraftError {
    match backup.rollback() {
        Ok(()) => original.with_context(ROLLBACK_BOUNDARY),
        Err(rollback_error) => {
            let message = format!(
                "task failed: {original}; rollback failed: {rollback_error}; {ROLLBACK_BOUNDARY}"
            );
            StagecraftError::task(message)
        }
    }
}
