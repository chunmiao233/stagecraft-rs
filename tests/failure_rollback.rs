mod common;

use common::{RepoSnapshot, TestRepo};

fn write_config(repo: &TestRepo, glob: &str, command: &str) {
    let mut config = serde_json::Map::new();
    config.insert(
        glob.to_owned(),
        serde_json::Value::String(command.to_owned()),
    );
    let serialized = serde_json::to_string(&config).expect("serialize lint-staged configuration");
    repo.write_text(".lintstagedrc.json", &serialized);
}

fn prepare_staged_target() -> TestRepo {
    let repo = TestRepo::new();
    repo.write_text(".gitignore", "non-target.log\n");
    repo.write_text("target.txt", "base\n");
    repo.git_add_paths(&[".gitignore", "target.txt"]);
    repo.commit_staged("base");

    repo.write_text("target.txt", "staged\n");
    repo.git_add_paths(&["target.txt"]);
    repo
}

fn assert_restored_state(repo: &TestRepo, before: &RepoSnapshot, target_before: &[u8]) {
    let after = repo.snapshot_with_files(&["target.txt"]);

    assert_eq!(
        after.index_bytes, before.index_bytes,
        "index bytes must be restored exactly"
    );
    assert_eq!(
        after.cached_diff_binary, before.cached_diff_binary,
        "cached binary diff must be restored exactly"
    );
    assert_eq!(
        after.status_v2, before.status_v2,
        "porcelain status must be restored exactly"
    );
    assert_eq!(
        after.file_sha256, before.file_sha256,
        "target worktree hash must be restored exactly"
    );
    assert_eq!(
        after.stash_list, before.stash_list,
        "failure handling must not create, apply, or remove stash entries"
    );
    assert_eq!(
        repo.read_bytes("target.txt"),
        target_before,
        "target worktree bytes must be restored exactly"
    );
}

#[test]
fn command_failure_restores_worktree_index_diff_and_status() {
    let repo = prepare_staged_target();
    let probe = repo.compile_generic_probe("failure_probe");
    let log_relative = repo.scratch_relative("command-failure.log");
    let command = probe.command_with(&[
        "--log",
        log_relative.as_str(),
        "--append",
        "MUTATED",
        "--exit",
        "1",
    ]);
    write_config(&repo, "*.txt", &command);

    let before = repo.snapshot_with_files(&["target.txt"]);
    let target_before = repo.read_bytes("target.txt");
    assert_eq!(
        repo.read_text("target.txt"),
        "staged\n",
        "test setup must stage the worktree contents"
    );

    let output = repo.run_stagecraft(&[]);
    output.assert_code(1, "stagecraft must exit 1 when a command fails");

    let log = repo.read_text(&log_relative);
    assert!(
        log.contains("START "),
        "probe did not record that it started: {log:?}"
    );
    assert!(
        log.contains("END "),
        "probe did not reach its post-append log entry: {log:?}"
    );

    assert_restored_state(&repo, &before, &target_before);
}

#[test]
fn git_add_failure_rolls_back_target_but_preserves_non_target_writes() {
    let repo = prepare_staged_target();
    let probe = repo.compile_generic_probe("readd_failure_probe");
    let log_relative = repo.scratch_relative("add-failure.log");

    repo.write_text("non-target.log", "ORIGINAL\n");
    assert_eq!(
        repo.read_text("non-target.log"),
        "ORIGINAL\n",
        "ignored non-target file must exist before the run"
    );

    let command = probe.command_with(&[
        "--log",
        log_relative.as_str(),
        "--create",
        ".git/index.lock",
        "--create",
        "non-target.log",
        "--append",
        "MUTATED",
    ]);
    write_config(&repo, "*.txt", &command);

    let before = repo.snapshot_with_files(&["target.txt"]);
    let target_before = repo.read_bytes("target.txt");

    let output = repo.run_stagecraft(&[]);
    output.assert_code(1, "stagecraft must exit 1 when git add fails");

    let log = repo.read_text(&log_relative);
    assert!(
        log.contains("START "),
        "probe did not record that it started: {log:?}"
    );
    assert!(
        log.contains("END "),
        "probe did not finish successfully before git add was attempted: {log:?}"
    );

    repo.remove_index_lock();
    assert_restored_state(&repo, &before, &target_before);

    assert!(
        repo.exists("non-target.log"),
        "rollback must not delete a file written by the command outside the target set"
    );
    assert_eq!(
        repo.read_text("non-target.log"),
        "",
        "rollback must not undo the command's write to a non-target file"
    );
}
