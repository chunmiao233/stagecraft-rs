mod common;

use common::TestRepo;

#[test]
fn assume_unchanged_does_not_hide_partial_staging() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("partial-assume-unchanged");
    let marker = repo.scratch_relative("assume-unchanged-marker");
    let command = probe.command_with(&["--create", marker.as_str()]);

    let config = serde_json::json!({"*.txt": command});
    repo.write_text(
        ".lintstagedrc.json",
        &serde_json::to_string_pretty(&config).expect("serialize config"),
    );

    repo.write_text("partial.txt", "staged\n");
    repo.git_add_paths(&["partial.txt"]);
    repo.git(&["update-index", "--assume-unchanged", "partial.txt"])
        .assert_success("git update-index --assume-unchanged partial.txt");
    repo.write_text("partial.txt", "staged\nunstaged\n");

    let before = repo.snapshot_with_files(&["partial.txt"]);
    let output = repo.run_stagecraft(&[]);
    output.assert_code(1, "partial staging with assume-unchanged");
    output.assert_failure("partial staging with assume-unchanged");

    assert!(
        !repo.exists(marker.as_str()),
        "task command ran despite partial staging hidden by assume-unchanged"
    );
    assert_eq!(repo.read_text("partial.txt"), "staged\nunstaged\n");
    assert_eq!(
        repo.staged_content("partial.txt"),
        Some(b"staged\n".to_vec())
    );

    let after = repo.snapshot_with_files(&["partial.txt"]);
    assert_eq!(
        after, before,
        "rejected partial staging must not change index, worktree, status, or cached diff"
    );
}
