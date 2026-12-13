#!/usr/bin/env bash
# Build a locally signed ARM64 test APK with the Android SDK, no Gradle plugins.
set -euo pipefail
cd "$(dirname "$0")"
: "${ANDROID_HOME:?Set ANDROID_HOME}" "${JAVA_HOME:?Set JAVA_HOME}"
ndk=${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.3.13750724}
tools=${BUILD_TOOLS:-$ANDROID_HOME/build-tools/35.0.0}
jar=${ANDROID_JAR:-$ANDROID_HOME/platforms/android-35/android.jar}
export PATH="$JAVA_HOME/bin:$tools:$PATH"
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android30-clang"
export CC_aarch64_linux_android="$CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384 --remap-path-prefix=$HOME=/build"
export CARGO_TARGET_DIR="$PWD/target"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../mobile/Cargo.toml)
out="$PWD/target/apk"
mkdir -p "$out" local
work=$(mktemp -d "$out/build.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/classes" "$work/dex" "$work/lib/arm64-v8a"
sources=(java/*.java)
name=status-display
case "${1:-}" in
    --test)
        sources+=(tests/*.java)
        name=status-display-test
        sed -e 's/<application /<application android:debuggable="true" /' \
            -e '/<\/manifest>/i\    <instrumentation android:name="io.github.therealsamyak.serverstatusdisplay.Offscreen" android:targetPackage="io.github.therealsamyak.serverstatusdisplay"/>' AndroidManifest.xml >"$work/AndroidManifest.xml"
        ;;
    "") cp AndroidManifest.xml "$work/" ;;
    *) echo "Usage: ./build.sh [--test]" >&2; exit 2 ;;
esac
cargo gc build --manifest-path ../mobile/Cargo.toml --release --locked --target aarch64-linux-android
"$bin/llvm-strip" --strip-unneeded target/aarch64-linux-android/release/libstatus_display.so -o "$work/lib/arm64-v8a/libstatus_display.so"
backend=$(cargo gc metadata --manifest-path ../mobile/Cargo.toml --locked --format-version 1 --filter-platform aarch64-linux-android |
    python3 -c 'import json, sys, pathlib; print(next(pathlib.Path(p["manifest_path"]).parent for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui-mobile"))')
sources+=("$backend/src/android/java/dev/gpui/mobile/GpuiPlatformView.java")
aapt2 compile --dir res -o "$work/resources.zip"
aapt2 link --java "$work" -I "$jar" --manifest "$work/AndroidManifest.xml" --version-code 300 --version-name "$version" -o "$work/base.apk" "$work/resources.zip"
javac --release 17 -classpath "$jar" -d "$work/classes" "${sources[@]}" "$work/io/github/therealsamyak/serverstatusdisplay/R.java"
d8 --lib "$jar" --min-api 30 --output "$work/dex" "$work"/classes/{dev/gpui/mobile,io/github/therealsamyak/serverstatusdisplay}/*.class
python3 - "$work" "$backend" <<'PY'
import sys, zipfile
from pathlib import Path
work = Path(sys.argv[1])
with zipfile.ZipFile(work / 'base.apk', 'a', zipfile.ZIP_DEFLATED) as apk:
    apk.write(work / 'dex/classes.dex', 'classes.dex')
    apk.write(work / 'lib/arm64-v8a/libstatus_display.so', 'lib/arm64-v8a/libstatus_display.so')
    apk.write(Path(sys.argv[2]) / 'LICENSE-APACHE', 'assets/gpui-mobile-LICENSE')
    apk.write('../LICENSE.md', 'assets/LICENSE.md')
PY
zipalign -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
# This is an individual development key. Never use it to publish a release.
umask 077
if [[ ! -f local/test.p12 ]]; then
    keytool -genkeypair -keystore local/test.p12 -storepass android -alias test -keyalg RSA \
        -keysize 3072 -validity 3650 -dname "CN=Status Display Local Test"
fi
apksigner sign --ks local/test.p12 --ks-pass pass:android --out "$out/$name.apk" "$work/aligned.apk"
apksigner verify "$out/$name.apk"
aapt2 dump permissions "$out/$name.apk"
