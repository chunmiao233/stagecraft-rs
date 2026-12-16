mod common;

use std::ffi::OsString;

use serde_json::{Map, Value};

use common::{Probe, TestRepo};

fn recording_command(repo: &TestRepo, probe: &Probe, record_name: &str) -> String {
    format!(
        "{} --record-argv {}",
        probe.command(),
        repo.scratch_relative(record_name)
    )
}

fn write_config(repo: &TestRepo, entries: &[(&str, String)]) {
    let mut object = Map::new();
    for (pattern, command) in entries {
        object.insert((*pattern).to_owned(), Value::String(command.clone()));
    }
    let config =
        serde_json::to_string_pretty(&Value::Object(object)).expect("serialize test configuration");
    repo.write_text(".lintstagedrc.json", &config);
}

#[cfg(unix)]
fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

fn parse_nul_arguments(bytes: &[u8]) -> Vec<OsString> {
    assert!(
        bytes.is_empty() || bytes.last().copied() == Some(0),
        "probe argument record must be NUL terminated"
    );
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(os_string_from_bytes)
        .collect()
}

fn recorded_file_args(repo: &TestRepo, record_name: &str) -> Vec<OsString> {
    let relative = repo.scratch_relative(record_name);
    let bytes = repo.read_bytes(&relative);
    let mut arguments = parse_nul_arguments(&bytes);

    assert!(
        arguments.len() >= 2,
        "probe record must include its options and file arguments: {:?}",
        arguments
    );
    assert_eq!(arguments[0], OsString::from("--record-argv"));
    assert_eq!(arguments[1], OsString::from(relative.as_str()));

    arguments.drain(0..2);
    arguments
}

fn expect_file_args(repo: &TestRepo, record_name: &str, expected: &[&str]) {
    let actual = recorded_file_args(repo, record_name);
    let expected: Vec<OsString> = expected.iter().map(|path| OsString::from(*path)).collect();
    assert_eq!(actual, expected);
}

#[test]
fn recursive_rust_glob_sorts_bytewise_and_keeps_spaced_paths_whole() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();

    for path in [
        "Z.rs",
        "a.rs",
        "dir with space/file name.rs",
        "dir/A.rs",
        "dir/b.rs",
        "dir/z/deep.rs",
        "top.rs",
        "dir/uppercase.RS",
        "dir/not_rust.txt",
    ] {
        repo.write_text(path, "content\n");
    }
    repo.write_text("untracked.rs", "not staged\n");

    repo.git_add_paths(&[
        "Z.rs",
        "a.rs",
        "dir with space/file name.rs",
        "dir/A.rs",
        "dir/b.rs",
        "dir/z/deep.rs",
        "top.rs",
        "dir/uppercase.RS",
        "dir/not_rust.txt",
    ]);

    let command = recording_command(&repo, &probe, "rust.args");
    write_config(&repo, &[("**/*.rs", command)]);
    repo.run_stagecraft(&[])
        .assert_success("stagecraft with **/*.rs");

    expect_file_args(
        &repo,
        "rust.args",
        &[
            "Z.rs",
            "a.rs",
            "dir with space/file name.rs",
            "dir/A.rs",
            "dir/b.rs",
            "dir/z/deep.rs",
            "top.rs",
        ],
    );
}

#[test]
fn single_star_txt_matches_only_root_and_skips_nested_untracked_and_deleted() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();

    repo.write_text("deleted.txt", "old content\n");
    repo.git_add_paths(&["deleted.txt"]);
    repo.commit_staged("add file to delete");

    repo.remove_file("deleted.txt");
    repo.git_add_paths(&["deleted.txt"]);

    for path in ["note.txt", "z.txt", "dir/note.txt", "dir/deep.txt"] {
        repo.write_text(path, "staged\n");
    }
    repo.write_text("untracked.txt", "not staged\n");
    repo.write_text("notes.md", "not matching\n");

    repo.git_add_paths(&[
        "note.txt",
        "z.txt",
        "dir/note.txt",
        "dir/deep.txt",
        "notes.md",
    ]);

    let command = recording_command(&repo, &probe, "txt.args");
    write_config(&repo, &[("*.txt", command)]);
    repo.run_stagecraft(&[])
        .assert_success("stagecraft with *.txt");

    expect_file_args(&repo, "txt.args", &["note.txt", "z.txt"]);
}

#[test]
fn brace_alternative_matches_js_basenames() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();

    for path in [
        "a.js",
        "b.js",
        "c.js",
        "ab.js",
        "sub/a.js",
        "a.jsx",
        "not_js.txt",
    ] {
        repo.write_text(path, "content\n");
    }

    repo.git_add_paths(&[
        "a.js",
        "b.js",
        "c.js",
        "ab.js",
        "sub/a.js",
        "a.jsx",
        "not_js.txt",
    ]);

    let command = recording_command(&repo, &probe, "js.args");
    write_config(&repo, &[("{a,b}.js", command)]);
    repo.run_stagecraft(&[])
        .assert_success("stagecraft with {a,b}.js");

    expect_file_args(&repo, "js.args", &["a.js", "b.js"]);
}

#[test]
fn question_mark_and_character_classes_select_exact_basenames() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();

    for path in [
        "a.md",
        "b.md",
        "ab.md",
        "sub/a.md",
        "a.log",
        "b.log",
        "c.log",
        "d.log",
        "e.log",
        "ab.log",
        "sub/a.log",
    ] {
        repo.write_text(path, "content\n");
    }

    repo.git_add_paths(&[
        "a.md",
        "b.md",
        "ab.md",
        "sub/a.md",
        "a.log",
        "b.log",
        "c.log",
        "d.log",
        "e.log",
        "ab.log",
        "sub/a.log",
    ]);

    write_config(
        &repo,
        &[
            ("?.md", recording_command(&repo, &probe, "question.args")),
            ("[abc].log", recording_command(&repo, &probe, "class.args")),
            (
                "[!abc].log",
                recording_command(&repo, &probe, "negated_class.args"),
            ),
        ],
    );

    repo.run_stagecraft(&[])
        .assert_success("stagecraft with ? and character classes");

    expect_file_args(&repo, "question.args", &["a.md", "b.md"]);
    expect_file_args(&repo, "class.args", &["a.log", "b.log", "c.log"]);
    expect_file_args(&repo, "negated_class.args", &["d.log", "e.log"]);
}

// macOS cannot create filenames with arbitrary non-UTF-8 bytes (APFS
// rejects them with EILSEQ), so this filesystem-level test is Linux/other
// Unix only. The byte-preservation logic itself is covered cross-platform
// by the unix_preserves_non_utf8_path_bytes unit test.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn non_utf8_path_is_passed_as_one_raw_argument() {
    use std::path::PathBuf;

    let repo = TestRepo::new();
    let probe = repo.generic_probe();

    let raw_path = b"dir/nonutf8-\xff name.rs";
    let path = PathBuf::from(os_string_from_bytes(raw_path));
    repo.write_bytes(&path, b"content\n");
    repo.git_add_paths(&[path.as_path()]);

    let command = recording_command(&repo, &probe, "nonutf8.args");
    write_config(&repo, &[("**/*.rs", command)]);
    repo.run_stagecraft(&[])
        .assert_success("stagecraft with non-UTF-8 path");

    let actual = recorded_file_args(&repo, "nonutf8.args");
    let expected = vec![os_string_from_bytes(raw_path)];
    assert_eq!(actual, expected);
}
