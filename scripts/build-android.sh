#!/bin/sh
# Build the Android APK locally (no CI needed).
# Needs a JDK (17-21), the Android SDK (compileSdk 35) and Gradle.
# Defaults match this machine's local toolchain in ~/.local/share/wgs-tools
# and ~/Android/Sdk; override with JAVA_HOME / ANDROID_HOME / GRADLE.
set -e
cd "$(dirname "$0")/../android"

export JAVA_HOME="${JAVA_HOME:-$HOME/.local/share/wgs-tools/jdk-21.0.13.1+2}"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
GRADLE_BIN="${GRADLE:-$HOME/.local/share/wgs-tools/gradle-8.10.2/bin/gradle}"

if [ ! -x "$GRADLE_BIN" ]; then
  echo "gradle not found at $GRADLE_BIN (set GRADLE=/path/to/gradle)" >&2
  exit 1
fi

printf 'sdk.dir=%s\n' "$ANDROID_HOME" > local.properties
"$GRADLE_BIN" --no-daemon assembleRelease "$@"
echo "APK: android/app/build/outputs/apk/release/app-release.apk"
