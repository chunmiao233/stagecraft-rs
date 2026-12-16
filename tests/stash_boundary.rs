mod common;

use common::TestRepo;

fn seed_stash(repo: &TestRepo) -> Vec<u8> {
    repo.write_text("base.txt", "base\n");
    repo.git_add_paths(&["base.txt"]);
    repo.commit_staged("base");

    repo.write_text("base.txt", "stashed change\n");
    repo.git(&["stash", "push", "-m", "pre-existing stash"])
        .assert_success("create pre-existing stash");

    let before = repo.stash_list();
    assert!(
        String::from_utf8_lossy(&before).contains("pre-existing stash"),
        "expected pre-existing stash in list, got: {:?}",
        String::from_utf8_lossy(&before)
    );
    assert_eq!(
        repo.read_bytes("base.txt"),
        b"base\n",
        "seeding stash did not restore base.txt"
    );
    before
}

fn write_config(repo: &TestRepo, command: &str) {
    let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
    let config = format!("{{\"*.txt\": \"{}\"}}\n", escaped);
    repo.write_text(".lintstagedrc.json", &config);
}

fn assert_stash_list_unchanged(repo: &TestRepo, before: &[u8], context: &str) {
    let after = repo.stash_list();
    assert_eq!(
        after.as_slice(),
        before,
        "{} changed git stash list\nbefore:\n{}\nafter:\n{}",
        context,
        String::from_utf8_lossy(before),
        String::from_utf8_lossy(&after),
    );
    assert_eq!(
        repo.read_bytes("base.txt"),
        b"base\n",
        "{} applied the pre-existing stash to base.txt",
        context
    );
}

#[test]
fn successful_run_leaves_stash_list_unchanged() {
    let repo = TestRepo::new();
    let before = seed_stash(&repo);

    let probe = repo.compile_generic_probe("stash-success");
    let command = probe.command_with(&["--append", "OK"]);
    write_config(&repo, &command);

    repo.write_text("target.txt", "hello\n");
    repo.git_add_paths(&["target.txt"]);

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft success run");

    assert_eq!(
        repo.read_bytes("target.txt"),
        b"hello\nOK",
        "probe did not modify the staged target"
    );
    assert_eq!(
        repo.staged_content("target.txt"),
        Some(b"hello\nOK".to_vec()),
        "stagecraft did not restage the modified target"
    );

    assert_stash_list_unchanged(&repo, &before, "successful run");
}

#[test]
fn failed_run_leaves_stash_list_unchanged() {
    let repo = TestRepo::new();
    let before = seed_stash(&repo);

    let probe = repo.compile_generic_probe("stash-failure");
    let command = probe.command_with(&["--append", "BAD", "--exit", "1"]);
    write_config(&repo, &command);

    repo.write_text("target.txt", "stable\n");
    repo.git_add_paths(&["target.txt"]);
    let before_target = repo.read_bytes("target.txt");
    let before_staged = repo.staged_content("target.txt");

    let output = repo.run_stagecraft(&[]);
    output
        .assert_failure("stagecraft failure run")
        .assert_code(1, "stagecraft failure run");

    assert_eq!(
        repo.read_bytes("target.txt"),
        before_target,
        "failed run did not restore target worktree bytes"
    );
    assert_eq!(
        repo.staged_content("target.txt"),
        before_staged,
        "failed run did not restore staged target bytes"
    );

    assert_stash_list_unchanged(&repo, &before, "failed run");
}
