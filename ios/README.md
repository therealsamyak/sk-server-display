# Server Status Display for iOS

The iOS app shares the mobile GPUI dashboard. It reads battery, memory and storage
from iOS. It stores portraits and preferences in Documents. iOS may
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
building to match your app's development profile. The widget's identifier is
the app's identifier plus `.widget`. Use development provisioning profiles and
entitlements that match each identifier and include the device. Enable
Developer Mode on the device, then sign the widget before signing the app.

```sh
app=ios/target/aarch64-apple-ios/release/StatusDisplay.app
widget="$app/PlugIns/StatusDisplayWidget.appex"
identity='Apple Development: Your Name (TEAMID)'
cp /path/to/widget.mobileprovision "$widget/embedded.mobileprovision"
cp /path/to/app.mobileprovision "$app/embedded.mobileprovision"
codesign --force --sign "$identity" --entitlements /path/to/widget-entitlements.plist "$widget"
codesign --force --sign "$identity" --entitlements /path/to/app-entitlements.plist "$app"
codesign --verify --deep --strict "$app"
xcrun devicectl device install app --device DEVICE_ID "$app"
```

## Home Screen widgets

Touch and hold the Home Screen, choose **Add Widget**, and search for
**Server Status Display**. Add the small **Device Status** widget to see local
battery, memory and storage. Each timeline asks WidgetKit for a new
sample after 30 minutes. iOS decides when to refresh. **Sample age** shows how
long ago the displayed readings were taken. A dash marks an unavailable reading.

The widget picker also offers five medium widgets. Each has a **Demo** label.

- **Infrastructure Overview** shows host, container, service and agent totals.
- **Containers** shows running, restarting and stopped containers and CPU load.
- **Coding Agent Usage** shows daily and weekly token totals, daily usage by agent
  and the cached share.
- **Service Health** shows public endpoints, internal services and backup health.
- **Fleet & Disks** shows storage, CPU, memory and disk health.

Demo widgets use fixed sample data bundled with the extension. They work offline
and require no accounts or configuration. Building the WidgetKit extension and
checking the widget picker requires macOS, Xcode and the iOS SDK.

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
