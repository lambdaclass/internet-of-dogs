# syntax=docker/dockerfile:1
#
# Reproducible ESP32-S3 (Xtensa) build of the internet-of-dogs firmware.
#
#   firmware/scripts/build-esp32s3.sh   # build, export the ELF, print a report
#   firmware/scripts/build-esp32s3.sh --features <list>   # same, bench features
#
# Stages:
#   toolchain        pinned Espressif Rust toolchain (also usable interactively)
#   build            clippy + release build of boards/lilygo-t-sim7080g-s3
#   artifact         scratch stage holding only the ELF, app image and report
#   lockfile-export  scratch stage holding a freshly resolved board Cargo.lock
#
# The base image is Espressif's official multi-arch (linux/amd64, linux/arm64)
# Rust image, pinned by tag and digest. It ships the `esp` toolchain (Rust 1.95
# fork with Xtensa LLVM and rust-src), the Xtensa GCC linker and espflash.
# Note: the `esp32s3_latest` tag currently points at 1.93, not 1.95.

ARG IDF_RUST_IMAGE=docker.io/espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68543b73ffcccb34c44c328fcadaa2ce3eaf99c17b06671372793a

# --- toolchain ---------------------------------------------------------------
FROM ${IDF_RUST_IMAGE} AS toolchain

SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ENV CARGO_TERM_COLOR=never

# The image puts the Xtensa linker on PATH only in interactive shells
# (~/.bashrc sources ~/export-esp.sh). Fail early if that contract changes.
RUN source "$HOME/export-esp.sh" \
 && xtensa-esp32s3-elf-gcc --version | head -n 1 \
 && rustc --version \
 && cargo --version \
 && espflash --version

# `docker run <image> <cmd>` gets the same environment as RUN steps.
ENTRYPOINT ["/bin/bash", "-c", "source \"$HOME/export-esp.sh\" && exec \"$@\"", "--"]
CMD ["bash"]

# --- build -------------------------------------------------------------------
FROM toolchain AS build

ARG BOARD=lilygo-t-sim7080g-s3
# Cargo features of the board crate, comma-separated; empty: the default image.
ARG FEATURES=""
COPY --chown=esp:esp . /work
WORKDIR /work/boards/${BOARD}

# Registry and target directories are BuildKit cache mounts: incremental
# rebuilds, nothing cached inside image layers.
RUN --mount=type=cache,id=internet-of-dogs-fw-registry,target=/home/esp/.cargo/registry,uid=1000,gid=1000,sharing=locked \
    --mount=type=cache,id=internet-of-dogs-fw-target,target=/work/boards/${BOARD}/target,uid=1000,gid=1000,sharing=locked \
    bash /work/scripts/container-build.sh "${BOARD}" /home/esp/out "${FEATURES}"

# --- artifact ----------------------------------------------------------------
FROM scratch AS artifact
COPY --from=build /home/esp/out/ /

# --- lockfile-export ---------------------------------------------------------
FROM toolchain AS lockfile
ARG BOARD=lilygo-t-sim7080g-s3
COPY --chown=esp:esp . /work
WORKDIR /work/boards/${BOARD}
RUN --mount=type=cache,id=internet-of-dogs-fw-registry,target=/home/esp/.cargo/registry,uid=1000,gid=1000,sharing=locked \
    source "$HOME/export-esp.sh" \
 && cargo generate-lockfile \
 && mkdir -p "$HOME/lock" && cp Cargo.lock "$HOME/lock/Cargo.lock"

FROM scratch AS lockfile-export
COPY --from=lockfile /home/esp/lock/Cargo.lock /
