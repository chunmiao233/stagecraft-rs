# stagecraft-rs

**A single native Rust binary that applies lint-staged-compatible static configs to staged Git files with low startup overhead, without Node.js or a shell.**

- Matches staged files with globset-style globs and passes paths as separate argv arguments.
- Executes commands without a shell, so complex syntax must live inside the invoked tool or script.
- Runs different glob groups concurrently by default; supports `concurrent: false` for serial execution.
- Rejects unmerged indexes and partially staged files before starting any command.
- Snapshots the index and target working-tree files in an OS temporary directory and restores them on failure.
- Never creates, applies, or deletes a Git stash, and never uses `git reset --hard` or `git clean`.
- Ships as a single executable for Linux x86_64 and macOS Apple Silicon.

## 中文介绍

stagecraft-rs 是一个用 Rust 编写的原生单文件工具，作用和 lint-staged 相同：在提交前，只对 Git 暂存区里的文件运行格式化、检查等命令。它读取与 lint-staged 兼容的静态配置（JSON 或 package.json 中的 `lint-staged` 字段），用 glob 匹配暂存文件，把路径作为独立参数传给命令——不经过 shell、不需要 Node.js，启动开销很低。多个 glob 分组默认并发执行，可配置为串行；遇到未合并索引或部分暂存的文件会在运行任何命令前直接拒绝。执行前会把索引和相关工作区文件快照到系统临时目录，命令失败时自动恢复；它从不创建或删除 Git stash，也不使用 `git reset --hard` 或 `git clean`。与 lint-staged 的差异：只支持静态配置，不支持 JS 函数式配置，复杂 shell 语法需要写进被调用的工具或脚本里。

## Install

From the repository root:

```sh
cargo install --path . --locked
```

Prebuilt archives are published on the GitHub Releases page for Linux x86_64 (`stagecraft-rs-<version>-x86_64-unknown-linux-gnu.tar.gz`) and macOS Apple Silicon (`stagecraft-rs-<version>-aarch64-apple-darwin.tar.gz`). Each archive contains only the `stagecraft-rs` executable; checksums for all archives are published in the release's `SHA256SUMS` file. Extract and install without root:

```sh
tar -xzf stagecraft-rs-<version>-x86_64-unknown-linux-gnu.tar.gz
install -m 0755 stagecraft-rs "$HOME/.local/bin/"
```

Make sure `$HOME/.local/bin` is on your `PATH`.

## Quick demo

The demo assumes a POSIX shell with `sed` (Linux, macOS, or Git Bash/WSL on Windows). It creates a temporary Git repository, stages a file, formats it with `sed`, and restages the result.

```sh
set -eu
tmp=$(mktemp -d)
trap 'cd / && rm -rf "$tmp"' EXIT
cd "$tmp"
git init -q
printf 'initial\n' > note.txt
git add note.txt
git -c user.name=Demo -c user.email=demo@example.com -c commit.gpgsign=false commit -qm init
printf 'TODO\n' > note.txt
printf '{"*.txt":"sed -i.bak s/TODO/DONE/"}\n' > .lintstagedrc.json
git add note.txt
stagecraft-rs
cat note.txt
git show :note.txt
```

Both `cat note.txt` and `git show :note.txt` print `DONE`. The `note.txt.bak` file created by `sed` is untracked; stagecraft-rs only restages the matched staged file `note.txt`.

## Comparison

| | stagecraft-rs | lint-staged |
|---|---|---|
| Runtime | One native Rust executable; no Node.js | Node.js process |
| Configuration surface | Static JSON/TOML files and the `package.json` `lint-staged` field only | Static files plus JS/TS and dynamic configuration, plugins, and extended features |
| Command model | Whitespace-split argv; shell syntax is never evaluated | Broader shell-oriented task configuration |
| Partially staged files | Refused before any command; no stash is created | Upstream workflows isolate unstaged changes with stashing |
| Stash behavior | Never creates, applies, or deletes a stash | Stash-based isolation is part of the workflow |
| Index/worktree rollback | Restores the index snapshot and target working-tree files after failure | Different upstream behavior |

Relative to the larger lint-staged upstream and the smaller Rust peers `stagelint` and `rslint-staged`, `stagecraft-rs` is intentionally narrow: its contract is the static configuration, glob, concurrency, staging, and rollback behavior documented here.

## Configuration

### Discovery

Starting at the current directory, or at the directory passed with `--cwd`, stagecraft-rs walks upward to the Git root, inclusive. In each directory it checks these candidates in order, and the first usable configuration wins:

1. `package.json` with a top-level `lint-staged` field
2. `.lintstagedrc` containing JSON
3. `.lintstagedrc.json`
4. `.lintstagedrc.toml`
5. `lint-staged.config.json`
6. `lint-staged.config.toml`

A `package.json` without a `lint-staged` field is skipped and discovery continues to the next candidate in that directory. Invalid JSON in `package.json` is a configuration error.

`--config <path>` reads only the specified file, resolved relative to the current working directory, and never falls back to discovery. If no configuration is found, stagecraft-rs uses an empty task map, succeeds, and starts no commands.

Only static JSON and TOML files are supported. JavaScript, TypeScript, CJS, MJS, YAML, JSON5, comments, variables, functions, dynamic imports, nested package subpath configuration, and configuration inheritance or extension are not supported.

### Format

The config root is a mapping from glob strings to a command string or an array of command strings. The only allowed non-glob top-level key is `concurrent`, a boolean that defaults to `true`. Unknown top-level keys are configuration errors. Empty command strings, empty arrays, non-string commands, and non-boolean `concurrent` values are errors.

JSON example:

```json
{
  "*.{js,ts}": ["prettier --write", "eslint --fix"],
  "*.rs": "rustfmt",
  "concurrent": false
}
```

TOML example:

```toml
concurrent = true

"*.rs" = "rustfmt"
"*.{js,ts}" = ["prettier --write", "eslint --fix"]
```

An array runs its commands sequentially in array order. Each array element is one independent command.

## Glob matching

- Globs use globset semantics and are matched against `/`-separated paths relative to the Git root.
- Matching is case-sensitive.
- Supported syntax: `*` (does not cross `/`), `?`, `**`, `{a,b}`, `[abc]`, and `[!abc]`.
- Not supported: extglob, numeric brace sequences, negated globs, leading `!`, and backslash path separators.
- A leading `./` on a glob is removed. Absolute globs and globs containing a `..` path segment are configuration errors.
- The staged set comes from `git diff --cached --name-only --diff-filter=ACMR -z`, so only staged additions, copies, modifications, and rename destinations are considered.
- Matched files are sorted by path byte order.
- Deleted staged paths are never passed to commands and their deletions are preserved. A glob that matches only deleted paths has no executable files.
- Renames match and pass the destination path only. If the destination is unchanged by the command, the rename is preserved; after a command runs, the destination is restaged.
- Untracked files are never matched, passed, or added.
- If no staged file matches, no child process is started and the exit status is 0.

## Command execution

- Each command string is split on whitespace into a program name and arguments. No shell is invoked.
- Quotes do not group arguments. Pipes, redirection, variable expansion, command substitution, and shell built-ins are unavailable. Invoke an executable or script directly and pass its own arguments when complex syntax is needed.
- The matched file paths are appended as one independent argv argument per path, preserving existing argument order.
- Paths are passed relative to the Git root. On Unix, non-UTF-8 paths are passed as OS byte arguments. On Windows, a path that cannot be represented as a Windows argument is an error.
- Child processes inherit stdin, stdout, stderr, and the environment. `GIT_INDEX_FILE` is not changed.
- A nonzero exit, failed spawn, or signal termination fails the task. No later command in that sequence runs after a failure.

## Concurrency

`concurrent: true` is the default. Different glob groups may run concurrently, while commands within one glob's array run sequentially and its matched files are passed as one batch to each command. `concurrent: false` runs glob groups serially in the order their keys appear in the configuration file.

When any group fails, groups that have not started are not launched. Already-started child processes are allowed to exit before rollback. There is no concurrency-degree setting; the maximum number of concurrent process groups is the number of glob groups.

## Safety, rollback, and write scope

stagecraft-rs requires a Git worktree. Bare repositories, inaccessible indexes, and unmerged index states are errors before any task runs.

The whole index is checked for conflict stages 1, 2, or 3 before execution. Any conflict rejects the entire run without changing the index or working tree and without starting a command.

Partially staged files are not supported in v1. Before any command starts, every staged file that will be processed is checked by comparing its staged blob with the working-tree contents. If any such file has both staged and unstaged changes, the whole run is refused with the file path and a repair hint. Index and working-tree bytes remain unchanged.

Before the first command, stagecraft-rs backs up the original index bytes and the original working-tree bytes of each staged target file into an OS temporary directory. On success, all target files changed while commands ran are restaged, and the backup is deleted. Only the staged file set matched at startup can be restaged automatically.

On failure or restaging failure, stagecraft-rs waits for running groups, restores target working-tree files and the index snapshot, and exits nonzero. If the index bytes differ from the startup snapshot because an external process modified the index, stagecraft-rs refuses to overwrite the index, reports the condition, and preserves the backup. If restoration itself fails, it reports the original error, the restoration error, and the backup directory path, and exits nonzero with the backup preserved. A complete rollback deletes the backup.

stagecraft-rs never creates, applies, or deletes a Git stash. It never calls `git reset --hard`, `git clean`, or another destructive Git command on failure paths.

> **Write scope warning:** Commands must restrict their own writes to the matched staged files. stagecraft-rs only automatically runs `git add` for the matched staged file set selected at startup. Changes a command makes to any other file are not staged and are not rolled back on failure.

## Command-line interface

| Invocation | Behavior |
|---|---|
| `stagecraft-rs` | Discover Git root and configuration from the current directory, then run |
| `stagecraft-rs --config <path>` | Read only the specified config file, relative to the current working directory; no fallback discovery |
| `stagecraft-rs --cwd <path>` | Start Git-root and config discovery from the given directory; command paths remain relative to the Git root |
| `stagecraft-rs --debug` | Print config source, matched files, commands, and elapsed times to stderr without printing environment values |
| `stagecraft-rs --version` | Print the version |
| `stagecraft-rs --help` | Print usage help |

Unknown options, missing option values, and extra positional arguments exit nonzero.

| Exit code | Meaning |
|---:|---|
| `0` | Success |
| `1` | Task failure or Git error |
| `2` | Configuration or usage error |

## Development and release

```sh
cargo build --release --locked
cargo test --locked
cargo fmt --check
```

CI enforces the source-size limit with:

```sh
find src -type f -name '*.rs' -print0 | xargs -0 cat | wc -l
```

The limit is 8,000 physical lines under `src/`, and `#[rustfmt::skip]` is forbidden. CI also measures Linux x86_64 startup time with a median threshold of 20 ms and a p95 threshold of 35 ms.

Pushing a `v*` tag or a `release/**` branch runs `.github/workflows/release.yml`. It builds the Linux x86_64 and macOS Apple Silicon targets, packages each executable as a `.tar.gz` archive, and publishes them to a GitHub Release together with a combined `SHA256SUMS` file.
