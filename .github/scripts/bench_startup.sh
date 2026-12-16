#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

usage() {
  echo "Usage: $0 [path-to-release-binary]" >&2
  echo "Default binary: target/release/stagecraft-rs" >&2
}

if [ "$#" -gt 1 ]; then
  usage
  exit 2
fi

ORIG_PWD="$(pwd)"
BIN="${1:-${STAGECRAFT_BIN:-target/release/stagecraft-rs}}"

case "$BIN" in
  /*) ;;
  *) BIN="$ORIG_PWD/$BIN" ;;
esac

if [ ! -x "$BIN" ]; then
  echo "error: executable not found or not executable: $BIN" >&2
  exit 1
fi

if [ -z "${EPOCHREALTIME:-}" ]; then
  echo "error: Bash 5+ with EPOCHREALTIME is required" >&2
  exit 1
fi

if ! command -v git >/dev/null 2>&1; then
  echo "error: git is required" >&2
  exit 1
fi

REPORT_FILE="${BENCH_REPORT:-startup-benchmark.txt}"
case "$REPORT_FILE" in
  /*) ;;
  *) REPORT_FILE="$ORIG_PWD/$REPORT_FILE" ;;
esac
mkdir -p "$(dirname "$REPORT_FILE")"

TMP_ROOT="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_ROOT"
}
trap cleanup EXIT

REPO_DIR="$TMP_ROOT/repo"
git -C "$TMP_ROOT" init -q "$REPO_DIR"

if ! version="$("$BIN" --version 2>&1)"; then
  echo "error: failed to obtain version from $BIN: $version" >&2
  exit 1
fi
if [ -z "$version" ]; then
  echo "error: empty version output from $BIN" >&2
  exit 1
fi

arch="$(uname -m)"
cpu_model=""
if [ -r /proc/cpuinfo ]; then
  cpu_model="$(awk -F: '/^model name[[:space:]]*:/ {sub(/^[[:space:]]+/, "", $2); sub(/[[:space:]]+$/, "", $2); print $2; exit}' /proc/cpuinfo 2>/dev/null || true)"
fi
if [ -z "$cpu_model" ] && command -v lscpu >/dev/null 2>&1; then
  cpu_model="$(lscpu 2>/dev/null | awk -F: '/^Model name:/ {sub(/^[[:space:]]+/, "", $2); sub(/[[:space:]]+$/, "", $2); print $2; exit}' || true)"
fi
if [ -n "$cpu_model" ]; then
  cpu="$cpu_model ($arch)"
else
  cpu="$arch"
fi

kernel="$(uname -srm)"
distro=""
if [ -r /etc/os-release ]; then
  distro="$(awk -F= '/^PRETTY_NAME=/{gsub(/^"|"$/, "", $2); print $2; exit}' /etc/os-release 2>/dev/null || true)"
fi
if [ -n "$distro" ]; then
  os="$distro ($kernel)"
else
  os="$kernel"
fi

cd "$REPO_DIR"

for _ in 1 2 3 4 5; do
  if ! "$BIN" >/dev/null; then
    echo "error: warmup run failed" >&2
    exit 1
  fi
done

samples=()
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
  start_ts="${EPOCHREALTIME}"
  if ! "$BIN" >/dev/null; then
    echo "error: timed run $i failed" >&2
    exit 1
  fi
  end_ts="${EPOCHREALTIME}"

  start_sec="${start_ts%.*}"
  start_frac="${start_ts#*.}000000"
  start_frac="${start_frac:0:6}"
  end_sec="${end_ts%.*}"
  end_frac="${end_ts#*.}000000"
  end_frac="${end_frac:0:6}"

  start_ns=$((10#$start_sec * 1000000000 + 10#$start_frac * 1000))
  end_ns=$((10#$end_sec * 1000000000 + 10#$end_frac * 1000))
  elapsed_ns=$((end_ns - start_ns))

  if [ "$elapsed_ns" -lt 0 ]; then
    echo "error: negative elapsed time on run $i" >&2
    exit 1
  fi

  ms=$((elapsed_ns / 1000000))
  frac_us=$(((elapsed_ns % 1000000) / 1000))
  samples+=("$(printf '%d.%03d' "$ms" "$frac_us")")
done

SORTED_FILE="$TMP_ROOT/samples.sorted"
printf '%s\n' "${samples[@]}" | sort -n > "$SORTED_FILE"

read -r median p95 < <(awk '
  { a[NR] = $1 }
  END {
    n = NR
    if (n == 0) exit 1
    if (n % 2 == 1) {
      median = a[(n + 1) / 2]
    } else {
      median = (a[n / 2] + a[n / 2 + 1]) / 2
    }
    rank = int((95 * n + 99) / 100)
    if (rank < 1) rank = 1
    if (rank > n) rank = n
    p95 = a[rank]
    printf "%.3f %.3f\n", median, p95
  }
' "$SORTED_FILE")

if awk -v m="$median" -v p="$p95" 'BEGIN { exit !(m <= 20 && p <= 35) }'; then
  result="PASS"
else
  result="FAIL"
fi

{
  echo "stagecraft-rs startup benchmark"
  echo "binary: $BIN"
  echo "version: $version"
  echo "CPU: $cpu"
  echo "OS: $os"
  echo "warmup_runs: 5"
  echo "timed_runs: 30"
  echo "threshold_median_ms: 20"
  echo "threshold_p95_ms: 35"
  echo "raw_ms:"
  i=1
  for sample in "${samples[@]}"; do
    printf '%d: %s\n' "$i" "$sample"
    i=$((i + 1))
  done
  echo "median_ms: $median"
  echo "p95_ms: $p95"
  echo "result: $result"
} | tee "$REPORT_FILE"

if [ "$result" != "PASS" ]; then
  echo "error: startup benchmark exceeded thresholds (median ${median} ms, p95 ${p95} ms)" >&2
  exit 1
fi
