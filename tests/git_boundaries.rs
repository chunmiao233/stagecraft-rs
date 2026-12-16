mod common;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use common::{run_process, stagecraft_binary_path, TestRepo};

const EXTERNAL_INDEX_PROBE: &str = r#"
use std::env;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::Command;

fn main() {
    for argument in env::args_os().skip(1) {
        let path = Path::new(&argument);
        let mut file = OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open target file for append");
        file.write_all(b"modified by external-index probe\n")
            .expect("append target file");
    }

    let status = Command::new("git")
        .arg("add")
        .arg("--")
        .arg("external.txt")
        .status()
        .expect("run git add external.txt");
    if !status.success() {
        eprintln!("git add external.txt failed with {}", status);
        std::process::exit(2);
    }
}
"#;

const GIT_INDEX_ENV_PROBE: &str = r#"
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

fn main() {
    let mut arguments = env::args_os().skip(1);
    let option = arguments.next().expect("--record-env option");
    if option != OsString::from("--record-env") {
        panic!("expected --record-env");
    }
    let record = arguments.next().expect("record path");

    let value = env::var_os("GIT_INDEX_FILE")
        .unwrap_or_else(|| OsString::from("<unset>"));
    let record_path = Path::new(&record);
    if let Some(parent) = record_path.parent() {
        fs::create_dir_all(parent).expect("create record parent");
    }
    let recorded = value.to_string_lossy().into_owned();
    fs::write(record_path, recorded.as_bytes()).expect("write record");

    for argument in arguments {
        let path = Path::new(&argument);
        let mut file = OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open target file for append");
        file.write_all(b"modified with custom index\n")
            .expect("append target file");
    }
}
"#;

fn write_config(repo: &TestRepo, glob: &str, command: &str) {
    let encoded_glob = serde_json::to_string(glob).expect("encode glob");
    let encoded_command = serde_json::to_string(command).expect("encode command");
    let contents = format!("{{{}: {}}}\n", encoded_glob, encoded_command);
    repo.write_text(".lintstagedrc.json", &contents);
}

fn os_args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(|arg| OsString::from(*arg)).collect()
}

fn collect_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let entries = fs::read_dir(&directory).expect("read backup directory");
        for entry in entries {
            let entry = entry.expect("read backup entry");
            let path = entry.path();
            let file_type = entry.file_type().expect("read backup entry type");
            if file_type.is_dir() {
                directories.push(path);
            } else if file_type.is_file() {
                files.push(path);
            }
        }
    }
    files
}

fn files_contain(files: &[PathBuf], expected: &[u8]) -> bool {
    files.iter().any(|path| {
        let contents = fs::read(path).expect("read backup file");
        contents.as_slice() == expected
    })
}

#[test]
fn bare_repository_is_rejected() {
    let temp = tempfile::tempdir().expect("create bare repository temp dir");
    let root = temp.path();

    let init_args = os_args(&["init", "--bare", "-q"]);
    run_process(root, OsStr::new("git"), &init_args, &[], None).assert_success("git init --bare");

    let check_args = os_args(&["rev-parse", "--is-bare-repository"]);
    let check = run_process(root, OsStr::new("git"), &check_args, &[], None);
    check.assert_success("git rev-parse --is-bare-repository");
    assert_eq!(check.stdout_trimmed(), "true");

    let binary = stagecraft_binary_path();
    let output = run_process(root, binary.as_os_str(), &[], &[], None);
    output.assert_code(1, "stagecraft in bare repository");
    assert!(
        !output.stderr_text().trim().is_empty(),
        "missing bare repo error"
    );
}

#[test]
fn inaccessible_index_is_rejected_before_commands() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("inaccessible_probe");
    let marker = repo.scratch_relative("inaccessible-marker");
    let command = probe.command_with(&["--create", marker.as_str()]);
    write_config(&repo, "*.txt", &command);

    repo.write_text("tracked.txt", "tracked\n");
    repo.git_add_paths(&["tracked.txt"]);

    let index_path = repo.git_dir().join("index");
    fs::remove_file(&index_path).expect("remove index file");
    fs::create_dir(&index_path).expect("replace index with directory");

    assert!(!repo.exists(marker.as_str()));

    let output = repo.run_stagecraft(&[]);
    output.assert_code(1, "stagecraft with inaccessible index");
    assert!(
        !repo.exists(marker.as_str()),
        "command ran with inaccessible index"
    );
}

#[test]
fn unmerged_index_is_rejected_and_snapshot_unchanged() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("conflict_probe");
    let marker = repo.scratch_relative("conflict-marker");
    let command = probe.command_with(&["--create", marker.as_str()]);
    write_config(&repo, "*.txt", &command);

    repo.write_text("normal.txt", "normal\n");
    repo.git_add_paths(&["normal.txt"]);
    repo.write_text("conflict.txt", "ours\n");

    let base = repo.git_with_stdin(&["hash-object", "-w", "--stdin"], b"base\n");
    base.assert_success("hash base blob");
    let base_oid = base.stdout_trimmed();

    let ours = repo.git_with_stdin(&["hash-object", "-w", "--stdin"], b"ours\n");
    ours.assert_success("hash ours blob");
    let ours_oid = ours.stdout_trimmed();

    let theirs = repo.git_with_stdin(&["hash-object", "-w", "--stdin"], b"theirs\n");
    theirs.assert_success("hash theirs blob");
    let theirs_oid = theirs.stdout_trimmed();

    let mut index_info = String::new();
    index_info.push_str(&format!("100644 {} 1\tconflict.txt\n", base_oid));
    index_info.push_str(&format!("100644 {} 2\tconflict.txt\n", ours_oid));
    index_info.push_str(&format!("100644 {} 3\tconflict.txt\n", theirs_oid));

    repo.git_with_stdin(&["update-index", "--index-info"], index_info.as_bytes())
        .assert_success("create unmerged index entries");

    assert!(!repo.exists(marker.as_str()));
    let files = ["normal.txt", "conflict.txt"];
    let before = repo.snapshot_with_files(&files);

    let output = repo.run_stagecraft(&[]);
    output.assert_code(1, "stagecraft with unmerged index");
    assert!(!repo.exists(marker.as_str()), "command ran with conflicts");

    let after = repo.snapshot_with_files(&files);
    assert_eq!(
        before, after,
        "conflict rejection modified repository state"
    );
}

#[test]
fn external_index_change_is_rejected_and_backup_preserved() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("external_index_probe", EXTERNAL_INDEX_PROBE);

    let original_target = b"target before\n".to_vec();
    repo.write_bytes("target.txt", &original_target);
    repo.write_bytes("external.txt", b"external\n");
    repo.git_add_paths(&["target.txt"]);
    write_config(&repo, "*.txt", &probe.command());

    let original_index = repo.index_bytes();
    let temp_root = tempfile::tempdir().expect("create dedicated temp root");
    let temp_text = temp_root
        .path()
        .to_str()
        .expect("temp path must be UTF-8")
        .to_owned();
    let envs = [
        ("TMPDIR", temp_text.as_str()),
        ("TEMP", temp_text.as_str()),
        ("TMP", temp_text.as_str()),
    ];

    let output = repo.run_stagecraft_with_env(Path::new("."), &[], &envs);
    output.assert_code(1, "stagecraft after external index change");

    assert_ne!(
        repo.index_bytes(),
        original_index,
        "external index edit was undone"
    );
    assert_eq!(
        repo.staged_content("external.txt"),
        Some(b"external\n".to_vec())
    );

    let entries: Vec<PathBuf> = fs::read_dir(temp_root.path())
        .expect("list dedicated temp root")
        .map(|entry| entry.expect("read temp entry").path())
        .collect();
    assert!(!entries.is_empty(), "backup directory was not preserved");

    let report = format!("{}\n{}", output.stdout_text(), output.stderr_text());
    let reported = entries.iter().any(|entry| {
        let name = entry
            .file_name()
            .expect("missing file name")
            .to_string_lossy()
            .into_owned();
        report.contains(name.as_str())
    });
    assert!(reported, "backup path was not reported:\n{}", report);

    let backup_files = collect_files(temp_root.path());
    assert!(
        files_contain(&backup_files, &original_index),
        "backup lacks index bytes"
    );
    assert!(
        files_contain(&backup_files, &original_target),
        "backup lacks target bytes"
    );
}

#[test]
fn custom_git_index_file_is_honored_and_preserved() {
    let repo = TestRepo::new();
    let probe = repo.compile_probe("git_index_env_probe", GIT_INDEX_ENV_PROBE);
    let record = repo.scratch_relative("git-index-env");
    let command = probe.command_with(&["--record-env", record.as_str()]);
    write_config(&repo, "*.txt", &command);

    repo.write_text("custom.txt", "custom before\n");
    let custom_index = repo.git_dir().join("stagecraft-custom-index");
    let custom_index_text = custom_index
        .to_str()
        .expect("custom index path must be UTF-8")
        .to_owned();
    let envs = [("GIT_INDEX_FILE", custom_index_text.as_str())];
    let default_index_before = repo.index_bytes();

    repo.git_env(&["read-tree", "HEAD"], &envs)
        .assert_success("initialize custom index");
    repo.git_env(&["add", "--", "custom.txt"], &envs)
        .assert_success("stage custom.txt in custom index");
    assert_eq!(repo.index_bytes(), default_index_before);

    let output = repo.run_stagecraft_with_env(Path::new("."), &[], &envs);
    output.assert_success("stagecraft with custom GIT_INDEX_FILE");

    assert_eq!(repo.index_bytes(), default_index_before);

    let recorded = repo.read_bytes(record.as_str());
    assert_eq!(recorded.as_slice(), custom_index_text.as_bytes());

    let expected = b"custom before\nmodified with custom index\n";
    assert_eq!(repo.read_bytes("custom.txt").as_slice(), expected);

    let staged = repo.git_env(&["show", ":custom.txt"], &envs);
    staged.assert_success("show custom index target");
    assert_eq!(staged.stdout.as_slice(), expected);
}
