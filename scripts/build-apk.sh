#!/usr/bin/env bash
# Builds the Android app: Rust library for each processor, then the APKs.
#   scripts/build-apk.sh [debug|release] [abi…]
# Needs ANDROID_HOME with platform 36, build-tools 36 and an NDK (ANDROID_NDK_HOME), JDK 21,
# and cargo-ndk (cargo install cargo-ndk --locked).
set -euo pipefail
cd "$(dirname "$0")/.."

variant="${1:-release}"
shift || true
abis=("$@")
[ ${#abis[@]} -gt 0 ] || abis=(arm64-v8a armeabi-v7a x86_64)

: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME to the Android NDK}"

case "$variant" in
    debug) profile=() task=assembleDebug ;;
    release) profile=(--release) task=assembleRelease ;;
    *)
        echo "usage: $0 [debug|release] [abi…]" >&2
        exit 2
        ;;
esac

targets=()
for abi in "${abis[@]}"; do targets+=(-t "$abi"); done

# Android 15 devices can use 16 kB memory pages.
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"
cargo ndk "${targets[@]}" --platform 26 -o android/app/src/main/jniLibs \
    build --package sillon-android --lib --locked "${profile[@]}"

(cd android && ./gradlew "$task")
find android/app/build/outputs/apk -name '*.apk' -exec ls -lh {} +
