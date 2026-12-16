mod common;

use common::TestRepo;
use std::fs;

fn read_recorded_files(repo: &TestRepo, name: &str) -> Vec<String> {
    let path = repo.scratch_path(name);
    assert!(path.is_file(), "expected recorded argv file at {:?}", path);

    let bytes = match fs::read(&path) {
        Ok(contents) => contents,
        Err(error) => panic!("read recorded argv {:?}: {}", path, error),
    };

    let mut parts = bytes.split(|byte| *byte == 0);
    let first = parts.next().expect("recorded argv missing program option");
    assert_eq!(first, "--record-argv".as_bytes());
    let _record_path = parts.next().expect("recorded argv missing record path");
    let separator = parts.next().expect("recorded argv missing -- separator");
    assert_eq!(separator, "--".as_bytes());

    parts
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8(part.to_vec()).expect("recorded path must be UTF-8"))
        .collect()
}

fn write_glob_config(repo: &TestRepo, glob: &str, command: &str) {
    let config = format!("{{\"{}\": \"{}\"}}\n", glob, command);
    repo.write_text(".lintstagedrc.json", config.as_str());
}

#[test]
fn untracked_files_are_not_processed() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let argv = repo.scratch_relative("argv");

    repo.write_text("staged.txt", "staged\n");
    repo.write_text("untracked.txt", "untracked\n");
    repo.git_add_paths(&["staged.txt"]);

    let command = probe.command_with(&["--record-argv", argv.as_str(), "--"]);
    write_glob_config(&repo, "*.txt", command.as_str());

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft with an untracked file");

    assert_eq!(
        read_recorded_files(&repo, "argv"),
        vec!["staged.txt".to_owned()]
    );
    assert_eq!(repo.read_text("staged.txt"), "staged\n");
    assert_eq!(repo.read_text("untracked.txt"), "untracked\n");

    let staged = repo.staged_amr_paths();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].to_str(), Some("staged.txt"));
}

#[test]
fn staged_deletion_is_not_passed_and_is_preserved() {
    let repo = TestRepo::new();
    repo.write_text("deleted.txt", "removed\n");
    repo.write_text("kept.txt", "before\n");
    repo.commit_all("seed");

    repo.remove_file("deleted.txt");
    repo.write_text("kept.txt", "after\n");
    repo.git_add_all();

    let probe = repo.generic_probe();
    let argv = repo.scratch_relative("argv");
    let command = probe.command_with(&["--record-argv", argv.as_str(), "--"]);
    write_glob_config(&repo, "*.txt", command.as_str());

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft with a staged deletion");

    assert_eq!(
        read_recorded_files(&repo, "argv"),
        vec!["kept.txt".to_owned()]
    );
    assert!(!repo.exists("deleted.txt"));
    assert!(repo.staged_content("deleted.txt").is_none());
    assert_eq!(repo.staged_content("kept.txt"), Some(b"after\n".to_vec()));
}

#[test]
fn deleted_only_match_does_not_run_command() {
    let repo = TestRepo::new();
    repo.write_text("gone.txt", "gone\n");
    repo.commit_all("seed");

    repo.remove_file("gone.txt");
    repo.git_add_all();

    let probe = repo.generic_probe();
    let marker = repo.scratch_relative("marker");
    let command = probe.command_with(&["--create", marker.as_str()]);
    write_glob_config(&repo, "*.txt", command.as_str());

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft with only a staged deletion");

    assert!(!repo.exists(marker.as_str()), "no command may run");
    assert!(!repo.exists("gone.txt"));
    assert!(repo.staged_content("gone.txt").is_none());
}

#[test]
fn staged_rename_uses_target_path_only() {
    let repo = TestRepo::new();
    repo.write_text("old.txt", "rename payload\n");
    repo.commit_all("seed");

    repo.git_mv("old.txt", "new.txt")
        .assert_success("git mv old.txt new.txt");

    let probe = repo.generic_probe();
    let argv = repo.scratch_relative("argv");
    let command = probe.command_with(&["--record-argv", argv.as_str(), "--"]);
    write_glob_config(&repo, "*.txt", command.as_str());

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft with a staged rename");

    assert_eq!(
        read_recorded_files(&repo, "argv"),
        vec!["new.txt".to_owned()]
    );
    assert!(!repo.exists("old.txt"));
    assert_eq!(repo.read_text("new.txt"), "rename payload\n");
    assert!(repo.staged_content("old.txt").is_none());
    assert_eq!(
        repo.staged_content("new.txt"),
        Some(b"rename payload\n".to_vec())
    );

    let name_status = repo.git(&["diff", "--cached", "--name-status", "-M"]);
    name_status.assert_success("git diff --cached --name-status -M");
    let text = name_status.stdout_text();
    assert!(
        text.contains("R100\told.txt\tnew.txt"),
        "rename status must be preserved, got:\n{}",
        text
    );
}

#[test]
fn rename_is_matched_by_destination_glob() {
    let repo = TestRepo::new();
    repo.write_text("legacy.txt", "payload\n");
    repo.commit_all("seed");

    repo.git_mv("legacy.txt", "target.rs")
        .assert_success("git mv");

    let probe = repo.generic_probe();
    let argv = repo.scratch_relative("argv");
    let command = probe.command_with(&["--record-argv", argv.as_str(), "--"]);
    write_glob_config(&repo, "*.rs", command.as_str());

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft with destination-only glob");

    assert_eq!(
        read_recorded_files(&repo, "argv"),
        vec!["target.rs".to_owned()]
    );
    assert!(!repo.exists("legacy.txt"));
    assert_eq!(
        repo.staged_content("target.rs"),
        Some(b"payload\n".to_vec())
    );
    assert!(repo.staged_content("legacy.txt").is_none());
}
