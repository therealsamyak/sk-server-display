#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

case "${1:-simulator}" in
    simulator)
        sdk=iphonesimulator
        platform=iPhoneSimulator
        rust_target=aarch64-apple-ios-sim
        ;;
    device)
        sdk=iphoneos
        platform=iPhoneOS
        rust_target=aarch64-apple-ios
        ;;
    *) echo "Usage: ./build.sh [simulator|device]" >&2; exit 2 ;;
esac

if [[ "$(uname -s)" != Darwin ]]; then
    echo "The iOS app build requires macOS and Xcode." >&2
    exit 1
fi
sdk_root="$(xcrun --sdk "$sdk" --show-sdk-path)"
minimum=$(/usr/libexec/PlistBuddy -c 'Print :MinimumOSVersion' Info.plist)
clang_target="arm64-apple-ios$minimum"
if [[ "$sdk" = iphonesimulator ]]; then
    clang_target="$clang_target-simulator"
fi

export CARGO_TARGET_DIR="$PWD/target"
export IPHONEOS_DEPLOYMENT_TARGET="$minimum"
export SDKROOT="$sdk_root"
output="$CARGO_TARGET_DIR/$rust_target/release"
mkdir -p "$output"
work=$(mktemp -d "$output/build.XXXXXX")
trap 'rm -rf "$work"' EXIT

cargo gc rustc --manifest-path ../mobile/Cargo.toml --crate-type staticlib --release --locked --lib --target "$rust_target" --color never \
    -- --print native-static-libs 2>&1 | tee "$work/rustc.log"
if ! read -r -a native_libs < <(sed -n 's/^note: native-static-libs: //p' "$work/rustc.log"); then
    echo "Rust did not report its static library link arguments." >&2
    exit 1
fi

app="$work/StatusDisplay.app"
mkdir "$app"
cp Info.plist PrivacyInfo.xcprivacy ../LICENSE.md "$app/"
bundle_id=${BUNDLE_ID:-io.github.therealsamyak.serverstatusdisplay}
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' Info.plist)
build_number=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' Info.plist)
/usr/libexec/PlistBuddy \
    -c "Set :CFBundleSupportedPlatforms:0 $platform" \
    -c "Set :CFBundleIdentifier $bundle_id" \
    "$app/Info.plist"
icon=../android/res/drawable-nodpi/icon.png
for size in 120:60@2x 180:60@3x 152:76@2x 167:83.5@2x; do
    pixels=${size%:*}
    sips --resampleHeightWidth "$pixels" "$pixels" "$icon" \
        --out "$app/AppIcon-${size#*:}.png" >/dev/null
done

xcrun --sdk "$sdk" clang -target "$clang_target" -isysroot "$sdk_root" -fobjc-arc \
    -fapplication-extension -O2 -c StatusMetrics.m -o "$work/StatusMetrics.o"
xcrun --sdk "$sdk" clang -target "$clang_target" -isysroot "$sdk_root" -fobjc-arc \
    -O2 -Wl,-dead_strip main.m "$work/StatusMetrics.o" "$output/libstatus_display.a" \
    -framework UIKit -framework Metal -framework QuartzCore -framework Foundation \
    -framework CoreGraphics -framework CoreText -framework UniformTypeIdentifiers \
    "${native_libs[@]}" -o "$app/StatusDisplay"

widget="$app/PlugIns/StatusDisplayWidget.appex"
mkdir -p "$widget"
cp widget/Info.plist PrivacyInfo.xcprivacy "$widget/"
/usr/libexec/PlistBuddy \
    -c "Set :CFBundleSupportedPlatforms:0 $platform" \
    -c "Set :CFBundleIdentifier $bundle_id.widget" \
    -c "Add :CFBundleShortVersionString string $version" \
    -c "Add :CFBundleVersion string $build_number" \
    -c "Add :MinimumOSVersion string $minimum" \
    "$widget/Info.plist"
xcrun --sdk "$sdk" swiftc -target "$clang_target" -sdk "$sdk_root" -parse-as-library \
    -application-extension -Xlinker -e -Xlinker _NSExtensionMain -module-name StatusDisplayWidget -O \
    -import-objc-header StatusMetrics.h widget/StatusDisplayWidget.swift \
    widget/InfrastructureWidgets.swift "$work/StatusMetrics.o" \
    -framework UIKit -framework Foundation -o "$widget/StatusDisplayWidget"

if [[ "$sdk" = iphonesimulator ]]; then
    codesign --force --sign - "$widget"
    codesign --force --sign - "$app"
fi
rm -rf "$output/StatusDisplay.app"
mv "$app" "$output/StatusDisplay.app"
echo "$output/StatusDisplay.app"
