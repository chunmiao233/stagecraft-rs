//! Construction and execution of configured commands.
//!
//! Command strings are split on whitespace and are never interpreted by a
//! shell. Quoting does not group arguments. Matched Git paths are appended as
//! individual OS arguments while preserving raw bytes where the platform allows.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::{Command as ProcessCommand, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::debug::DebugLog;
use crate::error::{Result, StagecraftError};
use crate::path_bytes::{path_bytes_to_arg, GitPath};

/// One parsed command consisting of a program and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    argv: Vec<OsString>,
}

/// Short aliases for callers that refer to a configured command directly.
pub type Command = CommandSpec;
pub type ParsedCommand = CommandSpec;
pub type CommandLine = CommandSpec;

impl CommandSpec {
    /// Parses a command string by splitting on whitespace without shell rules.
    ///
    /// Quotes, pipes, redirections, variables, and escape sequences have no
    /// special meaning and remain literal characters in the resulting argv.
    pub fn parse(command_line: &str) -> Result<Self> {
        let argv: Vec<OsString> = command_line
            .split_whitespace()
            .map(|token| OsString::from(token))
            .collect();
        Self::validate(argv)
    }

    /// Builds a command from an explicit argv sequence.
    pub fn from_argv<I, S>(argv: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let argv: Vec<OsString> = argv.into_iter().map(Into::into).collect();
        Self::validate(argv)
    }

    fn validate(argv: Vec<OsString>) -> Result<Self> {
        if argv.is_empty() {
            return Err(StagecraftError::config("command must not be empty"));
        }
        if argv[0].is_empty() {
            return Err(StagecraftError::config("command program must not be empty"));
        }
        Ok(Self { argv })
    }

    /// Returns the program name or path.
    pub fn program(&self) -> &OsStr {
        self.argv[0].as_os_str()
    }

    /// Returns the configured arguments without the matched file paths.
    pub fn args(&self) -> &[OsString] {
        &self.argv[1..]
    }

    /// Returns the complete configured argv.
    pub fn argv(&self) -> &[OsString] {
        &self.argv
    }

    /// Consumes the command and returns its argv.
    pub fn into_argv(self) -> Vec<OsString> {
        self.argv
    }

    /// Creates argv with each matched path appended as a separate argument.
    pub fn argv_with_paths<P>(&self, paths: &[P]) -> Result<Vec<OsString>>
    where
        P: AsRef<[u8]>,
    {
        let mut argv = self.argv.clone();
        append_path_arguments(&mut argv, paths)?;
        Ok(argv)
    }

    /// Builds a child-process description with inherited stdio and environment.
    pub fn build_process<P>(&self, cwd: &Path, paths: &[P]) -> Result<ProcessCommand>
    where
        P: AsRef<[u8]>,
    {
        crate::command::build_process(self, cwd, paths)
    }

    /// Executes this command, appending all matched paths as arguments.
    pub fn run<P>(&self, cwd: &Path, paths: &[P], debug: DebugLog) -> Result<Duration>
    where
        P: AsRef<[u8]>,
    {
        run_command(self, cwd, paths, debug)
    }
}

/// Splits a command string according to the SPEC whitespace-only rule.
pub fn split_command_line(command_line: &str) -> Result<Vec<String>> {
    let tokens: Vec<String> = command_line
        .split_whitespace()
        .map(|token| token.to_owned())
        .collect();
    if tokens.is_empty() {
        return Err(StagecraftError::config("command must not be empty"));
    }
    Ok(tokens)
}

/// Alias for [`split_command_line`].
pub fn split_command(command_line: &str) -> Result<Vec<String>> {
    split_command_line(command_line)
}

/// Parses a command line into a [`CommandSpec`].
pub fn parse_command(command_line: &str) -> Result<CommandSpec> {
    CommandSpec::parse(command_line)
}

/// Alias for [`parse_command`].
pub fn parse_command_line(command_line: &str) -> Result<CommandSpec> {
    CommandSpec::parse(command_line)
}

/// Appends raw Git paths as individual process arguments.
///
/// On Unix the original bytes are preserved. On Windows paths that cannot be
/// represented as process arguments produce an error before any process starts.
pub fn append_path_arguments<P>(argv: &mut Vec<OsString>, paths: &[P]) -> Result<()>
where
    P: AsRef<[u8]>,
{
    for path in paths {
        let arg = path_bytes_to_arg(path.as_ref())
            .map_err(|error| error.with_context("failed to append matched path argument"))?;
        argv.push(arg);
    }
    Ok(())
}

/// Appends [`GitPath`] values as individual process arguments.
pub fn append_git_path_arguments(argv: &mut Vec<OsString>, paths: &[GitPath]) -> Result<()> {
    append_path_arguments(argv, paths)
}

/// Alias for [`append_git_path_arguments`].
pub fn append_git_paths(argv: &mut Vec<OsString>, paths: &[GitPath]) -> Result<()> {
    append_git_path_arguments(argv, paths)
}

fn is_path_like(path: &Path) -> bool {
    let mut components = path.components();
    match components.next() {
        Some(Component::CurDir) | Some(Component::ParentDir) => true,
        Some(Component::Normal(_)) => components.next().is_some(),
        _ => false,
    }
}

fn resolve_program_path(program: &OsStr, cwd: &Path) -> OsString {
    let path = Path::new(program);
    if path.is_relative() && is_path_like(path) {
        cwd.join(path).into_os_string()
    } else {
        program.to_os_string()
    }
}

fn resolve_first_arg(mut argv: Vec<OsString>, cwd: &Path) -> Vec<OsString> {
    if let Some(program) = argv.first_mut() {
        *program = resolve_program_path(program.as_os_str(), cwd);
    }
    argv
}

/// Builds a child-process description from a parsed command and matched paths.
pub fn build_process<P>(command: &CommandSpec, cwd: &Path, paths: &[P]) -> Result<ProcessCommand>
where
    P: AsRef<[u8]>,
{
    let argv = command.argv_with_paths(paths)?;
    let prepared = resolve_first_arg(argv, cwd);
    process_from_prepared_argv(&prepared, cwd)
}

/// Builds a child-process description from an explicit argv sequence.
pub fn build_process_from_argv(argv: &[OsString], cwd: &Path) -> Result<ProcessCommand> {
    let prepared = resolve_first_arg(argv.to_vec(), cwd);
    process_from_prepared_argv(&prepared, cwd)
}

fn process_from_prepared_argv(argv: &[OsString], cwd: &Path) -> Result<ProcessCommand> {
    if argv.is_empty() {
        return Err(StagecraftError::config("command argv must not be empty"));
    }
    if argv[0].is_empty() {
        return Err(StagecraftError::config("command program must not be empty"));
    }

    let mut process = ProcessCommand::new(argv[0].as_os_str());
    process.args(argv[1..].iter().map(|arg| arg.as_os_str()));
    process.current_dir(cwd);
    process.stdin(Stdio::inherit());
    process.stdout(Stdio::inherit());
    process.stderr(Stdio::inherit());

    // The environment is inherited by default. In particular, GIT_INDEX_FILE
    // is neither changed nor removed.
    Ok(process)
}

/// Executes one command and returns its elapsed wall-clock duration.
pub fn run_command<P>(
    command: &CommandSpec,
    cwd: &Path,
    paths: &[P],
    debug: DebugLog,
) -> Result<Duration>
where
    P: AsRef<[u8]>,
{
    let argv = command.argv_with_paths(paths)?;
    let prepared = resolve_first_arg(argv, cwd);
    run_prepared_argv(&prepared, cwd, debug)
}

/// Parses and executes one command line.
pub fn run_command_line<P>(
    command_line: &str,
    cwd: &Path,
    paths: &[P],
    debug: DebugLog,
) -> Result<Duration>
where
    P: AsRef<[u8]>,
{
    let command = CommandSpec::parse(command_line)?;
    run_command(&command, cwd, paths, debug)
}

/// Alias for [`run_command`].
pub fn execute_command<P>(
    command: &CommandSpec,
    cwd: &Path,
    paths: &[P],
    debug: DebugLog,
) -> Result<Duration>
where
    P: AsRef<[u8]>,
{
    run_command(command, cwd, paths, debug)
}

fn run_prepared_argv(argv: &[OsString], cwd: &Path, debug: DebugLog) -> Result<Duration> {
    let mut process = process_from_prepared_argv(argv, cwd)?;

    debug.command(argv.iter().map(|arg| arg.as_os_str()));
    let started = Instant::now();

    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => {
            let elapsed = started.elapsed();
            debug.elapsed("command failed to start", elapsed);
            let message = format!("failed to start command {}", render_argv(argv));
            let error = StagecraftError::task(message).with_source(error);
            return Err(error);
        }
    };

    let wait_result = child.wait();
    let elapsed = started.elapsed();

    match wait_result {
        Ok(status) => {
            debug.command_finished(argv.iter().map(|arg| arg.as_os_str()), elapsed);
            if status.success() {
                Ok(elapsed)
            } else {
                Err(StagecraftError::task(format!(
                    "command {} failed: {}",
                    render_argv(argv),
                    describe_status_failure(status)
                )))
            }
        }
        Err(error) => {
            debug.elapsed("command wait failed", elapsed);
            let message = format!("failed to wait for command {}", render_argv(argv));
            let error = StagecraftError::task(message).with_source(error);
            Err(error)
        }
    }
}

/// Executes command strings serially, stopping at the first failure.
///
/// All command strings are parsed before any process is started so malformed
/// commands cannot leave earlier commands partially executed.
pub fn run_serial_commands<P, S>(
    command_lines: &[S],
    cwd: &Path,
    paths: &[P],
    debug: DebugLog,
) -> Result<Vec<Duration>>
where
    P: AsRef<[u8]>,
    S: AsRef<str>,
{
    let commands = command_lines
        .iter()
        .map(|line| CommandSpec::parse(line.as_ref()))
        .collect::<Result<Vec<_>>>()?;

    let mut durations = Vec::with_capacity(commands.len());
    for command in &commands {
        durations.push(run_command(command, cwd, paths, debug)?);
    }
    Ok(durations)
}

fn describe_status_failure(status: ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        if let Some(signal) = status.signal() {
            return format!("was terminated by signal {signal}");
        }
    }

    if let Some(code) = status.code() {
        format!("exited with status {code}")
    } else {
        "terminated abnormally".to_owned()
    }
}

fn render_argv(argv: &[OsString]) -> String {
    let rendered: Vec<String> = argv
        .iter()
        .map(|arg| {
            let text = arg.to_string_lossy();
            format!("{:?}", text.as_ref())
        })
        .collect();
    format!("[{}]", rendered.join(", "))
}

/// Convenience executor binding a working directory and debug logger.
#[derive(Clone, Debug)]
pub struct CommandExecutor {
    cwd: PathBuf,
    debug: DebugLog,
}

impl CommandExecutor {
    /// Creates an executor for commands run in `cwd`.
    pub fn new(cwd: impl Into<PathBuf>, debug: DebugLog) -> Self {
        Self {
            cwd: cwd.into(),
            debug,
        }
    }

    /// Returns the working directory used for child processes.
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// Returns the debug logger used by this executor.
    pub fn debug(&self) -> DebugLog {
        self.debug
    }

    /// Builds a child-process description for a parsed command.
    pub fn build_process<P>(&self, command: &CommandSpec, paths: &[P]) -> Result<ProcessCommand>
    where
        P: AsRef<[u8]>,
    {
        crate::command::build_process(command, &self.cwd, paths)
    }

    /// Runs one parsed command.
    pub fn run<P>(&self, command: &CommandSpec, paths: &[P]) -> Result<Duration>
    where
        P: AsRef<[u8]>,
    {
        run_command(command, &self.cwd, paths, self.debug)
    }

    /// Parses and runs one command line.
    pub fn run_line<P>(&self, command_line: &str, paths: &[P]) -> Result<Duration>
    where
        P: AsRef<[u8]>,
    {
        run_command_line(command_line, &self.cwd, paths, self.debug)
    }

    /// Parses all command lines, then runs them serially until a failure.
    pub fn run_serial<P, S>(&self, command_lines: &[S], paths: &[P]) -> Result<Vec<Duration>>
    where
        P: AsRef<[u8]>,
        S: AsRef<str>,
    {
        run_serial_commands(command_lines, &self.cwd, paths, self.debug)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    #[test]
    fn splits_on_whitespace_without_quote_grouping() {
        let tokens = split_command_line("  tool \"a b\" | cat  ").unwrap();
        assert_eq!(
            tokens,
            vec![
                "tool".to_owned(),
                "\"a".to_owned(),
                "b\"".to_owned(),
                "|".to_owned(),
                "cat".to_owned(),
            ]
        );
    }

    #[test]
    fn empty_command_is_configuration_error() {
        let error = CommandSpec::parse(" \t\n").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Config);
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn appends_paths_as_separate_arguments() {
        let command = CommandSpec::parse("tool --fix").unwrap();
        let paths: [&[u8]; 2] = [b"src/a.rs", b"dir/with space.txt"];
        let argv = command.argv_with_paths(&paths).unwrap();

        assert_eq!(argv.len(), 4);
        assert_eq!(argv[0], OsString::from("tool"));
        assert_eq!(argv[1], OsString::from("--fix"));
        assert_eq!(argv[2], OsString::from("src/a.rs"));
        assert_eq!(argv[3], OsString::from("dir/with space.txt"));
    }

    #[test]
    fn resolves_relative_command_path_against_working_directory() {
        let cwd = std::env::temp_dir();
        let command = CommandSpec::parse("./scripts/check --fix").unwrap();
        let process = command.build_process(&cwd, &[] as &[GitPath]).unwrap();
        let program = Path::new(process.get_program());

        assert!(program.starts_with(&cwd));
        assert_eq!(program.file_name(), Some(OsStr::new("check")));
    }

    #[test]
    fn keeps_bare_program_for_path_lookup() {
        let cwd = std::env::temp_dir();
        let command = CommandSpec::parse("tool --fix").unwrap();
        let process = command.build_process(&cwd, &[] as &[GitPath]).unwrap();

        assert_eq!(process.get_program(), OsStr::new("tool"));
    }

    #[cfg(unix)]
    #[test]
    fn unix_preserves_non_utf8_path_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let command = CommandSpec::parse("tool").unwrap();
        let raw: &[u8] = b"dir/\xff.txt";
        let paths = [raw];
        let argv = command.argv_with_paths(&paths).unwrap();

        assert_eq!(argv[1].as_os_str().as_bytes(), raw);
    }

    #[cfg(windows)]
    #[test]
    fn windows_rejects_non_utf8_path_bytes() {
        let command = CommandSpec::parse("tool").unwrap();
        let paths: [&[u8]; 1] = [b"dir/\xff.txt"];
        let error = command.argv_with_paths(&paths).unwrap_err();

        assert_eq!(error.exit_code(), 1);
    }
}
