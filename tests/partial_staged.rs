mod common;

use common::TestRepo;

#[test]
fn partially_staged_matched_file_is_rejected_without_running_commands() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("partial_staged_probe");
    let marker = repo.scratch_relative("partial-staged-command-started");

    let config = format!(
        "{{\n  \"*.txt\": \"{} --create {} --append changed\"\n}}\n",
        probe.command(),
        marker
    );
    repo.write_text(".lintstagedrc.json", &config);
    repo.write_text("partial.txt", "base\n");
    repo.git_add_paths(&[".lintstagedrc.json", "partial.txt"]);
    repo.commit_staged("base file and config");

    repo.append_text("partial.txt", "staged\n");
    repo.git_add_paths(&["partial.txt"]);
    repo.append_text("partial.txt", "unstaged\n");

    let staged_content_before = repo
        .staged_content("partial.txt")
        .expect("partial.txt must have a staged blob");
    let worktree_content_before = repo.read_bytes("partial.txt");

    assert_eq!(
        staged_content_before.as_slice(),
        b"base\nstaged\n".as_slice(),
        "precondition: index must contain the staged change"
    );
    assert_eq!(
        worktree_content_before.as_slice(),
        b"base\nstaged\nunstaged\n".as_slice(),
        "precondition: worktree must contain the additional unstaged change"
    );
    assert_ne!(
        staged_content_before, worktree_content_before,
        "precondition: the file must be partially staged"
    );
    assert!(
        !repo.exists(&marker),
        "marker must not exist before running stagecraft"
    );

    let blob_before = repo
        .staged_sha256("partial.txt")
        .expect("partial.txt must have a staged blob");
    let worktree_before = repo
        .worktree_sha256("partial.txt")
        .expect("partial.txt must exist in the worktree");
    let status_before = repo.status_porcelain_v2();
    let cached_diff_before = repo.cached_diff_binary();
    assert!(
        !cached_diff_before.is_empty(),
        "precondition: cached diff must contain the staged change"
    );
    let index_before = repo.index_bytes();
    let snapshot_before = repo.snapshot_with_files(&["partial.txt"]);

    let output = repo.run_stagecraft(&[]);
    output.assert_failure("stagecraft must reject a partially staged matched file");

    assert!(
        !repo.exists(&marker),
        "configured command must not start when a matched file is partially staged"
    );

    let combined_output = format!("{}{}", output.stdout_text(), output.stderr_text());
    assert!(
        combined_output.contains("partial.txt"),
        "rejection output must identify the partially staged file; output was:\n{}",
        combined_output
    );

    assert_eq!(
        repo.staged_sha256("partial.txt"),
        Some(blob_before),
        "index blob for the partially staged file must be unchanged"
    );
    assert_eq!(
        repo.worktree_sha256("partial.txt"),
        Some(worktree_before),
        "worktree content for the partially staged file must be unchanged"
    );
    assert_eq!(
        repo.status_porcelain_v2(),
        status_before,
        "git status --porcelain=v2 must be unchanged after rejection"
    );
    assert_eq!(
        repo.cached_diff_binary(),
        cached_diff_before,
        "git diff --cached --binary must be unchanged after rejection"
    );
    assert_eq!(
        repo.index_bytes(),
        index_before,
        "the raw Git index must be unchanged after rejection"
    );

    let snapshot_after = repo.snapshot_with_files(&["partial.txt"]);
    assert_eq!(
        snapshot_after, snapshot_before,
        "the full repository snapshot must be unchanged after rejection"
    );
}
