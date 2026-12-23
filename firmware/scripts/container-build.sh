#!/usr/bin/env bash
# Release build of one board crate. Runs INSIDE the Docker `build` stage
# (see ../Dockerfile); from the host, use scripts/build-esp32s3.sh instead.
#
# Usage: container-build.sh <board> <out-dir> [<features>]
#   Runs clippy (-D warnings) and a warning-free release build, validates the
#   app image against partitions.csv with espflash, and writes
#   <board>.elf, <board>.app.bin and build-report.txt to <out-dir>. The report
#   ends with the size change against `main`, which never fails the build.
#   <features>: comma-separated cargo features of the board crate.
set -euo pipefail

# Sizes of the default image on `main`, bytes. Update all three together.
baseline_commit=eade291
baseline_app_bin=720064
baseline_text=588909

board="$1"
out="$2"
features="${3:-}"
feature_args=()
if [[ -n "$features" ]]; then
    feature_args=(--features "$features")
fi

# The Espressif image exports the Xtensa linker only for interactive shells.
# shellcheck source=/dev/null
source "$HOME/export-esp.sh"
cd "/work/boards/$board"

# Every checkout shares the cached target/, and cargo compares only mtimes: the
# crates of a worktree older than the last build would count as built already.
find /work/crates . -path ./target -prune -o -type f -exec touch {} +

echo "==> cargo clippy --release${features:+ --features $features} -- -D warnings"
cargo clippy --release --locked "${feature_args[@]}" -- -D warnings

echo "==> cargo build --release${features:+ --features $features}"
cargo build --release --locked "${feature_args[@]}" 2>&1 | tee /tmp/cargo-build.log
if grep -E '^(warning|error)' /tmp/cargo-build.log; then
    echo "error: the build emitted warnings; treating them as errors" >&2
    exit 1
fi

mkdir -p "$out"
elf="$out/$board.elf"
bin="$out/$board.app.bin"
cp "target/xtensa-esp32s3-none-elf/release/$board" "$elf"

echo "==> espflash save-image (checks the app fits its partitions.csv slot)"
espflash save-image --skip-update-check --chip esp32s3 --flash-size 16mb \
    --partition-table partitions.csv "$elf" "$bin" >/tmp/save-image.log 2>&1 || {
    cat /tmp/save-image.log >&2
    exit 1
}

{
    echo "board:      $board"
    if [[ -n "$features" ]]; then
        echo "features:   $features"
    fi
    echo "toolchain:  $(rustc --version)"
    echo "linker:     $(xtensa-esp32s3-elf-gcc --version | head -n 1)"
    echo "espflash:   $(espflash --version)"
    echo
    echo "== ELF header"
    xtensa-esp32s3-elf-readelf -h "$elf" | grep -E 'Class|Data|Type|Machine|Entry'
    echo
    echo "== Section sizes (xtensa-esp32s3-elf-size -A)"
    xtensa-esp32s3-elf-size -A "$elf"
    echo "== Totals (xtensa-esp32s3-elf-size -B)"
    xtensa-esp32s3-elf-size -B "$elf"
    echo
    echo "== espflash save-image"
    cat /tmp/save-image.log
    echo
    echo "== Artifacts"
    (cd "$out" && ls -l "$board.elf" "$board.app.bin" && sha256sum "$board.elf" "$board.app.bin")
    echo
    echo "== Size vs main ($baseline_commit), bytes"
    app_bin="$(stat -c %s "$bin")"
    text="$(xtensa-esp32s3-elf-size -A "$elf" | awk '$1 == ".text" { print $2 }')"
    printf '%-8s %9s %9s %9s\n' "" baseline now delta
    printf '%-8s %9d %9d %+9d\n' app.bin "$baseline_app_bin" "$app_bin" "$((app_bin - baseline_app_bin))"
    printf '%-8s %9d %9d %+9d\n' .text "$baseline_text" "$text" "$((text - baseline_text))"
} >"$out/build-report.txt"

cat "$out/build-report.txt"
