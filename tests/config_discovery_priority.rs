mod common;

use std::fs;
use std::path::Path;

use common::TestRepo;

fn json_config(pattern: &str, command: &str) -> String {
    let mut root = serde_json::Map::new();
    root.insert(
        pattern.to_owned(),
        serde_json::Value::String(command.to_owned()),
    );
    serde_json::Value::Object(root).to_string()
}

fn toml_config(pattern: &str, command: &str) -> String {
    let key = serde_json::to_string(pattern).expect("serialize TOML key");
    let value = serde_json::to_string(command).expect("serialize TOML value");
    format!("{key} = {value}\n")
}

fn package_json(config: Option<&str>) -> String {
    let mut root = serde_json::Map::new();
    root.insert(
        "name".to_owned(),
        serde_json::Value::String("stagecraft-discovery-fixture".to_owned()),
    );
    if let Some(config) = config {
        let value: serde_json::Value =
            serde_json::from_str(config).expect("config helper must produce valid JSON");
        root.insert("lint-staged".to_owned(), value);
    }
    serde_json::Value::Object(root).to_string()
}

fn remove_repo_file(repo: &TestRepo, relative: &str) {
    let path = repo.path().join(relative);
    if let Err(error) = fs::remove_file(&path) {
        panic!("failed to remove {}: {}", path.display(), error);
    }
}

#[test]
fn package_field_wins_before_json_candidate_and_falls_through_when_removed() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let package_marker = repo.scratch_relative("package-field-marker");
    let json_marker = repo.scratch_relative("package-fallback-json-marker");
    let package_command = probe.command_with(&["--create", package_marker.as_str()]);
    let json_command = probe.command_with(&["--create", json_marker.as_str()]);

    repo.write_text(
        "package.json",
        &package_json(Some(&json_config("*.txt", &package_command))),
    );
    repo.write_text(".lintstagedrc.json", &json_config("*.txt", &json_command));
    repo.write_text("sample.txt", "payload\n");
    repo.git_add_paths(&["sample.txt"]);

    let first = repo.run_stagecraft(&[]);
    first.assert_success("package.json lint-staged field run");
    assert!(repo.exists(package_marker.as_str()));
    assert!(!repo.exists(json_marker.as_str()));

    repo.write_text("package.json", &package_json(None));
    let second = repo.run_stagecraft(&[]);
    second.assert_success("fallback .lintstagedrc.json run");
    assert!(repo.exists(json_marker.as_str()));
}

#[test]
fn all_six_configuration_candidates_win_in_documented_order() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let marker_names = [
        "priority-package",
        "priority-lintstagedrc",
        "priority-lintstagedrc-json",
        "priority-lintstagedrc-toml",
        "priority-config-json",
        "priority-config-toml",
    ];
    let markers: Vec<String> = marker_names
        .iter()
        .map(|name| repo.scratch_relative(name))
        .collect();
    let commands: Vec<String> = markers
        .iter()
        .map(|marker| probe.command_with(&["--create", marker.as_str()]))
        .collect();

    repo.write_text(
        "package.json",
        &package_json(Some(&json_config("*.txt", &commands[0]))),
    );
    repo.write_text(".lintstagedrc", &json_config("*.txt", &commands[1]));
    repo.write_text(".lintstagedrc.json", &json_config("*.txt", &commands[2]));
    repo.write_text(".lintstagedrc.toml", &toml_config("*.txt", &commands[3]));
    repo.write_text(
        "lint-staged.config.json",
        &json_config("*.txt", &commands[4]),
    );
    repo.write_text(
        "lint-staged.config.toml",
        &toml_config("*.txt", &commands[5]),
    );
    repo.write_text("sample.txt", "payload\n");
    repo.git_add_paths(&["sample.txt"]);

    for winner in 0..markers.len() {
        let output = repo.run_stagecraft(&[]);
        output.assert_success("configuration priority step");
        assert!(
            repo.exists(markers[winner].as_str()),
            "candidate {} did not win at step {}",
            winner,
            winner
        );
        for later in &markers[winner + 1..] {
            assert!(
                !repo.exists(later.as_str()),
                "a lower-priority candidate ran while candidate {} was selected",
                winner
            );
        }

        match winner {
            0 => {
                repo.write_text("package.json", &package_json(None));
            }
            1 => remove_repo_file(&repo, ".lintstagedrc"),
            2 => remove_repo_file(&repo, ".lintstagedrc.json"),
            3 => remove_repo_file(&repo, ".lintstagedrc.toml"),
            4 => remove_repo_file(&repo, "lint-staged.config.json"),
            5 => {}
            _ => unreachable!(),
        }
    }

    for marker in &markers {
        assert!(repo.exists(marker.as_str()));
    }
}

#[test]
fn nested_configuration_wins_over_repository_root_configuration() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let root_marker = repo.scratch_relative("root-config-marker");
    let nested_marker = repo.scratch_relative("nested-config-marker");
    let root_command = probe.command_with(&["--create", root_marker.as_str()]);
    let nested_command = probe.command_with(&["--create", nested_marker.as_str()]);

    repo.write_text(
        ".lintstagedrc.json",
        &json_config("**/*.txt", &root_command),
    );
    repo.write_text(
        "nested/.lintstagedrc.json",
        &json_config("**/*.txt", &nested_command),
    );
    repo.write_text("nested/sample.txt", "payload\n");
    repo.git_add_paths(&["nested/sample.txt"]);

    let output = repo.run_stagecraft_in(Path::new("nested"), &[]);
    output.assert_success("nearest configuration discovery");
    assert!(repo.exists(nested_marker.as_str()));
    assert!(!repo.exists(root_marker.as_str()));
}
