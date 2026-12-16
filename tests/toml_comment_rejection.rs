mod common;

use common::TestRepo;

#[test]
fn toml_comments_are_rejected_outside_strings_but_allowed_inside_strings() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("toml-comment-check");

    let accepted_marker = repo.scratch_relative("hash#marker");
    let accepted_command = probe.command_with(&["--create", accepted_marker.as_str()]);
    let accepted_string =
        serde_json::to_string(&accepted_command).expect("serialize TOML command string");

    repo.write_text(
        ".lintstagedrc.toml",
        &format!("\"*.txt\" = {accepted_string}\n"),
    );
    repo.write_text("target.txt", "staged\n");
    repo.git_add_paths(&["target.txt"]);

    repo.run_stagecraft(&[])
        .assert_success("TOML string containing #");
    assert!(
        repo.exists(accepted_marker.as_str()),
        "# inside a TOML string must not be treated as a comment"
    );

    let rejected_marker = repo.scratch_relative("toml-comment-rejected-marker");
    let rejected_command = probe.command_with(&["--create", rejected_marker.as_str()]);
    let rejected_string =
        serde_json::to_string(&rejected_command).expect("serialize TOML command string");

    repo.write_text(
        ".lintstagedrc.toml",
        &format!("\"*.txt\" = {rejected_string} # comments are forbidden\n"),
    );

    repo.run_stagecraft(&[])
        .assert_code(2, "TOML comment rejection");
    assert!(
        !repo.exists(rejected_marker.as_str()),
        "task command ran despite a TOML comment in configuration"
    );
}
