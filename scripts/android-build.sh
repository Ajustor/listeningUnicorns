#!/usr/bin/env bash
# Builds a signed debug APK of the app, without Gradle (adapted from Rune's
# scripts/android-run.sh, MIT).
# Usage: scripts/android-build.sh [--release] [--abi arm64-v8a|x86_64] [--install]
# Needs: ANDROID_HOME (platform + build-tools), an NDK, kotlinc and keytool.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="debug"; PROFILE_ARGS=(); ABI="arm64-v8a"; INSTALL=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --release) PROFILE="release"; PROFILE_ARGS=(--release) ;;
    --abi) shift; ABI="$1" ;;
    --install) INSTALL=1 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
case "$ABI" in
  arm64-v8a) TARGET="aarch64-linux-android" ;;
  x86_64) TARGET="x86_64-linux-android" ;;
  *) echo "unsupported ABI: $ABI" >&2; exit 2 ;;
esac

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
[ -d "$SDK" ] || { echo "ANDROID_HOME is not set" >&2; exit 1; }
NDK="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-$(ls -1d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -n 1)}}"
[ -d "$NDK" ] || { echo "Android NDK not found" >&2; exit 1; }
PLATFORM_DIR="$(ls -1d "$SDK"/platforms/android-* | sort -V | tail -n 1)"
BUILD_TOOLS="$(ls -1d "$SDK"/build-tools/* | sort -V | tail -n 1)"
ANDROID_JAR="$PLATFORM_DIR/android.jar"
case "$(uname -s)" in Linux) PREBUILT=linux-x86_64 ;; Darwin) PREBUILT=darwin-x86_64 ;; esac
NDK_BIN="$NDK/toolchains/llvm/prebuilt/$PREBUILT/bin"
CC_PATH="$(ls -1 "$NDK_BIN/$TARGET"*-clang | sort -V | tail -n 1)"
TARGET_ENV="${TARGET//-/_}"; TARGET_UPPER="$(printf '%s' "$TARGET_ENV" | tr '[:lower:]' '[:upper:]')"
export "CC_${TARGET_ENV}=$CC_PATH" "AR_${TARGET_ENV}=$NDK_BIN/llvm-ar" "CARGO_TARGET_${TARGET_UPPER}_LINKER=$CC_PATH"
export "CXX_${TARGET_ENV}=${CC_PATH}++"

echo "Building music-player for $TARGET ($PROFILE)…"
cargo build --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p music-player --lib "${PROFILE_ARGS[@]}"
SO="$ROOT/target/$TARGET/$PROFILE/libmusic_player.so"

# Rune's Kotlin host (dev.rune.RuneActivity) lives in the Rune checkout.
RUNE_DIR="$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --format-version 1 \
  | python3 -c 'import json,sys,os; m=json.load(sys.stdin); print(next(os.path.dirname(p["manifest_path"]) for p in m["packages"] if p["name"]=="rune"))')"

OUT="$ROOT/target/android/$ABI"
rm -rf "$OUT"; mkdir -p "$OUT/dex" "$OUT/apk/lib/$ABI"
kotlinc -cp "$ANDROID_JAR" -jvm-target 11 -d "$OUT/classes.jar" "$RUNE_DIR"/android/src/main/java/dev/rune/*.kt
KOTLIN_HOME="$(cd "$(dirname "$(command -v kotlinc)")/.." && pwd)"
STDLIB="$(ls "$KOTLIN_HOME"/lib/kotlin-stdlib.jar "$KOTLIN_HOME"/libexec/lib/kotlin-stdlib.jar 2>/dev/null | head -n 1 || true)"
"$BUILD_TOOLS/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$OUT/dex" "$OUT/classes.jar" ${STDLIB:+"$STDLIB"}

"$BUILD_TOOLS/aapt2" link -I "$ANDROID_JAR" --manifest "$ROOT/android/AndroidManifest.xml" -o "$OUT/unaligned.apk"
cp "$OUT/dex/classes.dex" "$OUT/apk/classes.dex"
cp "$SO" "$OUT/apk/lib/$ABI/libmusic_player.so"
# oboe (audio) links the shared C++ runtime.
cp "$NDK/toolchains/llvm/prebuilt/$PREBUILT/sysroot/usr/lib/$TARGET/libc++_shared.so" "$OUT/apk/lib/$ABI/" 2>/dev/null || true
(cd "$OUT/apk" && zip -q -r "$OUT/unaligned.apk" classes.dex lib)
"$BUILD_TOOLS/zipalign" -f -p 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"
keytool -genkeypair -noprompt -keystore "$OUT/debug.keystore" -storepass android -keypass android \
  -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Debug,O=Music,C=FR" >/dev/null 2>&1
APK="$OUT/music-player-$ABI.apk"
"$BUILD_TOOLS/apksigner" sign --ks "$OUT/debug.keystore" --ks-pass pass:android --key-pass pass:android --out "$APK" "$OUT/aligned.apk"
echo "APK : $APK"

if [ "$INSTALL" -eq 1 ]; then
  adb install -r "$APK"
  adb shell pm grant com.ajustor.musicplayer android.permission.READ_MEDIA_AUDIO 2>/dev/null || true
  adb shell am start -n com.ajustor.musicplayer/dev.rune.RuneActivity
fi
