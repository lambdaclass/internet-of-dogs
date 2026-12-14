#!/usr/bin/env bash
# Builds the LILYGO T-SIM7080G-S3 firmware (release, xtensa-esp32s3-none-elf)
# inside Docker and prints the ELF header, section sizes and artifact hashes.
#
# Usage:
#   firmware/scripts/build-esp32s3.sh                    # build + export artifacts
#   firmware/scripts/build-esp32s3.sh --update-lockfile  # re-resolve the board Cargo.lock
#
# Artifacts land in firmware/target/esp32s3/ (git-ignored):
#   lilygo-t-sim7080g-s3.elf       flash with: espflash flash --monitor <elf>
#   lilygo-t-sim7080g-s3.app.bin   app image for the `app0` slot
#   build-report.txt               the report printed below
set -euo pipefail

FIRMWARE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOARD="lilygo-t-sim7080g-s3"
OUT_DIR="$FIRMWARE_DIR/target/esp32s3"
export DOCKER_BUILDKIT=1

if ! docker info >/dev/null 2>&1; then
    echo "error: Docker is not running or not reachable" >&2
    exit 1
fi

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT

case "${1:-}" in
    --update-lockfile)
        docker build --progress=plain --target lockfile-export \
            --build-arg "BOARD=$BOARD" \
            --output "type=local,dest=$staging" "$FIRMWARE_DIR"
        cp "$staging/Cargo.lock" "$FIRMWARE_DIR/boards/$BOARD/Cargo.lock"
        echo "Updated boards/$BOARD/Cargo.lock"
        ;;
    "")
        docker build --progress=plain --target artifact \
            --build-arg "BOARD=$BOARD" \
            --output "type=local,dest=$staging" "$FIRMWARE_DIR"
        rm -rf "$OUT_DIR"
        mkdir -p "$OUT_DIR"
        cp "$staging"/* "$OUT_DIR"/
        printf '\n==> Build report (%s)\n\n' "${OUT_DIR#"$FIRMWARE_DIR"/}/build-report.txt"
        cat "$OUT_DIR/build-report.txt"
        ;;
    *)
        echo "usage: $0 [--update-lockfile]" >&2
        exit 2
        ;;
esac
