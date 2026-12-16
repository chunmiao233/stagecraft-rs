mod common;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use common::{Probe, TestRepo};

fn write_json(repo: &TestRepo, relative: &str, value: &serde_json::Value) {
    let serialized = serde_json::to_string_pretty(value).expect("serialize test configuration");
    repo.write_text(relative, &serialized);
}

fn write_toml_command_config(repo: &TestRepo, relative: &str, command: &str) {
    let quoted = serde_json::to_string(command).expect("serialize TOML command string");
    repo.write_text(relative, &format!("\"*.txt\" = {quoted}\n"));
}

fn marker_command(probe: &Probe, marker_relative: &str) -> String {
    probe.command_with(&["--create", marker_relative])
}

fn marker(repo: &TestRepo, probe: &Probe, name: &str) -> (String, PathBuf) {
    let relative = repo.scratch_relative(name);
    let command = marker_command(probe, &relative);
    let path = repo.scratch_path(name);
    (command, path)
}

fn remove_if_present(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => panic!("failed to remove {:?}: {}", path, error),
    }
}

fn check_priority(repo: &TestRepo, markers: &[PathBuf], expected_index: usize, label: &str) {
    for marker in markers {
        remove_if_present(marker);
    }

    repo.run_stagecraft(&[]).assert_success(label);

    for (index, marker) in markers.iter().enumerate() {
        assert_eq!(
            marker.is_file(),
            index == expected_index,
            "marker {:?} had an unexpected state during {}",
            marker,
            label
        );
    }
}

#[test]
fn package_json_field_wins_and_removal_falls_back_to_json_config() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("config-discovery-priority");

    let (package_command, package_marker) = marker(&repo, &probe, "package-marker");
    let (json_command, json_marker) = marker(&repo, &probe, "lintstagedrc-marker");

    let package_with_field = serde_json::json!({
        "name": "config-discovery-test",
        "private": true,
        "lint-staged": {
            "*.txt": package_command,
        },
    });
    write_json(&repo, "package.json", &package_with_field);

    let json_config = serde_json::json!({"*.txt": json_command});
    write_json(&repo, ".lintstagedrc.json", &json_config);

    repo.write_text("target.txt", "staged\n");
    repo.git_add_paths(&["target.txt"]);

    repo.run_stagecraft(&[])
        .assert_success("run with package.json lint-staged");

    assert!(
        package_marker.is_file(),
        "command from package.json lint-staged field did not run"
    );
    assert!(
        !json_marker.exists(),
        ".lintstagedrc.json ran even though package.json lint-staged exists"
    );

    remove_if_present(&package_marker);

    let package_without_field = serde_json::json!({
        "name": "config-discovery-test",
        "private": true,
    });
    write_json(&repo, "package.json", &package_without_field);

    repo.run_stagecraft(&[])
        .assert_success("run after removing package.json lint-staged field");

    assert!(
        !package_marker.exists(),
        "package.json lint-staged command ran after its field was removed"
    );
    assert!(
        json_marker.is_file(),
        ".lintstagedrc.json command did not run after package.json field removal"
    );
}

#[test]
fn subdirectory_config_is_found_before_repository_root_config() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("config-discovery-subdir");

    let (root_command, root_marker) = marker(&repo, &probe, "root-marker");
    let (nested_command, nested_marker) = marker(&repo, &probe, "nested-marker");

    let root_config = serde_json::json!({"nested/*.txt": root_command});
    write_json(&repo, ".lintstagedrc.json", &root_config);

    let nested_config = serde_json::json!({"nested/*.txt": nested_command});
    write_json(&repo, "nested/.lintstagedrc.json", &nested_config);

    repo.write_text("nested/target.txt", "staged\n");
    repo.git_add_paths(&["nested/target.txt"]);

    repo.run_stagecraft_in(Path::new("nested"), &[])
        .assert_success("run from nested directory");

    assert!(
        nested_marker.is_file(),
        "nearest nested configuration command did not run"
    );
    assert!(
        !root_marker.exists(),
        "repository root configuration ran before the nested configuration"
    );

    remove_if_present(&nested_marker);

    repo.run_stagecraft(&[])
        .assert_success("run from repository root");

    assert!(
        root_marker.is_file(),
        "repository root configuration command did not run from the root"
    );
    assert!(
        !nested_marker.exists(),
        "nested configuration command ran when invoked from the repository root"
    );
}

#[test]
fn explicit_config_failure_does_not_fall_back_to_auto_discovery() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("config-discovery-explicit");

    let (auto_command, auto_marker) = marker(&repo, &probe, "auto-discovery-marker");
    let auto_config = serde_json::json!({"*.txt": auto_command});
    write_json(&repo, ".lintstagedrc.json", &auto_config);

    repo.write_text("target.txt", "staged\n");
    repo.git_add_paths(&["target.txt"]);

    repo.run_stagecraft(&["--config", "missing-config.json"])
        .assert_code(2, "missing explicit configuration");
    assert!(
        !auto_marker.exists(),
        "auto-discovered configuration ran after missing --config file"
    );

    repo.write_text("invalid-config.json", "{ this is not valid JSON");
    repo.run_stagecraft(&["--config", "invalid-config.json"])
        .assert_code(2, "invalid explicit configuration");
    assert!(
        !auto_marker.exists(),
        "auto-discovered configuration ran after invalid --config file"
    );
}

#[test]
fn all_six_same_layer_candidates_follow_priority_order() {
    let repo = TestRepo::new();
    let probe = repo.compile_generic_probe("config-discovery-six-candidates");

    let (package_command, package_marker) = marker(&repo, &probe, "priority-package");
    let (rc_command, rc_marker) = marker(&repo, &probe, "priority-lintstagedrc");
    let (rc_json_command, rc_json_marker) = marker(&repo, &probe, "priority-lintstagedrc-json");
    let (rc_toml_command, rc_toml_marker) = marker(&repo, &probe, "priority-lintstagedrc-toml");
    let (config_json_command, config_json_marker) =
        marker(&repo, &probe, "priority-lint-staged-config-json");
    let (config_toml_command, config_toml_marker) =
        marker(&repo, &probe, "priority-lint-staged-config-toml");

    let markers = vec![
        package_marker,
        rc_marker,
        rc_json_marker,
        rc_toml_marker,
        config_json_marker,
        config_toml_marker,
    ];

    let package_with_field = serde_json::json!({
        "name": "config-priority-test",
        "lint-staged": {
            "*.txt": package_command,
        },
    });
    write_json(&repo, "package.json", &package_with_field);
    write_json(
        &repo,
        ".lintstagedrc",
        &serde_json::json!({"*.txt": rc_command}),
    );
    write_json(
        &repo,
        ".lintstagedrc.json",
        &serde_json::json!({"*.txt": rc_json_command}),
    );
    write_toml_command_config(&repo, ".lintstagedrc.toml", &rc_toml_command);
    write_json(
        &repo,
        "lint-staged.config.json",
        &serde_json::json!({"*.txt": config_json_command}),
    );
    write_toml_command_config(&repo, "lint-staged.config.toml", &config_toml_command);

    repo.write_text("target.txt", "staged\n");
    repo.git_add_paths(&["target.txt"]);

    check_priority(&repo, &markers, 0, "package.json lint-staged field");

    write_json(
        &repo,
        "package.json",
        &serde_json::json!({"name": "config-priority-test"}),
    );
    check_priority(&repo, &markers, 1, ".lintstagedrc");

    remove_if_present(&repo.path().join(".lintstagedrc"));
    check_priority(&repo, &markers, 2, ".lintstagedrc.json");

    remove_if_present(&repo.path().join(".lintstagedrc.json"));
    check_priority(&repo, &markers, 3, ".lintstagedrc.toml");

    remove_if_present(&repo.path().join(".lintstagedrc.toml"));
    check_priority(&repo, &markers, 4, "lint-staged.config.json");

    remove_if_present(&repo.path().join("lint-staged.config.json"));
    check_priority(&repo, &markers, 5, "lint-staged.config.toml");
}
