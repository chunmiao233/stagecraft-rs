mod common;

use common::{Probe, TestRepo};
use serde_json::{Map, Value};

fn staged_repo() -> (TestRepo, Probe) {
    let repo = TestRepo::new();
    repo.write_text("target.txt", "target\n");
    repo.git_add_paths(&["target.txt"]);
    let probe = repo.generic_probe();
    (repo, probe)
}

fn marker_and_command(repo: &TestRepo, probe: &Probe, marker_name: &str) -> (String, String) {
    let marker = repo.scratch_relative(marker_name);
    let command = probe.command_with(&["--create", marker.as_str()]);
    (marker, command)
}

fn json_quote(value: &str) -> String {
    serde_json::to_string(value).expect("serialize JSON")
}

fn json_config(pattern: &str, value: Value) -> String {
    let mut map = Map::new();
    map.insert(pattern.to_owned(), value);
    Value::Object(map).to_string()
}

fn json_config_with_extra(
    pattern: &str,
    value: Value,
    extra_key: &str,
    extra_value: Value,
) -> String {
    let mut map = Map::new();
    map.insert(pattern.to_owned(), value);
    map.insert(extra_key.to_owned(), extra_value);
    Value::Object(map).to_string()
}

fn assert_rejected(
    repo: &TestRepo,
    label: &str,
    config_name: &str,
    contents: &str,
    command_marker: Option<&str>,
) {
    repo.write_text(config_name, contents);
    let output = repo.run_stagecraft(&["--config", config_name]);
    output.assert_code(2, label);
    if let Some(marker) = command_marker {
        assert!(
            !repo.exists(marker),
            "{}: command unexpectedly ran (marker exists at {})",
            label,
            marker
        );
    }
}

fn reject_config(repo: &TestRepo, label: &str, config_name: &str, contents: &str) {
    assert_rejected(repo, label, config_name, contents, None);
}

fn reject_config_with_marker(
    repo: &TestRepo,
    label: &str,
    config_name: &str,
    contents: &str,
    marker: &str,
) {
    assert_rejected(repo, label, config_name, contents, Some(marker));
}

#[test]
fn accepts_valid_json_and_toml_configs() {
    let (repo, probe) = staged_repo();

    let (json_marker_one, json_command_one) =
        marker_and_command(&repo, &probe, "valid-json-one.marker");
    let (json_marker_two, json_command_two) =
        marker_and_command(&repo, &probe, "valid-json-two.marker");

    let json_value = Value::Array(vec![
        Value::String(json_command_one),
        Value::String(json_command_two),
    ]);
    let json_contents = json_config("*.txt", json_value);
    repo.write_text(".lintstagedrc.json", &json_contents);

    let output = repo.run_stagecraft(&[]);
    output.assert_code(0, "valid JSON config");
    assert!(repo.exists(&json_marker_one));
    assert!(repo.exists(&json_marker_two));

    repo.remove_file(".lintstagedrc.json");

    let (toml_marker, toml_command) = marker_and_command(&repo, &probe, "valid-toml.marker");
    let toml_contents = format!("concurrent = false\n\"*.txt\" = \"{}\"\n", toml_command);
    repo.write_text(".lintstagedrc.toml", &toml_contents);

    let output = repo.run_stagecraft(&[]);
    output.assert_code(0, "valid TOML config");
    assert!(repo.exists(&toml_marker));
}

#[test]
fn rejects_unsupported_and_malformed_config_syntax() {
    let (repo, probe) = staged_repo();

    let (marker, command) = marker_and_command(&repo, &probe, "js.marker");
    let contents = format!(
        "module.exports = {{ \"*.txt\": {} }};\n",
        json_quote(&command)
    );
    reject_config_with_marker(&repo, "JS config", "config.js", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "yaml.marker");
    let contents = format!("\"*.txt\": {}\n", json_quote(&command));
    reject_config_with_marker(&repo, "YAML config", "config.yaml", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "line-comment.marker");
    let contents = format!(
        "{{\n  // comment\n  \"*.txt\": {}\n}}\n",
        json_quote(&command)
    );
    reject_config_with_marker(&repo, "line comment", "line.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "block-comment.marker");
    let contents = format!("{{ /* comment */ \"*.txt\": {} }}\n", json_quote(&command));
    reject_config_with_marker(&repo, "block comment", "block.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "trailing.marker");
    let contents = format!("{{\"*.txt\": {},}}\n", json_quote(&command));
    reject_config_with_marker(&repo, "trailing comma", "broken.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "incomplete.marker");
    let contents = format!("{{\"*.txt\": {}", json_quote(&command));
    reject_config_with_marker(&repo, "short JSON", "short.json", &contents, &marker);
}

#[test]
fn rejects_invalid_globs_and_unknown_top_level_keys() {
    let (repo, probe) = staged_repo();

    #[cfg(windows)]
    let absolute = "C:/target.txt";
    #[cfg(not(windows))]
    let absolute = "/target.txt";

    let patterns = [
        ("extglob", "@(a|b).txt".to_owned()),
        ("brace-numeric", "{1..3}.txt".to_owned()),
        ("leading-negation", "!target.txt".to_owned()),
        ("backslash-separator", "dir\\*.txt".to_owned()),
        ("absolute", absolute.to_owned()),
        ("parent-segment", "dir/../target.txt".to_owned()),
        ("unclosed-class", "[abc".to_owned()),
    ];

    for (label, pattern) in patterns {
        let marker_name = format!("invalid-glob-{}.marker", label);
        let (marker, command) = marker_and_command(&repo, &probe, &marker_name);
        let contents = json_config(&pattern, Value::String(command));
        let config_name = format!("invalid-glob-{}.json", label);
        let case_label = format!("invalid glob pattern {:?}", pattern);
        reject_config_with_marker(&repo, &case_label, &config_name, &contents, &marker);
    }

    let (marker, command) = marker_and_command(&repo, &probe, "unknown.marker");
    let mut unknown = Map::new();
    unknown.insert("nested".to_owned(), Value::Bool(true));
    let contents = json_config_with_extra(
        "*.txt",
        Value::String(command),
        "unknown",
        Value::Object(unknown),
    );
    reject_config_with_marker(&repo, "unknown key", "unknown.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "unknown-toml.marker");
    let contents = format!(
        "\"*.txt\" = {}\n[unknown]\nnested = true\n",
        json_quote(&command)
    );
    reject_config_with_marker(&repo, "unknown TOML", "unknown.toml", &contents, &marker);
}

#[test]
fn rejects_invalid_config_value_types() {
    let (repo, probe) = staged_repo();

    let contents = json_config("*.txt", Value::from(42));
    reject_config(&repo, "numeric command", "numeric.json", &contents);

    let contents = json_config("*.txt", Value::Bool(true));
    reject_config(&repo, "boolean command", "boolean.json", &contents);

    let contents = json_config("*.txt", Value::Null);
    reject_config(&repo, "null command", "null.json", &contents);

    let contents = json_config("*.txt", Value::Array(Vec::new()));
    reject_config(&repo, "empty array", "empty-array.json", &contents);

    let contents = json_config("*.txt", Value::String(String::new()));
    reject_config(&repo, "empty string", "empty-string.json", &contents);

    let contents = json_config("*.txt", Value::String("   ".to_owned()));
    reject_config(&repo, "blank command", "blank-command.json", &contents);

    reject_config(&repo, "array root", "root-array.json", "[]");

    let contents = r#""not an object""#;
    reject_config(&repo, "string root", "root-string.json", contents);

    let (marker, command) = marker_and_command(&repo, &probe, "array.marker");
    let value = Value::Array(vec![Value::String(command), Value::from(7)]);
    let contents = json_config("*.txt", value);
    reject_config_with_marker(&repo, "array element", "array.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "nested.marker");
    let value = Value::Array(vec![Value::Array(vec![Value::String(command)])]);
    let contents = json_config("*.txt", value);
    reject_config_with_marker(&repo, "nested array", "nested.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "empty-element.marker");
    let value = Value::Array(vec![Value::String(command), Value::String(String::new())]);
    let contents = json_config("*.txt", value);
    reject_config_with_marker(&repo, "empty element", "empty.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "object.marker");
    let mut object = Map::new();
    object.insert("run".to_owned(), Value::String(command));
    let contents = json_config("*.txt", Value::Object(object));
    reject_config_with_marker(&repo, "object command", "object.json", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "concurrent.marker");
    let contents = json_config_with_extra(
        "*.txt",
        Value::String(command),
        "concurrent",
        Value::String("false".to_owned()),
    );
    reject_config_with_marker(&repo, "concurrent", "concurrent.json", &contents, &marker);

    reject_config(&repo, "TOML numeric", "numeric.toml", "\"*.txt\" = 42\n");
    reject_config(&repo, "TOML empty", "empty.toml", "\"*.txt\" = \"\"\n");
    reject_config(&repo, "TOML array", "empty-arr.toml", "\"*.txt\" = []\n");

    let (marker, command) = marker_and_command(&repo, &probe, "toml-concurrent.marker");
    let contents = format!(
        "\"*.txt\" = {}\nconcurrent = \"false\"\n",
        json_quote(&command)
    );
    reject_config_with_marker(&repo, "concurrent", "conc.toml", &contents, &marker);

    let (marker, command) = marker_and_command(&repo, &probe, "toml-array.marker");
    let contents = format!("\"*.txt\" = [{}, 42]\n", json_quote(&command));
    reject_config_with_marker(&repo, "TOML array", "array.toml", &contents, &marker);
}
