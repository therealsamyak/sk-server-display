# Server Status Display for iOS

The iOS app shares the mobile GPUI dashboard. It reads battery, memory, storage
and uptime from iOS. It stores portraits and preferences in Documents. iOS may
include these in device backups according to your backup settings.
Battery status may be unavailable in Simulator.

## Build and run locally

Use an Apple silicon Mac with Xcode, the iOS Simulator runtime, a current Rust
toolchain and `cargo-gc`. The app supports iOS and iPadOS 16 and later. From
the repository root, with one Simulator booted, run:

```sh
rustup target add aarch64-apple-ios-sim
./ios/build.sh simulator
xcrun simctl install booted ios/target/aarch64-apple-ios-sim/release/StatusDisplay.app
xcrun simctl launch booted io.github.therealsamyak.serverstatusdisplay
```

For an ARM64 device build:

```sh
rustup target add aarch64-apple-ios
./ios/build.sh device
```

The device build produces an unsigned bundle at
`ios/target/aarch64-apple-ios/release/StatusDisplay.app`. Set `BUNDLE_ID` when
building if your development provisioning profile uses a different bundle ID.
For a device with Developer Mode enabled, use a development signing identity,
a matching profile that includes the device, and matching entitlements:

```sh
app=ios/target/aarch64-apple-ios/release/StatusDisplay.app
cp /path/to/development.mobileprovision "$app/embedded.mobileprovision"
codesign --force --sign 'Apple Development: Your Name (TEAMID)' \
    --entitlements /path/to/Entitlements.plist "$app"
xcrun devicectl device install app --device DEVICE_ID "$app"
```

## Wallpapers

Launch the app once to create its `portraits` folder. In Files, open **On My
iPhone** or **On My iPad**, find **Server Status Display**, and copy your JPEG
wallpapers into `portraits` with the `.jpg` extension. Reopen the app after
fully closing it, then tap **Wallpapers**. The app starts with a solid
background when the folder is empty.

In Simulator, you can copy files into the same folder from the Mac:

```sh
data=$(xcrun simctl get_app_container booted io.github.therealsamyak.serverstatusdisplay data)
cp /path/to/wallpaper.jpg "$data/Documents/portraits/"
```
