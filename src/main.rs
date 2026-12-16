mod backup;
mod cli;
mod command;
mod config;
mod debug;
mod error;
mod git;
mod glob;
mod path_bytes;
mod runner;

use std::process;

fn main() {
    let cli = match cli::parse() {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!("{}: {}", cli::BIN_NAME, error);
            process::exit(error.exit_code());
        }
    };

    if let Err(error) = runner::run(cli) {
        eprintln!("{}: {}", cli::BIN_NAME, error);
        process::exit(error.exit_code());
    }
}
