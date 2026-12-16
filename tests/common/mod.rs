#![allow(dead_code)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use tempfile::{Builder as TempDirBuilder, TempDir};

const EMPTY_TREE_HASH: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const TEST_DATE: &str = "@946684800 +0000";

pub type Sha256Digest = [u8; 32];

#[derive(Debug)]
pub struct CommandOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl CommandOutput {
    fn from_output(output: std::process::Output) -> Self {
        Self {
            status: output.status,
            stdout: output.stdout,
            stderr: output.stderr,
        }
    }

    pub fn success(&self) -> bool {
        self.status.success()
    }

    pub fn code(&self) -> Option<i32> {
        self.status.code()
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    pub fn stdout_trimmed(&self) -> String {
        self.stdout_text().trim().to_owned()
    }

    pub fn stderr_trimmed(&self) -> String {
        self.stderr_text().trim().to_owned()
    }

    pub fn assert_success(&self, what: &str) -> &Self {
        if !self.success() {
            panic!(
                "{} failed with exit code {:?}\nstdout:\n{}\nstderr:\n{}",
                what,
                self.code(),
                self.stdout_text(),
                self.stderr_text()
            );
        }
        self
    }

    pub fn assert_failure(&self, what: &str) -> &Self {
        if self.success() {
            panic!(
                "{} unexpectedly succeeded\nstdout:\n{}\nstderr:\n{}",
                what,
                self.stdout_text(),
                self.stderr_text()
            );
        }
        self
    }

    pub fn assert_code(&self, expected: i32, what: &str) -> &Self {
        if self.code() != Some(expected) {
            panic!(
                "{} expected exit code {}, got {:?}\nstdout:\n{}\nstderr:\n{}",
                what,
                expected,
                self.code(),
                self.stdout_text(),
                self.stderr_text()
            );
        }
        self
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

fn sanitize_child_env(command: &mut Command) {
    const REMOVE: &[&str] = &[
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_GLOBAL",
        "GIT_EXTERNAL_DIFF",
        "GIT_DIFF_OPTS",
        "GIT_PAGER",
        "PAGER",
        "GIT_SHALLOW_FILE",
        "GIT_GRAFT_FILE",
        "GIT_REPLACE_REF_BASE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REFLOG_ACTION",
        "GIT_OPTIONAL_LOCKS",
    ];

    for key in REMOVE {
        command.env_remove(key);
    }

    for (key, _) in std::env::vars_os() {
        if let Some(name) = key.to_str() {
            if name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_") {
                command.env_remove(&key);
            }
        }
    }

    command.env("GIT_CONFIG_NOSYSTEM", "1");
    command.env("GIT_CONFIG_GLOBAL", null_device());
    command.env("GIT_ATTR_NOSYSTEM", "1");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GIT_PAGER", "cat");
    command.env("PAGER", "cat");
    command.env("GIT_MERGE_AUTOEDIT", "no");
    command.env("GIT_AUTHOR_NAME", "Stagecraft Tests");
    command.env("GIT_AUTHOR_EMAIL", "stagecraft@example.invalid");
    command.env("GIT_COMMITTER_NAME", "Stagecraft Tests");
    command.env("GIT_COMMITTER_EMAIL", "stagecraft@example.invalid");
    command.env("GIT_AUTHOR_DATE", TEST_DATE);
    command.env("GIT_COMMITTER_DATE", TEST_DATE);
}

pub fn try_run_process(
    cwd: &Path,
    program: &OsStr,
    args: &[OsString],
    envs: &[(OsString, OsString)],
    stdin: Option<&[u8]>,
) -> io::Result<CommandOutput> {
    let mut command = Command::new(program);
    command.current_dir(cwd);
    command.args(args);
    sanitize_child_env(&mut command);

    for (key, value) in envs {
        command.env(key, value);
    }

    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }

    let mut child = command.spawn()?;

    if let Some(input) = stdin {
        if let Some(mut child_stdin) = child.stdin.take() {
            if let Err(error) = child_stdin.write_all(input) {
                drop(child_stdin);
                let _ = child.wait_with_output();
                return Err(error);
            }
        }
    }

    let output = child.wait_with_output()?;
    Ok(CommandOutput::from_output(output))
}

pub fn run_process(
    cwd: &Path,
    program: &OsStr,
    args: &[OsString],
    envs: &[(OsString, OsString)],
    stdin: Option<&[u8]>,
) -> CommandOutput {
    try_run_process(cwd, program, args, envs, stdin).unwrap_or_else(|error| {
        panic!(
            "failed to run {:?} in {:?} with args {:?}: {}",
            program, cwd, args, error
        )
    })
}

pub fn sha256(data: &[u8]) -> Sha256Digest {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn choose(x: u32, y: u32, z: u32) -> u32 {
        (x & y) ^ (!x & z)
    }

    fn majority(x: u32, y: u32, z: u32) -> u32 {
        (x & y) ^ (x & z) ^ (y & z)
    }

    fn big_sigma_0(x: u32) -> u32 {
        x.rotate_right(2) ^ x.rotate_right(13) ^ x.rotate_right(22)
    }

    fn big_sigma_1(x: u32) -> u32 {
        x.rotate_right(6) ^ x.rotate_right(11) ^ x.rotate_right(25)
    }

    fn small_sigma_0(x: u32) -> u32 {
        x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3)
    }

    fn small_sigma_1(x: u32) -> u32 {
        x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10)
    }

    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = Vec::with_capacity(data.len() + 72);
    message.extend_from_slice(data);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in message.chunks_exact(64) {
        let mut schedule = [0u32; 64];

        for index in 0..16 {
            let offset = index * 4;
            schedule[index] = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }

        for index in 16..64 {
            schedule[index] = small_sigma_1(schedule[index - 2])
                .wrapping_add(schedule[index - 7])
                .wrapping_add(small_sigma_0(schedule[index - 15]))
                .wrapping_add(schedule[index - 16]);
        }

        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        let mut f = state[5];
        let mut g = state[6];
        let mut h = state[7];

        for index in 0..64 {
            let temp_1 = h
                .wrapping_add(big_sigma_1(e))
                .wrapping_add(choose(e, f, g))
                .wrapping_add(K[index])
                .wrapping_add(schedule[index]);
            let temp_2 = big_sigma_0(a).wrapping_add(majority(a, b, c));

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp_1);
            d = c;
            c = b;
            b = a;
            a = temp_1.wrapping_add(temp_2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut digest = [0u8; 32];
    for (index, word) in state.iter().enumerate() {
        let offset = index * 4;
        digest[offset..offset + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

pub fn sha256_hex(data: &[u8]) -> String {
    digest_to_hex(&sha256(data))
}

pub fn digest_to_hex(digest: &Sha256Digest) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(64);
    for byte in digest {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}

pub fn file_sha256(path: &Path) -> io::Result<Sha256Digest> {
    Ok(sha256(&fs::read(path)?))
}

pub fn file_sha256_hex(path: &Path) -> io::Result<String> {
    Ok(digest_to_hex(&file_sha256(path)?))
}

fn worktree_file_sha256(root: &Path, relative: &Path) -> Option<Sha256Digest> {
    match fs::read(root.join(relative)) {
        Ok(data) => Some(sha256(&data)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => panic!("failed to hash {:?}: {}", root.join(relative), error),
    }
}

fn assert_safe_relative(path: &Path) {
    assert!(
        !path.is_absolute(),
        "test path must be relative to the temporary repository: {:?}",
        path
    );
    for component in path.components() {
        match component {
            Component::CurDir | Component::Normal(_) => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                panic!("test path escapes the temporary repository: {:?}", path);
            }
        }
    }
}

fn executable_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

fn command_relative_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

#[cfg(unix)]
fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn parse_nul_paths(output: &[u8]) -> Vec<PathBuf> {
    output
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(path_from_git_bytes)
        .collect()
}

#[cfg(unix)]
fn stage_spec(path: &Path) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let bytes = path.as_os_str().as_bytes();
    let mut spec = Vec::with_capacity(bytes.len() + 1);
    spec.push(b':');
    spec.extend_from_slice(bytes);
    OsString::from_vec(spec)
}

#[cfg(not(unix))]
fn stage_spec(path: &Path) -> OsString {
    let normalized = path.to_string_lossy().replace('\\', "/");
    OsString::from(format!(":{}", normalized))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSnapshot {
    pub status_v2: Vec<u8>,
    pub cached_diff_binary: Vec<u8>,
    pub index_bytes: Vec<u8>,
    pub file_sha256: BTreeMap<PathBuf, Option<Sha256Digest>>,
    pub stash_list: Vec<u8>,
}

pub struct TestRepo {
    temp: TempDir,
    root: PathBuf,
    git_dir: PathBuf,
}

impl TestRepo {
    pub fn new() -> Self {
        Self::init(true)
    }

    pub fn new_unborn() -> Self {
        Self::init(false)
    }

    fn init(initial_commit: bool) -> Self {
        let temp = TempDirBuilder::new()
            .prefix("stagecraft-rs-test-")
            .tempdir()
            .expect("create temporary directory for test repository");
        let root = temp.path().to_path_buf();
        let git_dir = root.join(".git");
        let repo = Self {
            temp,
            root,
            git_dir,
        };

        repo.git(&["init", "-q"]).assert_success("git init");
        repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"])
            .assert_success("set test branch");

        for (key, value) in [
            ("user.name", "Stagecraft Tests"),
            ("user.email", "stagecraft@example.invalid"),
            ("core.autocrlf", "false"),
            ("core.safecrlf", "false"),
            ("core.filemode", "false"),
            ("core.quotepath", "false"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("gc.auto", "0"),
            ("advice.detachedHead", "false"),
        ] {
            repo.git(&["config", key, value])
                .assert_success("configure test repository");
        }

        if initial_commit {
            repo.commit_allow_empty("initial");
        }

        repo
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn git(&self, args: &[&str]) -> CommandOutput {
        let os_args: Vec<OsString> = args.iter().map(|arg| OsString::from(*arg)).collect();
        self.git_os(&os_args, None, &[])
    }

    pub fn git_env(&self, args: &[&str], envs: &[(&str, &str)]) -> CommandOutput {
        let os_args: Vec<OsString> = args.iter().map(|arg| OsString::from(*arg)).collect();
        let os_envs: Vec<(OsString, OsString)> = envs
            .iter()
            .map(|(key, value)| (OsString::from(*key), OsString::from(*value)))
            .collect();
        self.git_os(&os_args, None, &os_envs)
    }

    pub fn git_with_stdin(&self, args: &[&str], input: &[u8]) -> CommandOutput {
        let os_args: Vec<OsString> = args.iter().map(|arg| OsString::from(*arg)).collect();
        self.git_os(&os_args, Some(input), &[])
    }

    pub fn git_os(
        &self,
        args: &[OsString],
        stdin: Option<&[u8]>,
        envs: &[(OsString, OsString)],
    ) -> CommandOutput {
        let mut full_args = Vec::with_capacity(args.len() + 2);
        full_args.push(OsString::from("-C"));
        full_args.push(self.root.as_os_str().to_os_string());
        full_args.extend(args.iter().cloned());
        run_process(&self.root, OsStr::new("git"), &full_args, envs, stdin)
    }

    fn git_read(&self, args: &[&str]) -> CommandOutput {
        let os_args: Vec<OsString> = args.iter().map(|arg| OsString::from(*arg)).collect();
        self.git_os_read(&os_args)
    }

    fn git_os_read(&self, args: &[OsString]) -> CommandOutput {
        let envs = [(OsString::from("GIT_OPTIONAL_LOCKS"), OsString::from("0"))];
        self.git_os(args, None, &envs)
    }

    fn worktree_path(&self, relative: &Path) -> PathBuf {
        assert_safe_relative(relative);
        self.root.join(relative)
    }

    fn cwd_path(&self, cwd: &Path) -> PathBuf {
        if cwd.is_absolute() {
            assert!(
                cwd.starts_with(&self.root),
                "stagecraft cwd must stay inside the temporary repository: {:?}",
                cwd
            );
            cwd.to_path_buf()
        } else {
            self.worktree_path(cwd)
        }
    }

    pub fn write_bytes<P: AsRef<Path>>(&self, relative: P, contents: &[u8]) -> PathBuf {
        let path = self.worktree_path(relative.as_ref());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("create directory {:?}: {}", parent, error));
        }
        fs::write(&path, contents).unwrap_or_else(|error| panic!("write {:?}: {}", path, error));
        path
    }

    pub fn write_text<P: AsRef<Path>>(&self, relative: P, contents: &str) -> PathBuf {
        self.write_bytes(relative, contents.as_bytes())
    }

    pub fn append_bytes<P: AsRef<Path>>(&self, relative: P, contents: &[u8]) -> PathBuf {
        let path = self.worktree_path(relative.as_ref());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("create directory {:?}: {}", parent, error));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap_or_else(|error| panic!("open {:?} for append: {}", path, error));
        file.write_all(contents)
            .unwrap_or_else(|error| panic!("append {:?}: {}", path, error));
        path
    }

    pub fn append_text<P: AsRef<Path>>(&self, relative: P, contents: &str) -> PathBuf {
        self.append_bytes(relative, contents.as_bytes())
    }

    pub fn read_bytes<P: AsRef<Path>>(&self, relative: P) -> Vec<u8> {
        let path = self.worktree_path(relative.as_ref());
        fs::read(&path).unwrap_or_else(|error| panic!("read {:?}: {}", path, error))
    }

    pub fn read_text<P: AsRef<Path>>(&self, relative: P) -> String {
        let path = self.worktree_path(relative.as_ref());
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {:?}: {}", path, error))
    }

    pub fn exists<P: AsRef<Path>>(&self, relative: P) -> bool {
        self.worktree_path(relative.as_ref()).exists()
    }

    pub fn remove_file<P: AsRef<Path>>(&self, relative: P) {
        let path = self.worktree_path(relative.as_ref());
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => panic!("remove {:?}: {}", path, error),
        }
    }

    pub fn rename_file<P: AsRef<Path>, Q: AsRef<Path>>(&self, from: P, to: Q) -> PathBuf {
        let from_path = self.worktree_path(from.as_ref());
        let to_path = self.worktree_path(to.as_ref());
        if let Some(parent) = to_path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("create directory {:?}: {}", parent, error));
        }
        fs::rename(&from_path, &to_path)
            .unwrap_or_else(|error| panic!("rename {:?} to {:?}: {}", from_path, to_path, error));
        to_path
    }

    pub fn create_dir<P: AsRef<Path>>(&self, relative: P) -> PathBuf {
        let path = self.worktree_path(relative.as_ref());
        fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("create directory {:?}: {}", path, error));
        path
    }

    pub fn git_add_paths<P: AsRef<Path>>(&self, paths: &[P]) {
        if paths.is_empty() {
            return;
        }
        let mut args = Vec::with_capacity(paths.len() + 2);
        args.push(OsString::from("add"));
        args.push(OsString::from("--"));
        for path in paths {
            let relative = path.as_ref();
            assert_safe_relative(relative);
            args.push(relative.as_os_str().to_os_string());
        }
        self.git_os(&args, None, &[])
            .assert_success("git add paths");
    }

    pub fn git_add_all(&self) {
        self.git(&["add", "-A", "--", "."])
            .assert_success("git add -A");
    }

    pub fn git_mv<P: AsRef<Path>, Q: AsRef<Path>>(&self, from: P, to: Q) -> CommandOutput {
        let from_path = from.as_ref();
        let to_path = to.as_ref();
        assert_safe_relative(from_path);
        assert_safe_relative(to_path);
        let args = vec![
            OsString::from("mv"),
            OsString::from("--"),
            from_path.as_os_str().to_os_string(),
            to_path.as_os_str().to_os_string(),
        ];
        self.git_os(&args, None, &[])
    }

    pub fn commit_allow_empty(&self, message: &str) {
        self.git(&["commit", "--allow-empty", "--no-gpg-sign", "-m", message])
            .assert_success("git commit --allow-empty");
    }

    pub fn commit_staged(&self, message: &str) {
        self.git(&["commit", "--no-gpg-sign", "-m", message])
            .assert_success("git commit");
    }

    pub fn commit_all(&self, message: &str) {
        self.git_add_all();
        self.commit_staged(message);
    }

    pub fn staged_amr_paths(&self) -> Vec<PathBuf> {
        let head = self.git_read(&["rev-parse", "--verify", "--quiet", "HEAD"]);
        let output = if head.success() {
            self.git_read(&[
                "diff",
                "--cached",
                "--name-only",
                "--diff-filter=ACMR",
                "-z",
            ])
        } else {
            self.git_read(&[
                "diff",
                "--cached",
                "--name-only",
                "--diff-filter=ACMR",
                "-z",
                EMPTY_TREE_HASH,
            ])
        };
        output.assert_success("git diff --cached --name-only");
        parse_nul_paths(&output.stdout)
    }

    pub fn status_porcelain_v2(&self) -> Vec<u8> {
        let output = self.git_read(&["status", "--porcelain=v2"]);
        output.assert_success("git status --porcelain=v2");
        output.stdout
    }

    pub fn cached_diff_binary(&self) -> Vec<u8> {
        let head = self.git_read(&["rev-parse", "--verify", "--quiet", "HEAD"]);
        let output = if head.success() {
            self.git_read(&["diff", "--cached", "--binary"])
        } else {
            self.git_read(&["diff", "--cached", "--binary", EMPTY_TREE_HASH])
        };
        output.assert_success("git diff --cached --binary");
        output.stdout
    }

    pub fn stash_list(&self) -> Vec<u8> {
        let output = self.git_read(&["stash", "list"]);
        output.assert_success("git stash list");
        output.stdout
    }

    pub fn index_bytes(&self) -> Vec<u8> {
        let index_path = self.git_dir.join("index");
        match fs::read(&index_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("read index {:?}: {}", index_path, error),
        }
    }

    pub fn git_show_staged<P: AsRef<Path>>(&self, relative: P) -> CommandOutput {
        let args = [OsString::from("show"), stage_spec(relative.as_ref())];
        self.git_os_read(&args)
    }

    pub fn staged_content<P: AsRef<Path>>(&self, relative: P) -> Option<Vec<u8>> {
        let output = self.git_show_staged(relative);
        if output.success() {
            Some(output.stdout)
        } else {
            None
        }
    }

    pub fn staged_sha256<P: AsRef<Path>>(&self, relative: P) -> Option<Sha256Digest> {
        self.staged_content(relative).map(|bytes| sha256(&bytes))
    }

    pub fn worktree_sha256<P: AsRef<Path>>(&self, relative: P) -> Option<Sha256Digest> {
        let relative = relative.as_ref();
        assert_safe_relative(relative);
        worktree_file_sha256(&self.root, relative)
    }

    pub fn snapshot(&self) -> RepoSnapshot {
        let empty: [&Path; 0] = [];
        self.snapshot_with_paths(&empty)
    }

    pub fn snapshot_with_files(&self, files: &[&str]) -> RepoSnapshot {
        self.snapshot_with_paths(files)
    }

    pub fn snapshot_with_paths<P: AsRef<Path>>(&self, files: &[P]) -> RepoSnapshot {
        let status_v2 = self.status_porcelain_v2();
        let cached_diff_binary = self.cached_diff_binary();
        let stash_list = self.stash_list();
        let index_bytes = self.index_bytes();

        let mut file_hashes = BTreeMap::new();
        for file in files {
            let relative = file.as_ref();
            assert_safe_relative(relative);
            let digest = worktree_file_sha256(&self.root, relative);
            file_hashes.insert(relative.to_path_buf(), digest);
        }

        RepoSnapshot {
            status_v2,
            cached_diff_binary,
            index_bytes,
            file_sha256: file_hashes,
            stash_list,
        }
    }

    pub fn create_index_lock(&self) -> PathBuf {
        let path = self.git_dir.join("index.lock");
        fs::write(&path, b"stagecraft test index lock")
            .unwrap_or_else(|error| panic!("create index lock {:?}: {}", path, error));
        path
    }

    pub fn remove_index_lock(&self) {
        let path = self.git_dir.join("index.lock");
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => panic!("remove index lock {:?}: {}", path, error),
        }
    }

    pub fn scratch_relative(&self, name: &str) -> String {
        let relative = Path::new(".git/stagecraft-test").join(name);
        assert_safe_relative(&relative);
        let text = relative.to_string_lossy().replace('\\', "/");
        assert!(
            !text.chars().any(char::is_whitespace),
            "scratch path used in command strings must not contain whitespace: {:?}",
            text
        );
        text
    }

    pub fn scratch_path(&self, name: &str) -> PathBuf {
        let relative = Path::new(".git/stagecraft-test").join(name);
        let path = self.worktree_path(&relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("create directory {:?}: {}", parent, error));
        }
        path
    }

    pub fn compile_probe(&self, name: &str, source: &str) -> Probe {
        let directory = self.git_dir.join("stagecraft-test-probes");
        let path = compile_rust_probe(&directory, name, source);
        let relative_command = command_relative_path(&self.root, &path);
        Probe {
            name: name.to_owned(),
            path,
            relative_command,
        }
    }

    pub fn compile_generic_probe(&self, name: &str) -> Probe {
        self.compile_probe(name, GENERIC_PROBE_SOURCE)
    }

    pub fn generic_probe(&self) -> Probe {
        let name = "probe";
        let directory = self.git_dir.join("stagecraft-test-probes");
        let path = directory.join(format!("{}{}", name, executable_suffix()));
        if path.is_file() {
            let relative_command = command_relative_path(&self.root, &path);
            Probe {
                name: name.to_owned(),
                path,
                relative_command,
            }
        } else {
            self.compile_generic_probe(name)
        }
    }

    pub fn run_stagecraft(&self, args: &[&str]) -> CommandOutput {
        self.run_stagecraft_in(Path::new("."), args)
    }

    pub fn run_stagecraft_in(&self, cwd: &Path, args: &[&str]) -> CommandOutput {
        let os_args: Vec<OsString> = args.iter().map(|arg| OsString::from(*arg)).collect();
        let envs: [(OsString, OsString); 0] = [];
        self.run_stagecraft_os(cwd, &os_args, &envs)
    }

    pub fn run_stagecraft_with_env(
        &self,
        cwd: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
    ) -> CommandOutput {
        let os_args: Vec<OsString> = args.iter().map(|arg| OsString::from(*arg)).collect();
        let os_envs: Vec<(OsString, OsString)> = envs
            .iter()
            .map(|(key, value)| (OsString::from(*key), OsString::from(*value)))
            .collect();
        self.run_stagecraft_os(cwd, &os_args, &os_envs)
    }

    pub fn run_stagecraft_os(
        &self,
        cwd: &Path,
        args: &[OsString],
        envs: &[(OsString, OsString)],
    ) -> CommandOutput {
        let working_directory = self.cwd_path(cwd);
        assert!(
            working_directory.is_dir(),
            "stagecraft cwd is not a directory: {:?}",
            working_directory
        );
        let binary = stagecraft_binary_path();
        run_process(&working_directory, binary.as_os_str(), args, envs, None)
    }

    pub fn run_stagecraft_timed(&self, cwd: &Path, args: &[&str]) -> (CommandOutput, Duration) {
        let start = Instant::now();
        let output = self.run_stagecraft_in(cwd, args);
        (output, start.elapsed())
    }
}

pub fn stagecraft_binary_path() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_stagecraft-rs") {
        return PathBuf::from(path);
    }

    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("target");
    if cfg!(debug_assertions) {
        path.push("debug");
    } else {
        path.push("release");
    }
    path.push(format!("stagecraft-rs{}", executable_suffix()));
    path
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub name: String,
    pub path: PathBuf,
    pub relative_command: String,
}

impl Probe {
    pub fn command(&self) -> String {
        self.relative_command.clone()
    }

    pub fn command_with(&self, arguments: &[&str]) -> String {
        let mut command = self.relative_command.clone();
        for argument in arguments {
            command.push(' ');
            command.push_str(argument);
        }
        command
    }
}

pub fn compile_rust_probe(output_dir: &Path, name: &str, source: &str) -> PathBuf {
    assert!(!name.is_empty(), "probe name must not be empty");
    assert!(
        name.chars()
            .all(|character| character.is_ascii_alphanumeric()
                || character == '_'
                || character == '-'),
        "probe name contains unsupported characters: {:?}",
        name
    );

    fs::create_dir_all(output_dir)
        .unwrap_or_else(|error| panic!("create probe directory {:?}: {}", output_dir, error));

    let source_path = output_dir.join(format!("{}.rs", name));
    let output_path = output_dir.join(format!("{}{}", name, executable_suffix()));
    fs::write(&source_path, source)
        .unwrap_or_else(|error| panic!("write probe source {:?}: {}", source_path, error));

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
    let crate_name = format!("stagecraft_probe_{}", name.replace('-', "_"));

    let mut arguments = Vec::new();
    for argument in [
        "--edition=2021",
        "--crate-type=bin",
        "-C",
        "opt-level=0",
        "-C",
        "debuginfo=0",
        "--crate-name",
    ] {
        arguments.push(OsString::from(argument));
    }
    arguments.push(OsString::from(crate_name));
    arguments.push(source_path.as_os_str().to_os_string());
    arguments.push(OsString::from("-o"));
    arguments.push(output_path.as_os_str().to_os_string());

    let envs = [
        (OsString::from("SOURCE_DATE_EPOCH"), OsString::from("0")),
        (OsString::from("TZ"), OsString::from("UTC")),
    ];

    run_process(output_dir, rustc.as_os_str(), &arguments, &envs, None)
        .assert_success(&format!("compile Rust probe {:?}", name));

    assert!(
        output_path.is_file(),
        "rustc did not create probe executable at {:?}",
        output_path
    );
    output_path
}

const GENERIC_PROBE_SOURCE: &str = r###"
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn os_bytes(value: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        value.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        value.to_string_lossy().as_bytes().to_vec()
    }
}

fn fail(message: &str) -> ! {
    eprintln!("probe: {}", message);
    std::process::exit(3);
}

fn ensure_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).unwrap_or_else(|error| {
                fail(&format!("create directory {}: {}", parent.display(), error))
            });
        }
    }
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn log_event(path: &Path, label: &str) {
    ensure_parent(path);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap_or_else(|error| fail(&format!("open log {}: {}", path.display(), error)));
    let line = format!("{} {} {}\n", label, std::process::id(), now_nanos());
    file.write_all(line.as_bytes())
        .unwrap_or_else(|error| fail(&format!("write log: {}", error)));
}

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();

    let mut index = 0usize;
    let mut log_path: Option<PathBuf> = None;
    let mut record_argv: Option<PathBuf> = None;
    let mut sleep_ms: u64 = 0;
    let mut exit_code: i32 = 0;
    let mut create_paths: Vec<PathBuf> = Vec::new();
    let mut append_bytes: Option<Vec<u8>> = None;
    let mut files: Vec<OsString> = Vec::new();

    while index < args.len() {
        let token = args[index].to_string_lossy();
        if token == "--" {
            index += 1;
            files.extend(args[index..].iter().cloned());
            break;
        }
        if !token.starts_with("--") {
            files.extend(args[index..].iter().cloned());
            break;
        }

        match token.as_ref() {
            "--log" => {
                index += 1;
                if index >= args.len() {
                    fail("--log needs a value");
                }
                log_path = Some(PathBuf::from(args[index].clone()));
            }
            "--record-argv" => {
                index += 1;
                if index >= args.len() {
                    fail("--record-argv needs a value");
                }
                record_argv = Some(PathBuf::from(args[index].clone()));
            }
            "--sleep-ms" => {
                index += 1;
                if index >= args.len() {
                    fail("--sleep-ms needs a value");
                }
                sleep_ms = args[index]
                    .to_string_lossy()
                    .parse::<u64>()
                    .unwrap_or_else(|_| fail("invalid --sleep-ms value"));
            }
            "--exit" => {
                index += 1;
                if index >= args.len() {
                    fail("--exit needs a value");
                }
                exit_code = args[index]
                    .to_string_lossy()
                    .parse::<i32>()
                    .unwrap_or_else(|_| fail("invalid --exit value"));
            }
            "--create" => {
                index += 1;
                if index >= args.len() {
                    fail("--create needs a value");
                }
                create_paths.push(PathBuf::from(args[index].clone()));
            }
            "--append" => {
                index += 1;
                if index >= args.len() {
                    fail("--append needs a value");
                }
                append_bytes = Some(os_bytes(&args[index]));
            }
            other => fail(&format!("unknown option: {}", other)),
        }

        index += 1;
    }

    if let Some(path) = record_argv.as_ref() {
        ensure_parent(path);
        let mut data = Vec::new();
        for argument in &args {
            data.extend_from_slice(&os_bytes(argument));
            data.push(0);
        }
        fs::write(path, data)
            .unwrap_or_else(|error| fail(&format!("write argv {}: {}", path.display(), error)));
    }

    if let Some(path) = log_path.as_ref() {
        log_event(path, "START");
    }

    for path in &create_paths {
        ensure_parent(path);
        File::create(path)
            .unwrap_or_else(|error| fail(&format!("create marker {}: {}", path.display(), error)));
    }

    if sleep_ms > 0 {
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }

    if let Some(bytes) = append_bytes.as_ref() {
        for file_name in &files {
            let path = Path::new(file_name.as_os_str());
            ensure_parent(path);
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap_or_else(|error| fail(&format!("open target {}: {}", path.display(), error)));
            file.write_all(bytes)
                .unwrap_or_else(|error| fail(&format!("append target: {}", error)));
        }
    }

    if let Some(path) = log_path.as_ref() {
        log_event(path, "END");
    }

    std::process::exit(exit_code);
}
"###;
