#!/bin/bash
# The build tools, at the versions virtax itself pins, for the user who runs this; packages by sudo, where some are missing.
set -euo pipefail
needs() { command -v cc pkg-config protoc zstd curl git > /dev/null && [ "$(command -v cc pkg-config protoc zstd curl git | wc -l)" = 6 ]; }
needs || { sudo apt-get update -q > /dev/null; sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends build-essential pkg-config protobuf-compiler zstd curl git ca-certificates > /dev/null; }
export PATH=$HOME/.cargo/bin:$PATH
command -v rustup >/dev/null || curl -fsSL --retry 6 --retry-all-errors https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
rustup toolchain install 1.100 --profile minimal --component clippy,rustfmt
rustup toolchain install nightly-2026-11-26 --profile minimal --component rust-src,rustfmt,clippy
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
curl -fsSL --retry 6 --retry-all-errors -o "$t/l.zst" https://github.com/aya-rs/bpf-linker/releases/download/v0.13.0/bpf-linker-x86_64-unknown-linux-musl.tar.zst
echo "0e9b2b30f68898177f1cb6f0ecbfa909a82479473a49a0ef66529fd088e3e410  $t/l.zst" | sha256sum -c --quiet
tar --zstd -xf "$t/l.zst" -C "$t"; install -m755 "$t/bpf-linker" "$HOME/.cargo/bin/"
bpf-linker --version
