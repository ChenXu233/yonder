#!/bin/sh
# Provision Android SDK/NDK/JDK/cargo-apk on a Debian Linux CI runner and build the
# two single-ABI release APKs into target/dist (signed via yonder-android-signing.yml).
set -eu

cd "$(dirname "$0")/../.."

NDK_VERSION="27.0.12077973"
BUILD_TOOLS_VERSION="35.0.0"
SDK_PLATFORM="android-35"
CMDLINE_TOOLS_REV="11076708"
CARGO_APK_VERSION="0.10.0"

apt-get update
apt-get install -y --no-install-recommends \
    python3 curl unzip ca-certificates openjdk-17-jdk-headless \
    cmake ninja-build make build-essential pkg-config xz-utils

export JAVA_HOME="/usr/lib/jvm/java-17-openjdk-amd64"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
unset ANDROID_SDK_ROOT || true

mkdir -p "$ANDROID_HOME/cmdline-tools"
if [ ! -x "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" ]; then
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    curl -fsSL --retry 3 "https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE_TOOLS_REV}_latest.zip" -o "$tmp/cmdtools.zip"
    mkdir -p "$tmp/unpack"
    unzip -q "$tmp/cmdtools.zip" -d "$tmp/unpack"
    rm -rf "$ANDROID_HOME/cmdline-tools/latest"
    mv "$tmp/unpack/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
    rm -rf "$tmp"
    trap - EXIT
fi

export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$JAVA_HOME/bin:$PATH"

yes | sdkmanager --sdk_root="$ANDROID_HOME" --licenses >/dev/null
sdkmanager --sdk_root="$ANDROID_HOME" \
    "platforms;$SDK_PLATFORM" \
    "build-tools;$BUILD_TOOLS_VERSION" \
    "platform-tools" \
    "ndk;$NDK_VERSION"

export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$NDK_VERSION"
export ANDROID_PLATFORM="android-28"
export ANDROID_STL="c++_static"

rustup target add aarch64-linux-android armv7-linux-androideabi

if ! command -v cargo-apk >/dev/null 2>&1; then
    cargo install cargo-apk --version "$CARGO_APK_VERSION" --locked
fi

python3 scripts/ci/build_android_apks.py
ls -lh target/dist/Yonder-*-android-arm*.apk
