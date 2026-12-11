#!/usr/bin/env bash
# Builds a signed debug APK of the app, without Gradle (adapted from Rune's
# scripts/android-run.sh, MIT).
# Usage: scripts/android-build.sh [--release] [--abi arm64-v8a|x86_64] [--install]
# Needs: ANDROID_HOME (platform + build-tools), an NDK, kotlinc and keytool.
#
# Signing: set ANDROID_KEYSTORE (path), ANDROID_KEYSTORE_PASSWORD and
# optionally ANDROID_KEY_ALIAS (default "listening-unicorns"). Without them a local
# key is created once in ~/.android/listening-unicorns.keystore. Android only
# installs an update over an app signed with the same key: keep it.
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

echo "Building listening-unicorns for $TARGET ($PROFILE)…"
cargo build --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p listening-unicorns --lib "${PROFILE_ARGS[@]}"
SO="$ROOT/target/$TARGET/$PROFILE/liblistening_unicorns.so"

# Rune's Kotlin host (dev.rune.RuneActivity) lives in the Rune checkout.
RUNE_DIR="$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --format-version 1 \
  | python3 -c 'import json,sys,os; m=json.load(sys.stdin); print(next(os.path.dirname(p["manifest_path"]) for p in m["packages"] if p["name"]=="rune"))')"

# Fail now rather than ship an APK whose library Android cannot load
# (missing C++ runtime, symbol absent at minSdk 26, no JNI_OnLoad…).
MIN_CC="$(ls -1 "$NDK_BIN/$TARGET"26-clang 2>/dev/null || echo "$CC_PATH")"
python3 "$RUNE_DIR/../../scripts/check_android_so.py" --so "$SO" --clang "$MIN_CC" \
  --nm "$NDK_BIN/llvm-nm" --readelf "$NDK_BIN/llvm-readelf" --require-symbol JNI_OnLoad

OUT="$ROOT/target/android/$ABI"
rm -rf "$OUT"; mkdir -p "$OUT/dex" "$OUT/apk/lib/$ABI"
kotlinc -cp "$ANDROID_JAR" -jvm-target 11 -d "$OUT/classes.jar" "$RUNE_DIR"/android/src/main/java/dev/rune/*.kt \
  "$ROOT"/android/java/com/ajustor/listeningunicorns/*.kt
KOTLIN_HOME="$(cd "$(dirname "$(command -v kotlinc)")/.." && pwd)"
STDLIB="$(ls "$KOTLIN_HOME"/lib/kotlin-stdlib.jar "$KOTLIN_HOME"/libexec/lib/kotlin-stdlib.jar 2>/dev/null | head -n 1 || true)"
"$BUILD_TOOLS/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$OUT/dex" "$OUT/classes.jar" ${STDLIB:+"$STDLIB"}

# versionName/versionCode follow the crate version (x.y.z -> x*10000+y*100+z).
VERSION="$(awk -F'"' '/^version[[:space:]]*=/{print $2; exit}' "$ROOT/crates/app/Cargo.toml")"
IFS=. read -r V_MAJ V_MIN V_PATCH <<< "${VERSION%%-*}"
VERSION_CODE=$(( V_MAJ * 10000 + V_MIN * 100 + V_PATCH ))
sed -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$VERSION_CODE\"/" \
    -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"$VERSION\"/" \
    "$ROOT/android/AndroidManifest.xml" > "$OUT/AndroidManifest.xml"
# Resources: the launcher icon (android/res, drawn by scripts/draw-icon.py).
"$BUILD_TOOLS/aapt2" compile --dir "$ROOT/android/res" -o "$OUT/res.zip"
"$BUILD_TOOLS/aapt2" link -I "$ANDROID_JAR" --manifest "$OUT/AndroidManifest.xml" -R "$OUT/res.zip" --auto-add-overlay \
  -o "$OUT/unaligned.apk"
cp "$OUT/dex/classes.dex" "$OUT/apk/classes.dex"
cp "$SO" "$OUT/apk/lib/$ABI/liblistening_unicorns.so"
(cd "$OUT/apk" && zip -q -r "$OUT/unaligned.apk" classes.dex lib)
"$BUILD_TOOLS/zipalign" -f -p 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"
KEYSTORE="${ANDROID_KEYSTORE:-$HOME/.android/listening-unicorns.keystore}"
# Password: $ANDROID_KEYSTORE_PASSWORD, else the file next to the keystore.
if [ -z "${ANDROID_KEYSTORE_PASSWORD:-}" ] && [ -f "$KEYSTORE.password" ]; then
  KS_PASS="$(cat "$KEYSTORE.password")"
else
  KS_PASS="${ANDROID_KEYSTORE_PASSWORD:-android}"
fi
KEY_ALIAS="${ANDROID_KEY_ALIAS:-listening-unicorns}"
if [ ! -f "$KEYSTORE" ]; then
  mkdir -p "$(dirname "$KEYSTORE")"
  keytool -genkeypair -noprompt -keystore "$KEYSTORE" -storepass "$KS_PASS" -keypass "$KS_PASS" \
    -alias "$KEY_ALIAS" -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=listeningUnicorns,C=FR" >/dev/null 2>&1
  echo "Nouvelle clé de signature : $KEYSTORE (garde-la pour les mises à jour)"
fi
APK="$OUT/listening-unicorns-$ABI.apk"
"$BUILD_TOOLS/apksigner" sign --ks "$KEYSTORE" --ks-key-alias "$KEY_ALIAS" --ks-pass "pass:$KS_PASS" --key-pass "pass:$KS_PASS" \
  --out "$APK" "$OUT/aligned.apk"
echo "APK : $APK"

if [ "$INSTALL" -eq 1 ]; then
  adb install -r "$APK"
  adb shell pm grant com.ajustor.listeningunicorns android.permission.READ_MEDIA_AUDIO 2>/dev/null || true
  adb shell am start -n com.ajustor.listeningunicorns/.MusicActivity
fi
