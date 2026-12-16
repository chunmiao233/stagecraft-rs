mod common;

use std::path::Path;

use common::TestRepo;

fn json_config(pattern: &str, command: &str) -> String {
    let mut map = serde_json::Map::new();
    map.insert(
        pattern.to_owned(),
        serde_json::Value::String(command.to_owned()),
    );
    serde_json::Value::Object(map).to_string()
}

fn has_number_followed_by_time_unit(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0usize;

    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }

        index += 1;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }

        let rest = &text[index..];
        for unit in [
            "milliseconds",
            "millisecond",
            "microseconds",
            "microsecond",
            "seconds",
            "second",
            "secs",
            "sec",
            "ms",
            "µs",
            "μs",
            "us",
            "ns",
            "s",
        ] {
            if let Some(after) = rest.strip_prefix(unit) {
                let boundary = after
                    .chars()
                    .next()
                    .map_or(true, |character| !character.is_ascii_alphanumeric());
                if boundary {
                    return true;
                }
            }
        }
    }

    false
}

fn has_timing_indicator(text: &str) -> bool {
    let lower = text.to_lowercase();
    for keyword in [
        "duration",
        "elapsed",
        "took",
        "timing",
        "finished in",
        "time:",
        "time=",
        "耗时",
        "用时",
    ] {
        if lower.contains(keyword) {
            return true;
        }
    }

    has_number_followed_by_time_unit(&lower)
}

#[test]
fn help_and_version_succeed() {
    let repo = TestRepo::new();

    let help = repo.run_stagecraft(&["--help"]);
    help.assert_code(0, "stagecraft-rs --help");
    let help_text = format!("{}{}", help.stdout_text(), help.stderr_text());
    for required in [
        "stagecraft-rs",
        "--config",
        "--cwd",
        "--debug",
        "--version",
        "--help",
    ] {
        assert!(
            help_text.contains(required),
            "help output did not contain {:?}:\n{}",
            required,
            help_text
        );
    }

    let version = repo.run_stagecraft(&["--version"]);
    version.assert_code(0, "stagecraft-rs --version");
    let version_text = format!("{}{}", version.stdout_text(), version.stderr_text());
    assert!(
        version_text.contains(env!("CARGO_PKG_VERSION")),
        "version output did not contain package version {}:\n{}",
        env!("CARGO_PKG_VERSION"),
        version_text
    );
}

#[test]
fn invalid_cli_usage_exits_with_code_two_and_does_not_run_tasks() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let marker = repo.scratch_relative("invalid-cli-marker");
    let command = probe.command_with(&["--create", marker.as_str()]);

    repo.write_text(".lintstagedrc.json", &json_config("*.txt", &command));
    repo.write_text("tracked.txt", "content\n");
    repo.git_add_paths(&["tracked.txt"]);

    let cases: [&[&str]; 4] = [
        &["--definitely-unknown"],
        &["--config"],
        &["--cwd"],
        &["unexpected-positional"],
    ];

    for args in cases {
        let output = repo.run_stagecraft(args);
        output.assert_code(2, &format!("invalid invocation {:?}", args));
        assert!(
            !repo.exists(marker.as_str()),
            "task command ran despite invalid invocation {:?}",
            args
        );
        assert!(
            !output.stderr.is_empty(),
            "invalid invocation {:?} produced no diagnostic",
            args
        );
    }
}

#[test]
fn cwd_is_resolved_relative_to_invocation_directory_and_drives_discovery() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let nested_marker = repo.scratch_relative("nested-cwd-marker");
    let root_marker = repo.scratch_relative("root-cwd-marker");
    let nested_command = probe.command_with(&["--create", nested_marker.as_str()]);
    let root_command = probe.command_with(&["--create", root_marker.as_str()]);

    repo.write_text(
        ".lintstagedrc.json",
        &json_config("**/*.txt", &root_command),
    );
    repo.write_text(
        "nested/.lintstagedrc.json",
        &json_config("**/*.txt", &nested_command),
    );
    repo.write_text("nested/file.txt", "payload\n");
    repo.git_add_paths(&["nested/file.txt"]);

    let output = repo.run_stagecraft(&["--cwd", "nested"]);
    output.assert_code(0, "stagecraft-rs --cwd nested");
    assert!(
        repo.exists(nested_marker.as_str()),
        "--cwd did not select the configuration in the requested directory"
    );
    assert!(
        !repo.exists(root_marker.as_str()),
        "--cwd unexpectedly used the repository-root configuration"
    );
}

#[test]
fn config_path_is_resolved_relative_to_invocation_directory_and_disables_fallback() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let custom_marker = repo.scratch_relative("custom-config-marker");
    let fallback_marker = repo.scratch_relative("fallback-config-marker");
    let custom_command = probe.command_with(&["--create", custom_marker.as_str()]);
    let fallback_command = probe.command_with(&["--create", fallback_marker.as_str()]);

    repo.write_text(
        ".lintstagedrc.json",
        &json_config("*.txt", &fallback_command),
    );
    repo.write_text("nested/custom.json", &json_config("*.txt", &custom_command));
    repo.write_text("root.txt", "payload\n");
    repo.git_add_paths(&["root.txt"]);

    let output = repo.run_stagecraft_in(Path::new("nested"), &["--config", "custom.json"]);
    output.assert_code(0, "stagecraft-rs --config custom.json");
    assert!(
        repo.exists(custom_marker.as_str()),
        "--config did not resolve the requested file relative to the current directory"
    );
    assert!(
        !repo.exists(fallback_marker.as_str()),
        "--config unexpectedly also used an automatically discovered configuration"
    );

    let missing = repo.run_stagecraft_in(Path::new("nested"), &["--config", "missing.json"]);
    missing.assert_code(2, "stagecraft-rs --config missing.json");
    assert!(
        !repo.exists(fallback_marker.as_str()),
        "missing explicit configuration unexpectedly fell back to automatic discovery"
    );
}

#[test]
fn debug_reports_config_files_commands_and_timing_without_environment_values() {
    let repo = TestRepo::new();
    let probe = repo.generic_probe();
    let marker = repo.scratch_relative("debug-marker");
    let command = probe.command_with(&["--create", marker.as_str()]);

    repo.write_text(".lintstagedrc.json", &json_config("*.txt", &command));
    repo.write_text("secret.txt", "payload\n");
    repo.git_add_paths(&["secret.txt"]);

    let secret_value = "stagecraft-env-leak-sentinel-7f3a9c2e5b1d4a80";
    let output = repo.run_stagecraft_with_env(
        Path::new("."),
        &["--debug"],
        &[("STAGECRAFT_CLI_TEST_SECRET", secret_value)],
    );
    output.assert_code(0, "stagecraft-rs --debug");
    assert!(
        repo.exists(marker.as_str()),
        "debug task command did not execute"
    );

    let stdout = output.stdout_text();
    let stderr = output.stderr_text();

    assert!(
        stderr.contains(".lintstagedrc.json"),
        "debug stderr did not report the configuration source:\n{}",
        stderr
    );
    assert!(
        stderr.contains("secret.txt"),
        "debug stderr did not report the matched file:\n{}",
        stderr
    );
    assert!(
        stderr.contains("probe"),
        "debug stderr did not report the executed command executable:\n{}",
        stderr
    );
    assert!(
        stderr.contains("--create"),
        "debug stderr did not report the executed command arguments:\n{}",
        stderr
    );
    assert!(
        has_timing_indicator(&stderr),
        "debug stderr did not report elapsed time:\n{}",
        stderr
    );
    assert!(
        !stdout.contains(secret_value),
        "debug stdout leaked an environment variable value"
    );
    assert!(
        !stderr.contains(secret_value),
        "debug stderr leaked an environment variable value"
    );
}
