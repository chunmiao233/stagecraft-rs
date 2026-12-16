mod common;

use common::TestRepo;

const PROBE_SOURCE: &str = r###"
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process;

fn fail(message: &str) -> ! {
    eprintln!("probe: {}", message);
    process::exit(64);
}

fn ensure_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| fail(&format!("create directory {}: {}", parent.display(), error)));
        }
    }
}

fn log_event(log: Option<&Path>, label: &str, tag: &str) {
    if let Some(path) = log {
        ensure_parent(path);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap_or_else(|error| fail(&format!("open log {}: {}", path.display(), error)));
        writeln!(file, "{} {}", label, tag)
            .unwrap_or_else(|error| fail(&format!("write log {}: {}", path.display(), error)));
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn main() {
    let raw: Vec<OsString> = env::args_os().skip(1).collect();
    let mut log: Option<PathBuf> = None;
    let mut tag = String::from("probe");
    let mut require: Option<Vec<u8>> = None;
    let mut append: Option<Vec<u8>> = None;
    let mut create: Option<PathBuf> = None;
    let mut exit_code: i32 = 0;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut index = 0usize;

    while index < raw.len() {
        let token = raw[index].to_string_lossy().into_owned();
        if token == "--" {
            index += 1;
            while index < raw.len() {
                files.push(PathBuf::from(raw[index].clone()));
                index += 1;
            }
            break;
        }
        if !token.starts_with("--") {
            while index < raw.len() {
                files.push(PathBuf::from(raw[index].clone()));
                index += 1;
            }
            break;
        }

        index += 1;
        if index >= raw.len() {
            fail(&format!("missing value for {}", token));
        }
        let value = raw[index].clone();
        index += 1;

        match token.as_str() {
            "--log" => log = Some(PathBuf::from(value)),
            "--tag" => tag = value.to_string_lossy().into_owned(),
            "--require" => require = Some(value.to_string_lossy().as_bytes().to_vec()),
            "--append" => append = Some(value.to_string_lossy().as_bytes().to_vec()),
            "--create" => create = Some(PathBuf::from(value)),
            "--exit" => {
                exit_code = value
                    .to_string_lossy()
                    .parse::<i32>()
                    .unwrap_or_else(|_| fail("invalid --exit value"));
            }
            other => fail(&format!("unknown option {}", other)),
        }
    }

    log_event(log.as_deref(), "START", &tag);

    if let Some(token) = require.as_ref() {
        for file in &files {
            let contents = fs::read(file)
                .unwrap_or_else(|error| fail(&format!("read {}: {}", file.display(), error)));
            if !contains(&contents, token) {
                eprintln!(
                    "probe: {} does not contain required token {}",
                    file.display(),
                    String::from_utf8_lossy(token)
                );
                process::exit(42);
            }
        }
    }

    if let Some(path) = create.as_ref() {
        ensure_parent(path);
        fs::write(path, b"created\n")
            .unwrap_or_else(|error| fail(&format!("create {}: {}", path.display(), error)));
    }

    if let Some(token) = append.as_ref() {
        for file in &files {
            ensure_parent(file);
            let mut handle = OpenOptions::new()
                .create(true)
                .append(true)
                .open(file)
                .unwrap_or_else(|error| fail(&format!("open {}: {}", file.display(), error)));
            handle
                .write_all(token)
                .unwrap_or_else(|error| fail(&format!("append {}: {}", file.display(), error)));
        }
    }

    log_event(log.as_deref(), "END", &tag);
    process::exit(exit_code);
}
"###;

fn write_config(repo: &TestRepo, commands: &[String]) {
    let command_values: Vec<serde_json::Value> = commands
        .iter()
        .cloned()
        .map(serde_json::Value::String)
        .collect();
    let mut root = serde_json::Map::new();
    root.insert("*.txt".to_owned(), serde_json::Value::Array(command_values));
    let config = serde_json::Value::Object(root);
    let serialized = serde_json::to_string_pretty(&config).expect("serialize config");
    repo.write_text(".lintstagedrc.json", &serialized);
}

#[test]
fn string_array_runs_in_order_and_later_command_observes_earlier_result() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("order_probe", PROBE_SOURCE);
    let log = repo.scratch_relative("order.log");
    let marker = repo.scratch_relative("third.marker");

    let commands = vec![
        probe.command_with(&["--tag", "first", "--log", log.as_str(), "--append", "FIRST"]),
        probe.command_with(&[
            "--tag",
            "second",
            "--log",
            log.as_str(),
            "--require",
            "FIRST",
            "--append",
            "SECOND",
        ]),
        probe.command_with(&[
            "--tag",
            "third",
            "--log",
            log.as_str(),
            "--create",
            marker.as_str(),
        ]),
    ];
    write_config(&repo, &commands);

    repo.write_text("note.txt", "seed\n");
    repo.git_add_all();
    repo.commit_staged("initial");
    repo.write_text("note.txt", "staged\n");
    repo.git_add_paths(&["note.txt"]);

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft command array run");

    assert_eq!(repo.read_text("note.txt"), "staged\nFIRSTSECOND");
    assert_eq!(
        repo.staged_content("note.txt"),
        Some(b"staged\nFIRSTSECOND".to_vec())
    );
    assert!(repo.exists(marker.as_str()));

    let log_text = repo.read_text(log.as_str());
    let lines: Vec<&str> = log_text.lines().collect();
    assert_eq!(
        lines,
        vec![
            "START first",
            "END first",
            "START second",
            "END second",
            "START third",
            "END third",
        ]
    );
}

#[test]
fn nonzero_command_stops_later_commands_and_restores_target_and_index() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("rollback_probe", PROBE_SOURCE);
    let log = repo.scratch_relative("rollback.log");
    let marker = repo.scratch_relative("third.marker");

    let commands = vec![
        probe.command_with(&[
            "--tag",
            "first",
            "--log",
            log.as_str(),
            "--append",
            "MUTATED_ONE",
        ]),
        probe.command_with(&[
            "--tag",
            "second",
            "--log",
            log.as_str(),
            "--append",
            "MUTATED_TWO",
            "--exit",
            "7",
        ]),
        probe.command_with(&[
            "--tag",
            "third",
            "--log",
            log.as_str(),
            "--create",
            marker.as_str(),
        ]),
    ];
    write_config(&repo, &commands);

    repo.write_text("note.txt", "seed\n");
    repo.git_add_all();
    repo.commit_staged("initial");
    repo.write_text("note.txt", "original\n");
    repo.git_add_paths(&["note.txt"]);

    let before = repo.snapshot_with_files(&["note.txt"]);
    let output = repo.run_stagecraft(&[]);
    output.assert_failure("stagecraft command failure");
    output.assert_code(1, "stagecraft command failure");

    let after = repo.snapshot_with_files(&["note.txt"]);
    assert_eq!(
        after, before,
        "failed run must restore worktree and index snapshot"
    );
    assert_eq!(repo.read_text("note.txt"), "original\n");
    assert_eq!(
        repo.staged_content("note.txt"),
        Some(b"original\n".to_vec())
    );
    assert!(
        !repo.exists(marker.as_str()),
        "third command must not run after failure"
    );

    let log_text = repo.read_text(log.as_str());
    let lines: Vec<&str> = log_text.lines().collect();
    assert_eq!(
        lines,
        vec!["START first", "END first", "START second", "END second"]
    );
    assert!(!log_text.contains("third"));
}
