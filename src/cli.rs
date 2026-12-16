use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;

use clap::error::ErrorKind as ClapErrorKind;
use clap::{Arg, ArgAction, Command};

use crate::error::{Result, StagecraftError};

/// Binary name shown in help, version, and usage output.
pub const BIN_NAME: &str = "stagecraft-rs";

/// Parsed command-line options for a normal run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cli {
    /// Read only the configuration file at this path.
    pub config: Option<PathBuf>,
    /// Start Git-root and configuration discovery from this directory.
    pub cwd: Option<PathBuf>,
    /// Write configuration, matching, command, and timing details to stderr.
    pub debug: bool,
}

/// Result of parsing without terminating the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseOutcome {
    /// Options for executing tasks.
    Run(Cli),
    /// Help text that should be printed to stdout with exit code 0.
    Help(String),
    /// Version text that should be printed to stdout with exit code 0.
    Version(String),
}

/// Builds the clap command definition.
pub fn build_command() -> Command {
    Command::new(BIN_NAME)
        .version(env!("CARGO_PKG_VERSION"))
        .about("Run configured commands on staged Git files")
        .disable_help_flag(true)
        .disable_version_flag(true)
        .arg(
            Arg::new("config")
                .long("config")
                .value_name("PATH")
                .help("Read only the specified configuration file")
                .action(ArgAction::Set)
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("cwd")
                .long("cwd")
                .value_name("PATH")
                .help("Start Git root and configuration discovery from PATH")
                .action(ArgAction::Set)
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("debug")
                .long("debug")
                .help("Write configuration, matching, command, and timing details to stderr")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("help")
                .long("help")
                .help("Print help")
                .action(ArgAction::Help),
        )
        .arg(
            Arg::new("version")
                .long("version")
                .help("Print version")
                .action(ArgAction::Version),
        )
}

/// Parses arguments without terminating the process for help, version, or errors.
pub fn try_parse_from<I, T>(args: I) -> Result<ParseOutcome>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let command = build_command();

    match command.try_get_matches_from(args) {
        Ok(matches) => {
            let cli = Cli {
                config: matches.get_one::<PathBuf>("config").cloned(),
                cwd: matches.get_one::<PathBuf>("cwd").cloned(),
                debug: matches.get_flag("debug"),
            };
            Ok(ParseOutcome::Run(cli))
        }
        Err(error) => match error.kind() {
            ClapErrorKind::DisplayHelp => Ok(ParseOutcome::Help(error.to_string())),
            ClapErrorKind::DisplayVersion => Ok(ParseOutcome::Version(error.to_string())),
            _ => Err(StagecraftError::usage(error.to_string())),
        },
    }
}

/// Parses the process arguments, printing help or version and exiting 0 when requested.
pub fn parse() -> Result<Cli> {
    parse_from(std::env::args_os())
}

/// Parses the supplied arguments (including argv[0]) with help/version exit handling.
pub fn parse_from<I, T>(args: I) -> Result<Cli>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    match try_parse_from(args)? {
        ParseOutcome::Run(cli) => Ok(cli),
        ParseOutcome::Help(text) | ParseOutcome::Version(text) => print_and_exit(&text),
    }
}

fn print_and_exit(text: &str) -> ! {
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
    std::process::exit(0);
}
