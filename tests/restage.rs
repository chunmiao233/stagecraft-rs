mod common;

use common::TestRepo;

const CONFIG_FILE: &str = "lint-staged.config.json";

fn json_string(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for character in value.chars() {
        match character {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '\u{0008}' => result.push_str("\\b"),
            '\u{000c}' => result.push_str("\\f"),
            character if character <= '\u{001f}' => {
                result.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => result.push(character),
        }
    }
    result.push('"');
    result
}

fn write_config(repo: &TestRepo, glob: &str, command: &str) {
    let contents = format!(
        "{{\n  {}: {}\n}}\n",
        json_string(glob),
        json_string(command)
    );
    repo.write_text(CONFIG_FILE, &contents);
}

fn status_entry(repo: &TestRepo, path: &str) -> String {
    repo.git(&["status", "--porcelain=v2", "--", path])
        .assert_success("git status --porcelain=v2")
        .stdout_trimmed()
}

fn status_xy(repo: &TestRepo, path: &str) -> String {
    let entry = status_entry(repo, path);
    let mut fields = entry.split_whitespace();
    assert_eq!(
        fields.next(),
        Some("1"),
        "expected a tracked status entry for {:?}, got {:?}",
        path,
        entry
    );
    fields
        .next()
        .expect("porcelain v2 entry must contain an XY field")
        .to_owned()
}

fn assert_untracked(repo: &TestRepo, path: &str) {
    let entry = status_entry(repo, path);
    assert!(
        entry.starts_with("? "),
        "expected {:?} to be untracked, got {:?}",
        path,
        entry
    );
}

#[test]
fn successful_command_restages_modified_matched_file() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("restage_success");
    let command = format!("{} --append RESTAGED", probe.command());
    write_config(&repo, "**/*.rs", &command);

    repo.write_text("src/main.rs", "fn main() {}\n");
    repo.commit_all("baseline");

    repo.write_text("src/main.rs", "fn main() { let staged = 1; }\n");
    repo.git_add_paths(&["src/main.rs"]);

    let staged_before = repo
        .staged_content("src/main.rs")
        .expect("matched file must be staged before the run");
    assert_eq!(staged_before, repo.read_bytes("src/main.rs"));
    assert_eq!(status_xy(&repo, "src/main.rs"), "M.");

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft should succeed after rewriting the matched file");

    let mut expected = staged_before;
    expected.extend_from_slice(b"RESTAGED");

    let worktree_after = repo.read_bytes("src/main.rs");
    assert_eq!(
        worktree_after, expected,
        "command output must remain in the worktree"
    );

    let show = repo.git_show_staged("src/main.rs");
    show.assert_success("git show :src/main.rs");
    assert_eq!(
        show.stdout, worktree_after,
        "git show :path must equal the rewritten worktree content"
    );

    assert_eq!(
        status_xy(&repo, "src/main.rs"),
        "M.",
        "the rewritten target must remain staged with no unstaged diff"
    );
    repo.git(&["diff", "--quiet", "--", "src/main.rs"])
        .assert_success("worktree content must match the index after restaging");
}

#[test]
fn only_matched_targets_are_restaged_and_other_changes_are_ignored() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("restage_only_matched");
    let command = format!(
        "{} --append RESTAGED --create created-by-command.txt --create other.txt",
        probe.command()
    );
    write_config(&repo, "src/*.rs", &command);

    repo.write_text("src/matched.rs", "matched baseline\n");
    repo.write_text("other.txt", "other baseline\n");
    repo.write_text("unstaged.txt", "unstaged baseline\n");
    repo.commit_all("baseline");

    repo.write_text("src/matched.rs", "matched staged\n");
    repo.write_text("other.txt", "other staged\n");
    repo.git_add_paths(&["src/matched.rs", "other.txt"]);

    repo.write_text("unstaged.txt", "unstaged dirty\n");
    repo.write_text("src/untracked.rs", "untracked source\n");

    let matched_staged_before = repo
        .staged_content("src/matched.rs")
        .expect("matched file must be staged before the run");
    let other_staged_before = repo
        .staged_content("other.txt")
        .expect("unmatched staged file must be in the index before the run");
    let unstaged_index_before = repo
        .staged_content("unstaged.txt")
        .expect("unstaged tracked file must have baseline content in the index");

    assert_eq!(status_xy(&repo, "src/matched.rs"), "M.");
    assert_eq!(status_xy(&repo, "other.txt"), "M.");
    assert_eq!(status_xy(&repo, "unstaged.txt"), ".M");
    assert_untracked(&repo, "src/untracked.rs");
    assert!(!repo.exists("created-by-command.txt"));

    let output = repo.run_stagecraft(&[]);
    output.assert_success("stagecraft should succeed when only matched targets are restaged");

    let mut expected_matched = matched_staged_before;
    expected_matched.extend_from_slice(b"RESTAGED");

    assert_eq!(
        repo.read_bytes("src/matched.rs"),
        expected_matched,
        "the matched target must contain the command output"
    );
    assert_eq!(
        repo.staged_content("src/matched.rs"),
        Some(expected_matched),
        "the matched target must be restaged with the rewritten content"
    );
    assert_eq!(status_xy(&repo, "src/matched.rs"), "M.");

    assert!(
        repo.read_bytes("other.txt").is_empty(),
        "the command should have truncated the unmatched staged file"
    );
    assert_eq!(
        repo.staged_content("other.txt"),
        Some(other_staged_before),
        "an unmatched staged file modified by the command must not be auto-restaged"
    );
    assert_eq!(
        status_xy(&repo, "other.txt"),
        "MM",
        "the unmatched file must remain staged as before with an additional unstaged change"
    );

    assert_eq!(
        repo.read_text("unstaged.txt"),
        "unstaged dirty\n",
        "an existing unstaged change must not be altered"
    );
    assert_eq!(
        repo.staged_content("unstaged.txt"),
        Some(unstaged_index_before),
        "an existing unstaged change must not be automatically staged"
    );
    assert_eq!(status_xy(&repo, "unstaged.txt"), ".M");

    assert_eq!(
        repo.read_text("src/untracked.rs"),
        "untracked source\n",
        "an untracked file matching the glob pattern must not be passed to the command"
    );
    assert_eq!(
        repo.staged_content("src/untracked.rs"),
        None,
        "an untracked file must never be added to the index"
    );
    assert_untracked(&repo, "src/untracked.rs");

    assert!(repo.exists("created-by-command.txt"));
    assert!(repo.read_bytes("created-by-command.txt").is_empty());
    assert_eq!(
        repo.staged_content("created-by-command.txt"),
        None,
        "a file created by the command outside the matched target set must not be added"
    );
    assert_untracked(&repo, "created-by-command.txt");
}
