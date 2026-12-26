#!/usr/bin/env bash
# Bouwt de native Android-app (egui-codebase + FCM-push) tot een installeerbare APK via Gradle.
#   .so via cargo-ndk (NDK) -> app/src/main/jniLibs ; Firebase + Kotlin-service + verpakking via Gradle.
#
# Vereist ANDROID_SDK_ROOT (de nix-SDK, zie nix/android-sdk.nix), google-services.json in
# crates/p2000-ui/android/app/, en op PATH: cargo-ndk, gradle, een JDK 17. Meestal via:
#   SDK=$(nix build --impure --no-link --print-out-paths --file nix/android-sdk.nix)/libexec/android-sdk
#   nix shell nixpkgs#cargo-ndk nixpkgs#jdk17 nixpkgs#gradle -c env ANDROID_SDK_ROOT="$SDK" scripts/build-android.sh
# Installeren (MIUI: zet eerst "Installeren via USB" aan): adb install -r dist/android/p2000.apk
set -euo pipefail
cd "$(dirname "$0")/.."
source "$HOME/.cargo/env" 2>/dev/null || true

: "${ANDROID_SDK_ROOT:?zet ANDROID_SDK_ROOT naar de SDK (…/libexec/android-sdk)}"
export ANDROID_HOME="$ANDROID_SDK_ROOT"
NDK="$(ls -d "$ANDROID_SDK_ROOT"/ndk/* 2>/dev/null | head -1)"
export ANDROID_NDK_HOME="$NDK" ANDROID_NDK_ROOT="$NDK"
# Gradle heeft een JDK 17 nodig
if command -v java >/dev/null; then export JAVA_HOME="$(dirname "$(dirname "$(readlink -f "$(command -v java)")")")"; fi

APP=crates/p2000-ui/android
[ -f "$APP/app/google-services.json" ] || { echo "ontbreekt: $APP/app/google-services.json (uit Firebase)"; exit 1; }

echo "== 1. egui-.so cross-compile (cargo-ndk, arm64-v8a)"
rm -rf "$APP/app/src/main/jniLibs"
cargo ndk -t arm64-v8a -o "$APP/app/src/main/jniLibs" build --release -p p2000-ui --no-default-features --features android

echo "== 2. Gradle assembleDebug (Firebase + verpakking + ondertekenen)"
# Oude APK weg: Gradle werkt de zip anders stapsgewijs bij en laat de vorige .so (~11 MB) als dode ruimte staan
rm -rf "$APP/app/build/outputs/apk" "$APP/app/build/intermediates/apk"
( cd "$APP" && gradle --no-daemon --console=plain assembleDebug )

mkdir -p dist/android
cp "$APP/app/build/outputs/apk/debug/app-debug.apk" dist/android/p2000.apk
( cd dist/android && sha256sum p2000.apk > p2000.apk.sha256 )
echo "== klaar: dist/android/p2000.apk"
ls -la dist/android/p2000.apk
