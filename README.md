## ADBuddy (`adb`-buddy)

**Keep building. Leave Android Studio closed.**

Using Android Studio less these days? Maybe you've moved to Cursor. Maybe agents are writing your code.

But you still need to capture screenshots, record bugs, inspect Logcat, and create emulators. You want to check your UI in dark mode or switch to three-button navigation without digging through device settings.

ADBuddy fills that gap: a small, native macOS app for everyday Android device tasks. Leave Android Studio closed.

[**Download ADBuddy for macOS**](https://github.com/androperator/adbuddy/releases/latest) · [Getting started](#get-started) · [MCP setup](apps/mac/docs/mcp.md)

## Device and app controls

![ADBuddy showing a connected phone, running emulators, and one-click device controls](apps/mac/docs/images/main-window.png)

### Switch between light and dark mode

![Device controls with the Toggle Dark Theme tooltip visible](apps/mac/docs/images/dark-theme.png)

### Handy shortcuts a click away

![Foreground App menu with Clear App Data and Restart highlighted](apps/mac/docs/images/app-actions.png)

### Toggle system navigation styles

![Device Settings menu with Use 3-Button Navigation highlighted](apps/mac/docs/images/device-navigation.png)

## Advanced screenshots and screen recording

![ADBuddy screen recording options with bit rate, native-resolution percentage, Show taps, and Start Recording controls](apps/mac/docs/images/screen-recording.png)

Record bugs as they happen, even while rotating a device or opening and closing a foldable. ADBuddy's dedicated recorder keeps capturing the whole sequence. Rotation stays in one clip; changes in screen size produce separate, numbered clips.

Choose your recording quality, make taps visible, and add device frames to screenshots and recordings. Record for up to three minutes per session. Captures are saved in one folder and copied to your clipboard, ready to share in a bug report or with your agent.

[More about capture support →](apps/mac/docs/recording-backend.md)

## Native macOS Logcat viewer

![Logcat filtering sample emulator messages, with debug, info, warning, and error colors](apps/mac/docs/images/logcat.png)

Open a Logcat window for each device. Filter by app or severity, search as you type, and jump straight to crashes and exceptions. Pause the stream, wrap long messages, and copy the lines you need.

*Sample messages shown. [Explore Logcat controls →](apps/mac/docs/logcat.md)*

## Emulator creation and management

![Create Android Emulator with a Pixel hardware profile, Android image, name, and storage controls](apps/mac/docs/images/emulator-creator.png)

Pick a phone, tablet, foldable, watch, TV, or another available device type. Choose an Android image, give it a name, and **Create & Start**.

Manage existing emulators alongside your connected devices. Start, stop, cold boot, or find their files without opening Android Studio.

*Emulator creation and deletion require Node.js 24+. [Setup details →](apps/mac/docs/usage.md#create-and-manage-emulators)*

## Pretty Android emulator icons and names

Three identical icons named `qemu-system-aarch64`? Nah. Give each emulator a device icon and its AVD name in the Dock and app switcher.

**Without appearance tweaks:**

![App switcher with identical Android emulator icons and a generic process name](apps/mac/Resources/EmulatorTweaks/emulator-app-switcher-before.png)

**With ADBuddy's optional appearance tweaks:**

![App switcher with distinct tablet, phone, and watch icons and a Pixel_9 label](apps/mac/Resources/EmulatorTweaks/emulator-app-switcher-after.png)

## MCP tools for coding agents

ADBuddy includes a local MCP server so your agent can discover devices, start or stop emulators, and save screenshots and recordings. You and your agent use the same media folder and recording defaults.

[Connect your agent →](apps/mac/docs/mcp.md)

## Get started

1. [Download the latest release](https://github.com/androperator/adbuddy/releases/latest), unzip it, and move **ADBuddy.app** to Applications. Choose Apple silicon (`arm64`), Intel (`x86_64`), or the universal download for either.
2. Install the **Android SDK**, including ADB (`platform-tools`), if you haven't already. ADBuddy finds the standard `~/Library/Android/sdk` location automatically.
3. Connect a device with USB debugging enabled, or start an emulator. Open ADBuddy and get to work.

The Homebrew cask in [androperator/homebrew-tap](https://github.com/androperator/homebrew-tap) also installs the app once published:

```sh
brew install --cask androperator/tap/adbuddy
```

Update Homebrew installations with `brew upgrade --cask androperator/tap/adbuddy`.

Requires **macOS 14 or newer**. Emulator creation and deletion also need **Node.js 24+** and the SDK's emulator tools. Emulator appearance tweaks need **Node.js 22+**. [Setup, preferences, and workflow details →](apps/mac/docs/usage.md)

## Build and contribute

The Mac app lives in [`apps/mac`](apps/mac) and is written in Swift and SwiftUI. To build and launch it locally:

```sh
scripts/build_and_run.sh
```

See the [development guide](apps/mac/docs/development.md) for prerequisites and tests, [app architecture](apps/mac/docs/architecture.md) for the code layout, and [product scope](apps/mac/docs/product-scope.md) for supported workflows and current limits. [Release notes](CHANGELOG.md) cover what's new.

The [project architecture](docs/architecture.md) covers the repository layout and where ADBuddy is heading.

## License

[Apache 2.0](LICENSE). Copyright © 2026 Action Launcher Pty Ltd.

Bundled components retain their own licenses. See the [recording backend notices](apps/mac/docs/recording-backend.md), [emulator helper provenance](apps/mac/vendor/emulator/README.md), and [emulator appearance tweaks attribution](apps/mac/vendor/emulator-tweaks/README.md).

Written by clankers. Engineered by [@chrismlacy](https://x.com/chrismlacy).
