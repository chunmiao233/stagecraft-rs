mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::TestRepo;

const CONCURRENCY_PROBE_SOURCE: &str = r###"
use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn fail(message: &str) -> ! {
    eprintln!("concurrency-probe: {}", message);
    std::process::exit(3);
}

fn ensure_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).unwrap_or_else(|error| {
                fail(&format!(
                    "create directory {}: {}",
                    parent.display(),
                    error
                ))
            });
        }
    }
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn log_event(path: &Path, label: &str) {
    ensure_parent(path);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap_or_else(|error| fail(&format!("open log {}: {}", path.display(), error)));
    let line = format!("{} {} {}\n", label, std::process::id(), now_nanos());
    file.write_all(line.as_bytes())
        .unwrap_or_else(|error| fail(&format!("write log {}: {}", path.display(), error)));
}

fn wait_for_path(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if path.exists() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();

    let mut index = 0usize;
    let mut log_path: Option<PathBuf> = None;
    let mut sleep_ms: u64 = 0;
    let mut exit_code: i32 = 0;
    let mut append_bytes: Option<Vec<u8>> = None;
    let mut create_paths: Vec<PathBuf> = Vec::new();
    let mut wait_paths: Vec<PathBuf> = Vec::new();
    let mut wait_timeout_ms: u64 = 5000;
    let mut files: Vec<OsString> = Vec::new();

    while index < args.len() {
        let token = args[index].to_string_lossy().into_owned();
        if token == "--" {
            index += 1;
            files.extend(args[index..].iter().cloned());
            break;
        }
        if !token.starts_with("--") {
            files.extend(args[index..].iter().cloned());
            break;
        }

        match token.as_str() {
            "--log" => {
                index += 1;
                if index >= args.len() {
                    fail("--log needs a value");
                }
                log_path = Some(PathBuf::from(args[index].clone()));
            }
            "--sleep-ms" => {
                index += 1;
                if index >= args.len() {
                    fail("--sleep-ms needs a value");
                }
                sleep_ms = args[index]
                    .to_string_lossy()
                    .parse::<u64>()
                    .unwrap_or_else(|_| fail("invalid --sleep-ms value"));
            }
            "--exit" => {
                index += 1;
                if index >= args.len() {
                    fail("--exit needs a value");
                }
                exit_code = args[index]
                    .to_string_lossy()
                    .parse::<i32>()
                    .unwrap_or_else(|_| fail("invalid --exit value"));
            }
            "--append" => {
                index += 1;
                if index >= args.len() {
                    fail("--append needs a value");
                }
                append_bytes = Some(args[index].to_string_lossy().as_bytes().to_vec());
            }
            "--create" => {
                index += 1;
                if index >= args.len() {
                    fail("--create needs a value");
                }
                create_paths.push(PathBuf::from(args[index].clone()));
            }
            "--wait-for" => {
                index += 1;
                if index >= args.len() {
                    fail("--wait-for needs a value");
                }
                wait_paths.push(PathBuf::from(args[index].clone()));
            }
            "--wait-timeout-ms" => {
                index += 1;
                if index >= args.len() {
                    fail("--wait-timeout-ms needs a value");
                }
                wait_timeout_ms = args[index]
                    .to_string_lossy()
                    .parse::<u64>()
                    .unwrap_or_else(|_| fail("invalid --wait-timeout-ms value"));
            }
            other => fail(&format!("unknown option: {}", other)),
        }

        index += 1;
    }

    if let Some(path) = log_path.as_ref() {
        log_event(path, "START");
    }

    for path in &create_paths {
        ensure_parent(path);
        File::create(path)
            .unwrap_or_else(|error| fail(&format!("create marker {}: {}", path.display(), error)));
    }

    if !wait_paths.is_empty() {
        let timeout = Duration::from_millis(wait_timeout_ms);
        for path in &wait_paths {
            if !wait_for_path(path, timeout) {
                fail(&format!("timed out waiting for {}", path.display()));
            }
        }
    }

    if sleep_ms > 0 {
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }

    if let Some(bytes) = append_bytes.as_ref() {
        for file_name in &files {
            let path = Path::new(file_name.as_os_str());
            ensure_parent(path);
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap_or_else(|error| fail(&format!("open target {}: {}", path.display(), error)));
            file.write_all(bytes)
                .unwrap_or_else(|error| fail(&format!("append target: {}", error)));
        }
    }

    if let Some(path) = log_path.as_ref() {
        log_event(path, "END");
    }

    std::process::exit(exit_code);
}
"###;

#[derive(Debug)]
struct Event {
    label: String,
    nanos: u128,
}

fn read_events(repo: &TestRepo, relative: &str) -> Vec<Event> {
    let path = repo.path().join(relative);
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("read log {:?}: {}", path, error));
    let mut events = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let label = parts
            .next()
            .unwrap_or_else(|| panic!("missing label in log line {:?}", line));
        let _pid = parts
            .next()
            .unwrap_or_else(|| panic!("missing pid in log line {:?}", line));
        let nanos_text = parts
            .next()
            .unwrap_or_else(|| panic!("missing timestamp in log line {:?}", line));
        let nanos = nanos_text
            .parse::<u128>()
            .unwrap_or_else(|_| panic!("invalid timestamp {:?}", nanos_text));
        assert!(
            parts.next().is_none(),
            "extra fields in log line {:?}",
            line
        );
        events.push(Event {
            label: label.to_owned(),
            nanos,
        });
    }
    events
}

fn single_time(events: &[Event], label: &str) -> u128 {
    let found: Vec<&Event> = events
        .iter()
        .filter(|event| event.label.as_str() == label)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected one {} event in {:?}",
        label,
        events
    );
    found[0].nanos
}

fn interval(repo: &TestRepo, relative: &str) -> (u128, u128) {
    let events = read_events(repo, relative);
    let start = single_time(&events, "START");
    let end = single_time(&events, "END");
    assert!(
        end >= start,
        "END before START in {}: {:?}",
        relative,
        events
    );
    (start, end)
}

#[test]
fn concurrent_true_overlaps_glob_groups() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("concurrency_probe", CONCURRENCY_PROBE_SOURCE);
    let command = probe.command();

    repo.write_text("a.rs", "alpha\n");
    repo.write_text("b.rs", "beta\n");
    repo.git_add_paths(&["a.rs", "b.rs"]);

    let log_a = repo.scratch_relative("overlap_a.log");
    let log_b = repo.scratch_relative("overlap_b.log");
    let ready_a = repo.scratch_relative("ready_a");
    let ready_b = repo.scratch_relative("ready_b");

    let config = format!(
        r#"{{
  "a.rs": "{} --log {} --create {} --wait-for {} --wait-timeout-ms 5000 --sleep-ms 250",
  "b.rs": "{} --log {} --create {} --wait-for {} --wait-timeout-ms 5000 --sleep-ms 250",
  "concurrent": true
}}"#,
        command, log_a, ready_a, ready_b, command, log_b, ready_b, ready_a
    );
    repo.write_text(".lintstagedrc.json", &config);

    let output = repo.run_stagecraft(&[]);
    output.assert_success("concurrent true run");

    let (a_start, a_end) = interval(&repo, &log_a);
    let (b_start, b_end) = interval(&repo, &log_b);

    assert!(
        a_start < b_end && b_start < a_end,
        "glob group intervals did not overlap: A=({}, {}), B=({}, {})",
        a_start,
        a_end,
        b_start,
        b_end
    );
}

#[test]
fn concurrent_false_executes_in_config_key_order_without_overlap() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("concurrency_probe", CONCURRENCY_PROBE_SOURCE);
    let command = probe.command();

    repo.write_text("z.rs", "zulu\n");
    repo.write_text("a.rs", "alpha\n");
    repo.git_add_paths(&["z.rs", "a.rs"]);

    let log_z = repo.scratch_relative("order_z.log");
    let log_a = repo.scratch_relative("order_a.log");

    let config = format!(
        r#"{{
  "z.rs": "{} --log {} --sleep-ms 200",
  "a.rs": "{} --log {} --sleep-ms 200",
  "concurrent": false
}}"#,
        command, log_z, command, log_a
    );
    repo.write_text(".lintstagedrc.json", &config);

    let output = repo.run_stagecraft(&[]);
    output.assert_success("concurrent false run");

    let (z_start, z_end) = interval(&repo, &log_z);
    let (a_start, _) = interval(&repo, &log_a);

    assert!(
        z_start < a_start,
        "config key order was not respected: z=({}, {}), a_start={}",
        z_start,
        z_end,
        a_start
    );
    assert!(
        z_end <= a_start,
        "glob groups overlapped with concurrent=false: z_end={}, a_start={}",
        z_end,
        a_start
    );
}

#[test]
fn failure_waits_for_started_processes_and_rolls_back() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("concurrency_probe", CONCURRENCY_PROBE_SOURCE);
    let command = probe.command();

    repo.write_text("fail.rs", "fail-base\n");
    repo.write_text("slow.rs", "slow-base\n");
    repo.git_add_paths(&["fail.rs", "slow.rs"]);

    let fail_log = repo.scratch_relative("failure_wait_fail.log");
    let slow_log = repo.scratch_relative("failure_wait_slow.log");
    let ready_slow = repo.scratch_relative("ready_slow");

    let config = format!(
        r#"{{
  "fail.rs": "{} --log {} --wait-for {} --wait-timeout-ms 5000 --sleep-ms 50 --exit 1",
  "slow.rs": "{} --log {} --create {} --sleep-ms 900 --append MODIFIED",
  "concurrent": true
}}"#,
        command, fail_log, ready_slow, command, slow_log, ready_slow
    );
    repo.write_text(".lintstagedrc.json", &config);

    let before = repo.snapshot_with_files(&["fail.rs", "slow.rs"]);
    let (output, elapsed) = repo.run_stagecraft_timed(Path::new("."), &[]);
    output.assert_code(1, "failing concurrent run");

    let slow_events = read_events(&repo, &slow_log);
    let slow_start = single_time(&slow_events, "START");
    let slow_end = single_time(&slow_events, "END");
    assert!(
        slow_end >= slow_start,
        "slow process END before START: {:?}",
        slow_events
    );
    assert!(
        elapsed >= Duration::from_millis(600),
        "runner returned before started slow process finished: {:?}",
        elapsed
    );
    assert_eq!(repo.read_text("slow.rs"), "slow-base\n");

    let after = repo.snapshot_with_files(&["fail.rs", "slow.rs"]);
    assert_eq!(
        after, before,
        "failed concurrent run did not restore index and target files"
    );
}

#[test]
fn failure_stops_following_commands_and_unstarted_groups() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("concurrency_probe", CONCURRENCY_PROBE_SOURCE);
    let command = probe.command();

    repo.write_text("first.rs", "first\n");
    repo.write_text("second.rs", "second\n");
    repo.git_add_paths(&["first.rs", "second.rs"]);

    let fail_log = repo.scratch_relative("serial_fail.log");
    let after_log = repo.scratch_relative("serial_after.log");
    let next_log = repo.scratch_relative("serial_next.log");
    let after_marker = repo.scratch_relative("serial_after.marker");
    let next_marker = repo.scratch_relative("serial_next.marker");

    let config = format!(
        r#"{{
  "first.rs": [
    "{} --log {} --exit 1",
    "{} --log {} --create {}"
  ],
  "second.rs": "{} --log {} --create {}",
  "concurrent": false
}}"#,
        command, fail_log, command, after_log, after_marker, command, next_log, next_marker
    );
    repo.write_text(".lintstagedrc.json", &config);

    let before = repo.snapshot_with_files(&["first.rs", "second.rs"]);
    let output = repo.run_stagecraft(&[]);
    output.assert_code(1, "failing serial run");

    assert!(
        repo.exists(Path::new(fail_log.as_str())),
        "first command did not run"
    );
    assert!(
        !repo.exists(Path::new(after_log.as_str())),
        "subsequent command in the same glob ran after failure"
    );
    assert!(
        !repo.exists(Path::new(after_marker.as_str())),
        "subsequent command in the same glob created a marker after failure"
    );
    assert!(
        !repo.exists(Path::new(next_log.as_str())),
        "unstarted glob group ran after failure"
    );
    assert!(
        !repo.exists(Path::new(next_marker.as_str())),
        "unstarted glob group created a marker after failure"
    );

    let after = repo.snapshot_with_files(&["first.rs", "second.rs"]);
    assert_eq!(
        after, before,
        "failed serial run did not restore index and target files"
    );
}
