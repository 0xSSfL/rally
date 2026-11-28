#!/bin/sh
# Build the release binary against the *target* machine's glibc.
#
# The host toolchain compiles against this machine's glibc (2.43), which the peer
# (`scraping`, Ubuntu 24.04 / glibc 2.39) cannot load. `scraping` has no Rust toolchain,
# no zig and no cargo-zigbuild, so the build happens here inside the target's own base
# image and the artifact is copied out.
#
#   ./scripts/build-for-scraping.sh [output-path]
#
# The host `./target` is left alone: a second CARGO_TARGET_DIR on the host would only be
# a second cold cache. Everything the container writes goes into a named Docker volume and
# is copied out with `docker cp`, so no file under the checkout is ever owned by root, and
# the second run is incremental.
set -eu

OUT=${1:-target/for-scraping/rally}
OUTDIR=$(dirname "$OUT")
NAME=$(basename "$OUT")
# Ubuntu 24.04 is glibc 2.39, which is what `scraping` runs (Ubuntu 24.04.5).
IMAGE=ubuntu:24.04
BUILDER=rally-scraping-builder
VOLUME=rally-scraping-target
# Pinned, not `stable`: the workspace is built and tested against this compiler (ci.yml and
# release.yml pin the same version), and `stable` moves under it.
RUST_VERSION=1.100.0
ROOT=$(cd "$(dirname "$0")/.." && pwd)

mkdir -p "$ROOT/$OUTDIR"

# The toolchain lives in an image layer, not a bind mount: a bind-mounted CARGO_HOME is
# written as root and then cannot be cleaned up or reused without sudo.
if ! docker image inspect "$BUILDER" >/dev/null 2>&1; then
  echo "building $BUILDER (once)…"
  docker build -q -t "$BUILDER" - <<EOF
FROM $IMAGE
ENV RUSTUP_HOME=/usr/local/rustup \\
    CARGO_HOME=/usr/local/cargo \\
    PATH=/usr/local/cargo/bin:\$PATH
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends \\
      build-essential ca-certificates curl git pkg-config cmake perl >/dev/null \\
 && curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain $RUST_VERSION >/dev/null \\
 && chmod -R a+rwX /usr/local/rustup /usr/local/cargo \\
 && rm -rf /var/lib/apt/lists/*
EOF
fi

CID=$(docker create \
  -v "$ROOT":/src:ro \
  -v "$VOLUME":/cargo-target \
  -w /src \
  -e CARGO_TARGET_DIR=/cargo-target \
  "$BUILDER" sh -eu -c '
    rustc --version
    cargo build --release -p rally
    ldd "$CARGO_TARGET_DIR/release/rally" | head -5
    objdump -T "$CARGO_TARGET_DIR/release/rally" 2>/dev/null | grep -o "GLIBC_[0-9.]*" | sort -Vu | tail -1 || true
  ')
trap 'docker rm -f "$CID" >/dev/null 2>&1 || true' EXIT

docker start -a "$CID"
docker cp "$CID:/cargo-target/release/rally" "$ROOT/$OUT"

echo "built: $ROOT/$OUT"
