use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;

use crate::error::{Result, StagecraftError};
use crate::glob::{compile_glob, CompiledGlob};
use crate::path_bytes::GitPath;

const LAYER_CONFIG_CANDIDATES: &[(&str, ConfigFormat)] = &[
    (".lintstagedrc", ConfigFormat::Json),
    (".lintstagedrc.json", ConfigFormat::Json),
    (".lintstagedrc.toml", ConfigFormat::Toml),
    ("lint-staged.config.json", ConfigFormat::Json),
    ("lint-staged.config.toml", ConfigFormat::Toml),
];

/// Format used by a discovered or explicitly selected configuration file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFormat {
    /// JSON configuration or `.lintstagedrc` JSON file.
    Json,
    /// TOML configuration file.
    Toml,
    /// Top-level `lint-staged` field in `package.json`.
    PackageJson,
}

impl ConfigFormat {
    /// Returns a short human-readable name for diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::PackageJson => "package.json",
        }
    }
}

/// Identifies the file and field from which configuration was loaded.
#[derive(Debug, Clone)]
pub struct ConfigSource {
    path: PathBuf,
    format: ConfigFormat,
    package_field: bool,
}

impl ConfigSource {
    fn new(path: PathBuf, format: ConfigFormat, package_field: bool) -> Self {
        Self {
            path,
            format,
            package_field,
        }
    }

    /// Returns the configuration file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the configuration format.
    pub const fn format(&self) -> ConfigFormat {
        self.format
    }

    /// Returns whether the configuration came from the `lint-staged` field.
    pub const fn is_package_field(&self) -> bool {
        self.package_field
    }
}

impl fmt::Display for ConfigSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.package_field {
            write!(
                formatter,
                "{} (top-level \"lint-staged\" field)",
                self.path.display()
            )
        } else {
            write!(
                formatter,
                "{} ({})",
                self.path.display(),
                self.format.label()
            )
        }
    }
}

/// One glob pattern and its ordered command list.
#[derive(Debug)]
pub struct GlobGroup {
    pattern: String,
    glob: CompiledGlob,
    commands: Vec<String>,
}

impl GlobGroup {
    /// Returns the original configured glob text.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// Returns the normalized glob text.
    pub fn normalized_pattern(&self) -> &str {
        self.glob.normalized()
    }

    /// Returns the compiled glob matcher.
    pub fn glob(&self) -> &CompiledGlob {
        &self.glob
    }

    /// Returns the ordered commands configured for this glob.
    pub fn commands(&self) -> &[String] {
        &self.commands
    }

    /// Matches a repository-relative Git path against this group's glob.
    pub fn matches(&self, path: &GitPath) -> Result<bool> {
        self.glob.is_match(path)
    }

    /// Matches raw Git path bytes against this group's glob.
    pub fn matches_bytes(&self, path: &[u8]) -> Result<bool> {
        self.glob.is_match_bytes(path)
    }
}

/// Validated configuration with glob groups retained in file key order.
#[derive(Debug)]
pub struct Config {
    groups: Vec<GlobGroup>,
    concurrent: bool,
}

impl Config {
    /// Returns whether independent glob groups may run concurrently.
    pub const fn concurrent(&self) -> bool {
        self.concurrent
    }

    /// Returns glob groups in configuration key order.
    pub fn groups(&self) -> &[GlobGroup] {
        &self.groups
    }

    /// Returns the number of configured glob groups.
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    /// Returns whether no glob groups are configured.
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Consumes the configuration and returns its glob groups in key order.
    pub fn into_groups(self) -> Vec<GlobGroup> {
        self.groups
    }

    /// Consumes the configuration and returns its concurrency flag and groups.
    pub fn into_parts(self) -> (bool, Vec<GlobGroup>) {
        (self.concurrent, self.groups)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            concurrent: true,
        }
    }
}

/// Result of configuration discovery or explicit configuration loading.
#[derive(Debug)]
pub struct LoadedConfig {
    config: Config,
    source: Option<ConfigSource>,
}

impl LoadedConfig {
    fn empty() -> Self {
        Self {
            config: Config::default(),
            source: None,
        }
    }

    fn with_source(config: Config, source: ConfigSource) -> Self {
        Self {
            config,
            source: Some(source),
        }
    }

    /// Returns the validated configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Returns the source, or `None` when no configuration file was found.
    pub fn source(&self) -> Option<&ConfigSource> {
        self.source.as_ref()
    }

    /// Returns the configuration file path when configuration was loaded.
    pub fn source_path(&self) -> Option<&Path> {
        self.source.as_ref().map(|source| source.path())
    }

    /// Returns whether independent glob groups may run concurrently.
    pub const fn concurrent(&self) -> bool {
        self.config.concurrent()
    }

    /// Returns configured glob groups in key order.
    pub fn groups(&self) -> &[GlobGroup] {
        self.config.groups()
    }

    /// Consumes this wrapper and returns the validated configuration.
    pub fn into_config(self) -> Config {
        self.config
    }

    /// Consumes this wrapper and returns both the configuration and source.
    pub fn into_parts(self) -> (Config, Option<ConfigSource>) {
        (self.config, self.source)
    }
}

/// Discovers configuration from `start_dir` upward to and including `git_root`.
///
/// At each directory the candidates are checked in the SPEC-defined order:
/// `package.json`'s `lint-staged` field, `.lintstagedrc`,
/// `.lintstagedrc.json`, `.lintstagedrc.toml`, `lint-staged.config.json`,
/// and `lint-staged.config.toml`.
pub fn discover_config(start_dir: &Path, git_root: &Path) -> Result<LoadedConfig> {
    let start = canonical_directory(start_dir, "starting directory")?;
    let root = canonical_directory(git_root, "Git root")?;

    if !start.starts_with(&root) {
        return Err(StagecraftError::git(format!(
            "starting directory {} is outside Git root {}",
            start.display(),
            root.display()
        )));
    }

    let mut current = start;

    loop {
        if let Some(loaded) = load_config_in_layer(&current)? {
            return Ok(loaded);
        }

        if current == root {
            break;
        }

        if !current.pop() || !current.starts_with(&root) {
            return Err(StagecraftError::git(format!(
                "failed to walk from {} to Git root {} while discovering configuration",
                start_dir.display(),
                git_root.display()
            )));
        }
    }

    Ok(LoadedConfig::empty())
}

/// Alias for [`discover_config`].
pub fn load_config(start_dir: &Path, git_root: &Path) -> Result<LoadedConfig> {
    discover_config(start_dir, git_root)
}

/// Loads only the explicitly specified configuration file without fallback.
///
/// Relative paths are resolved against the process's current working directory.
pub fn load_explicit_config(path: &Path) -> Result<LoadedConfig> {
    let resolved_path = make_absolute_path(path)?;
    let format = explicit_config_format(&resolved_path)?;
    let content = read_optional_config_file(&resolved_path)?.ok_or_else(|| {
        StagecraftError::config(format!(
            "specified configuration file does not exist: {}",
            resolved_path.display()
        ))
    })?;

    let (config, package_field) = match format {
        ConfigFormat::Json => (parse_json_config(&content, &resolved_path)?, false),
        ConfigFormat::Toml => (parse_toml_config(&content, &resolved_path)?, false),
        ConfigFormat::PackageJson => {
            let config = parse_package_json(&content, &resolved_path)?.ok_or_else(|| {
                StagecraftError::config(format!(
                    "{} does not contain a top-level \"lint-staged\" field",
                    resolved_path.display()
                ))
            })?;
            (config, true)
        }
    };

    let source = ConfigSource::new(resolved_path, format, package_field);
    Ok(LoadedConfig::with_source(config, source))
}

/// Alias for [`load_explicit_config`].
pub fn load_config_file(path: &Path) -> Result<LoadedConfig> {
    load_explicit_config(path)
}

fn canonical_directory(path: &Path, label: &str) -> Result<PathBuf> {
    let canonical = fs::canonicalize(path).map_err(|error| {
        StagecraftError::git(format!(
            "failed to resolve {label} {}: {error}",
            path.display()
        ))
        .with_source(error)
    })?;

    let metadata = fs::metadata(&canonical).map_err(|error| {
        StagecraftError::git(format!(
            "failed to inspect {label} {}: {error}",
            canonical.display()
        ))
        .with_source(error)
    })?;

    if !metadata.is_dir() {
        return Err(StagecraftError::git(format!(
            "{label} is not a directory: {}",
            canonical.display()
        )));
    }

    Ok(canonical)
}

fn make_absolute_path(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }

    let current_dir = std::env::current_dir().map_err(|error| {
        StagecraftError::config(format!(
            "failed to determine current directory for configuration path {}: {error}",
            path.display()
        ))
        .with_source(error)
    })?;

    Ok(current_dir.join(path))
}

fn explicit_config_format(path: &Path) -> Result<ConfigFormat> {
    if path.file_name() == Some(OsStr::new("package.json")) {
        return Ok(ConfigFormat::PackageJson);
    }

    if path.file_name() == Some(OsStr::new(".lintstagedrc")) {
        return Ok(ConfigFormat::Json);
    }

    match path.extension().and_then(OsStr::to_str) {
        Some(extension) if extension.eq_ignore_ascii_case("toml") => Ok(ConfigFormat::Toml),
        Some(extension) if extension.eq_ignore_ascii_case("json") => Ok(ConfigFormat::Json),
        Some(extension) if is_unsupported_extension(extension) => {
            Err(StagecraftError::config(format!(
                "unsupported configuration format for {}: .{} files are not supported",
                path.display(),
                extension
            )))
        }
        Some(_) | None => Ok(ConfigFormat::Json),
    }
}

fn is_unsupported_extension(extension: &str) -> bool {
    const UNSUPPORTED: &[&str] = &[
        "yaml", "yml", "js", "cjs", "mjs", "jsx", "ts", "cts", "mts", "tsx", "json5", "jsonc",
    ];

    UNSUPPORTED
        .iter()
        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

fn load_config_in_layer(layer: &Path) -> Result<Option<LoadedConfig>> {
    let package_path = layer.join("package.json");

    if let Some(content) = read_optional_config_file(&package_path)? {
        if let Some(config) = parse_package_json(&content, &package_path)? {
            let source = ConfigSource::new(package_path, ConfigFormat::PackageJson, true);
            return Ok(Some(LoadedConfig::with_source(config, source)));
        }
    }

    for &(file_name, format) in LAYER_CONFIG_CANDIDATES {
        let path = layer.join(file_name);

        if let Some(content) = read_optional_config_file(&path)? {
            let config = parse_standalone_config(&content, &path, format)?;
            let source = ConfigSource::new(path, format, false);
            return Ok(Some(LoadedConfig::with_source(config, source)));
        }
    }

    Ok(None)
}

fn parse_standalone_config(content: &str, path: &Path, format: ConfigFormat) -> Result<Config> {
    match format {
        ConfigFormat::Json => parse_json_config(content, path),
        ConfigFormat::Toml => parse_toml_config(content, path),
        ConfigFormat::PackageJson => Err(StagecraftError::config(format!(
            "internal configuration error: package.json format requested for standalone file {}",
            path.display()
        ))),
    }
}

fn parse_json_config(content: &str, path: &Path) -> Result<Config> {
    let raw: RawConfig = serde_json::from_str(content).map_err(|error| {
        StagecraftError::config(format!(
            "invalid JSON in configuration file {}: {error}",
            path.display()
        ))
    })?;

    raw.into_config()
        .map_err(|error| error.with_context(format!("invalid configuration in {}", path.display())))
}

fn parse_toml_config(content: &str, path: &Path) -> Result<Config> {
    reject_toml_comments(content, path)?;

    let raw: RawConfig = toml::from_str(content).map_err(|error| {
        StagecraftError::config(format!(
            "invalid TOML in configuration file {}: {error}",
            path.display()
        ))
    })?;

    raw.into_config()
        .map_err(|error| error.with_context(format!("invalid configuration in {}", path.display())))
}

fn reject_toml_comments(content: &str, path: &Path) -> Result<()> {
    let bytes = content.as_bytes();
    let mut index = 0usize;

    while index < bytes.len() {
        match bytes[index] {
            b'#' => {
                return Err(StagecraftError::config(format!(
                    "comments are not allowed in TOML configuration file {}",
                    path.display()
                )));
            }
            b'"' => {
                if starts_with_three_quotes(bytes, index, b'"') {
                    index = skip_multiline_basic_string(bytes, index + 3);
                } else {
                    index = skip_basic_string(bytes, index + 1);
                }
            }
            b'\'' => {
                if starts_with_three_quotes(bytes, index, b'\'') {
                    index = skip_multiline_literal_string(bytes, index + 3);
                } else {
                    index = skip_literal_string(bytes, index + 1);
                }
            }
            _ => index += 1,
        }
    }

    Ok(())
}

fn starts_with_three_quotes(bytes: &[u8], index: usize, quote: u8) -> bool {
    index + 2 < bytes.len()
        && bytes[index] == quote
        && bytes[index + 1] == quote
        && bytes[index + 2] == quote
}

fn skip_basic_string(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                index += 1;
                if index < bytes.len() {
                    index += 1;
                }
            }
            b'"' => return index + 1,
            _ => index += 1,
        }
    }

    bytes.len()
}

fn skip_multiline_basic_string(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                index += 1;
                if index < bytes.len() {
                    index += 1;
                }
            }
            b'"' => {
                let start = index;
                while index < bytes.len() && bytes[index] == b'"' {
                    index += 1;
                }
                if index - start >= 3 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }

    bytes.len()
}

fn skip_literal_string(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            return index + 1;
        }
        index += 1;
    }

    bytes.len()
}

fn skip_multiline_literal_string(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            let start = index;
            while index < bytes.len() && bytes[index] == b'\'' {
                index += 1;
            }
            if index - start >= 3 {
                return index;
            }
        } else {
            index += 1;
        }
    }

    bytes.len()
}

fn parse_package_json(content: &str, path: &Path) -> Result<Option<Config>> {
    let package: PackageJson = serde_json::from_str(content).map_err(|error| {
        StagecraftError::config(format!(
            "invalid JSON in package file {}: {error}",
            path.display()
        ))
    })?;

    match package.lint_staged {
        None => Ok(None),
        Some(raw) => raw.into_config().map(Some).map_err(|error| {
            error.with_context(format!(
                "invalid \"lint-staged\" field in {}",
                path.display()
            ))
        }),
    }
}

fn read_optional_config_file(path: &Path) -> Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => {
            let content = String::from_utf8(bytes).map_err(|error| {
                StagecraftError::config(format!(
                    "configuration file {} is not valid UTF-8: {error}",
                    path.display()
                ))
            })?;
            Ok(Some(content))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(StagecraftError::config(format!(
            "failed to read configuration file {}: {error}",
            path.display()
        ))),
    }
}

struct RawConfig {
    groups: Vec<(String, Vec<String>)>,
    concurrent: bool,
}

impl RawConfig {
    fn into_config(self) -> Result<Config> {
        let mut groups = Vec::with_capacity(self.groups.len());

        for (pattern, commands) in self.groups {
            let glob = compile_glob(&pattern)
                .map_err(|error| error.with_context(format!("invalid glob key {pattern:?}")))?;

            groups.push(GlobGroup {
                pattern,
                glob,
                commands,
            });
        }

        Ok(Config {
            groups,
            concurrent: self.concurrent,
        })
    }
}

impl<'de> Deserialize<'de> for RawConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(RawConfigVisitor)
    }
}

struct RawConfigVisitor;

impl<'de> Visitor<'de> for RawConfigVisitor {
    type Value = RawConfig;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "a configuration object mapping glob patterns to command strings or command arrays",
        )
    }

    fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut seen = HashSet::new();
        let mut groups = Vec::new();
        let mut concurrent = None;

        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.clone()) {
                return Err(de::Error::custom(format!(
                    "duplicate configuration key {key:?}"
                )));
            }

            if key == "concurrent" {
                let value = map.next_value::<bool>()?;
                concurrent = Some(value);
            } else {
                let commands = map.next_value::<CommandList>()?;
                groups.push((key, commands.0));
            }
        }

        Ok(RawConfig {
            groups,
            concurrent: concurrent.unwrap_or(true),
        })
    }
}

struct CommandList(Vec<String>);

impl<'de> Deserialize<'de> for CommandList {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(CommandListVisitor)
    }
}

struct CommandListVisitor;

impl<'de> Visitor<'de> for CommandListVisitor {
    type Value = CommandList;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "a non-empty command string or a non-empty array of non-empty command strings",
        )
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        validate_command_text(value)?;
        Ok(CommandList(vec![value.to_owned()]))
    }

    fn visit_string<E>(self, value: String) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        validate_command_text(&value)?;
        Ok(CommandList(vec![value]))
    }

    fn visit_seq<A>(self, mut sequence: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut commands = Vec::new();

        while let Some(command) = sequence.next_element::<String>()? {
            validate_command_text(&command)?;
            commands.push(command);
        }

        if commands.is_empty() {
            return Err(de::Error::custom("command array must not be empty"));
        }

        Ok(CommandList(commands))
    }
}

fn validate_command_text<E>(command: &str) -> std::result::Result<(), E>
where
    E: de::Error,
{
    if command.trim().is_empty() {
        return Err(E::custom("command string must not be empty"));
    }

    Ok(())
}

struct PackageJson {
    lint_staged: Option<RawConfig>,
}

impl<'de> Deserialize<'de> for PackageJson {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(PackageJsonVisitor)
    }
}

struct PackageJsonVisitor;

impl<'de> Visitor<'de> for PackageJsonVisitor {
    type Value = PackageJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object representing package.json")
    }

    fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut lint_staged = None;

        while let Some(key) = map.next_key::<String>()? {
            if key == "lint-staged" {
                if lint_staged.is_some() {
                    return Err(de::Error::custom(
                        "duplicate top-level \"lint-staged\" field in package.json",
                    ));
                }

                lint_staged = Some(map.next_value::<RawConfig>()?);
            } else {
                let _: IgnoredAny = map.next_value()?;
            }
        }

        Ok(PackageJson { lint_staged })
    }
}
