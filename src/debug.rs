//! Debug logging for stagecraft-rs.
//!
//! All output is written to stderr only when debug mode is enabled. This module
//! never reads or prints environment variable values.

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

const PREFIX: &str = "stagecraft-rs[debug]";

/// A small, copyable debug logger.
#[derive(Debug, Clone, Copy, Default)]
pub struct DebugLog {
    enabled: bool,
}

impl DebugLog {
    /// Creates a logger controlled by the `--debug` flag.
    pub const fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    /// Returns whether debug logging is enabled.
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Logs the configuration source that was selected.
    pub fn config_source<P>(&self, path: P)
    where
        P: AsRef<Path>,
    {
        if !self.enabled {
            return;
        }

        let path = path.as_ref().to_string_lossy();
        self.line(format_args!("config source: {:?}", path.as_ref()));
    }

    /// Logs the files matched for one glob pattern.
    pub fn matched_files<I, P>(&self, glob: &str, files: I)
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        if !self.enabled {
            return;
        }

        let rendered: Vec<String> = files
            .into_iter()
            .map(|path| {
                let path = path.as_ref().to_string_lossy();
                format!("{:?}", path.as_ref())
            })
            .collect();

        self.line(format_args!(
            "glob {:?} matched {} file(s): [{}]",
            glob,
            rendered.len(),
            rendered.join(", ")
        ));
    }

    /// Logs a command before it is started.
    pub fn command<I, S>(&self, argv: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        if !self.enabled {
            return;
        }

        let argv = format_argv(argv);
        self.line(format_args!("command: {}", argv));
    }

    /// Logs a command after it has finished together with its elapsed time.
    pub fn command_finished<I, S>(&self, argv: I, elapsed: Duration)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        if !self.enabled {
            return;
        }

        let argv = format_argv(argv);
        self.line(format_args!(
            "command finished in {}: {}",
            format_duration(elapsed),
            argv
        ));
    }

    /// Logs a named elapsed duration, for example a glob group or the whole run.
    pub fn elapsed(&self, label: &str, elapsed: Duration) {
        if !self.enabled {
            return;
        }

        self.line(format_args!("{}: {}", label, format_duration(elapsed)));
    }

    fn line(&self, args: fmt::Arguments<'_>) {
        if !self.enabled {
            return;
        }

        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "{} {}", PREFIX, args);
    }
}

fn format_argv<I, S>(argv: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let rendered: Vec<String> = argv
        .into_iter()
        .map(|arg| {
            let arg = arg.as_ref().to_string_lossy();
            format!("{:?}", arg.as_ref())
        })
        .collect();

    format!("[{}]", rendered.join(", "))
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs_f64();

    if duration.as_secs() > 0 {
        format!("{:.3}s", seconds)
    } else if duration.as_millis() > 0 {
        format!("{:.3}ms", seconds * 1_000.0)
    } else {
        format!("{:.3}us", seconds * 1_000_000.0)
    }
}
