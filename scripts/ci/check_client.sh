#!/bin/sh
set -eu

# Keep the two real frontend build graphs separate from library coverage.
case "${1:-}" in
  portable) packages="nasm" ;;
  linux) packages="cmake nasm pkg-config libasound2-dev libwayland-dev libxkbcommon-dev libx11-dev libxcb1-dev" ;;
  android) packages="cmake nasm pkg-config libwayland-dev libxkbcommon-dev libx11-dev libxcb1-dev" ;;
  *) echo "usage: $0 portable|linux|android" >&2; exit 2 ;;
esac

apt-get update
apt-get install -y --no-install-recommends $packages

case "$1" in
  portable)
    cargo metadata --locked --format-version 1 > /dev/null
    cargo test --locked --manifest-path crates/codec/Cargo.toml --workspace
    cargo test --locked --manifest-path crates/rtc-wire/Cargo.toml
    cargo test --locked --manifest-path crates/net/Cargo.toml --lib
    cargo check --locked --manifest-path crates/client-core/Cargo.toml --no-default-features
    cargo test --locked --manifest-path crates/client-core/Cargo.toml --all-features
    ;;
  linux)
    cargo build --locked --no-default-features --features controller --bin Yonder
    cargo test --locked --no-default-features --features controller --lib --bins
    ;;
  android)
    # Host tests cover the screen and controller logic, not JNI or the APK.
    cargo test --locked --manifest-path android/native/Cargo.toml --features host-preview --lib
    ;;
esac
