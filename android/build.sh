#!/bin/sh
# Builds the Rust core for both ARM targets, then the signed APK.
set -e
cd "$(dirname "$0")"
cargo ndk -t arm64-v8a -t armeabi-v7a -P 29 -o app/src/main/jniLibs build --release -p orbit-core
gradle --no-daemon -q assembleRelease
