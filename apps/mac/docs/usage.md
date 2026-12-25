# Using ADBuddy

Setup and workflow details for the features shown in the [README](../../../README.md).

## Android SDK setup

ADBuddy requires macOS 14 or newer and an Android SDK containing `platform-tools/adb`.
Enable USB debugging on a physical device and approve the connection on the device,
or start an Android emulator.

ADBuddy checks `ANDROID_HOME`, then `ANDROID_SDK_ROOT`, then
`~/Library/Android/sdk`. It does not rely on the GUI application inheriting
a useful shell `PATH`. Missing tools and unavailable devices appear in the app.

## Install APK

Choose **Install APK** from the toolbar or menu bar, open an APK through Finder,
or drop one onto a usable connected-device row. The install sheet supports one
ordinary `.apk` file at a time and can target multiple devices. An existing
compatible build is replaced and keeps its data. ADBuddy does not enable app downgrades or uninstall an app implicitly.

Select **Open after install** to launch the app when its APK exposes a launcher
activity and the Android SDK includes `aapt2` in `build-tools`. A successful
install remains successful if that optional launch step is unavailable. Split
APKs, `.apks` archives, and Android App Bundles are not supported yet.

If somebody else has leased a device, ADBuddy asks before it installs, opens a link, changes a
setting or acts on an app there.

## Media destination

Screenshots and screen recordings share one destination. It defaults to
`~/Screenshots`. The destination, automatic clipboard-copy and Finder
reveal preferences, and screen-recording options are saved in `UserDefaults`.
Automatic screenshot and recording copying defaults to enabled; automatic
Finder reveal defaults to disabled. Use **ADBuddy → Settings…** to change them,
using the Screenshots tab for shared media settings or Logcat for severity colors.
The General tab controls menu bar visibility and success banners. Recording
options are chosen when starting a recording and remembered for next time.

## Logcat

Select **Open Logcat** beside a connected device in the main window or its
menu-bar submenu. Each device gets its own window with up to 5,000 recent
messages followed by its live stream. The toolbar provides an editable
application-ID filter, a minimum severity, local search with `⌘F`, a one-click
crash and exception filter, pause/resume, clear, follow, and column controls.
PID, TID, and Application ID are hidden by default. Column visibility, order,
widths, and message wrapping are saved across windows and app launches.
Select rows and press `⌘C` to copy readable text.

Logcat keeps at most 50,000 entries per window. Disconnecting a device retains
its visible logs, and the window goes on after the last entry once it is back. A gray row says
where entries are missing, for example because the device no longer has them. Times are in the
time zone of your Mac. Logcat needs Android 7, or Android 8 to choose an application.

## Foreground app actions

Use the app-actions menu beside a usable device, or its **Foreground App** menu
in the menu bar, for lifecycle actions without entering a package name.
ADBuddy resolves the app currently in the foreground on that device when an
action begins. It can start, kill, restart, clear app data, or clear data and
restart that app. Uninstall shows a confirmation with the resolved package name
before removing it.

## DroidSim apps

DroidSim opens a single Android app in its own Mac window, without a home screen
or system interface. It appears on Apple silicon Macs where DroidSim is
already set up through `~/.android/bin/android-cli`; ADBuddy does not install it.

Choose **Install APK** as you would for any device, select **DroidSim** in the
install sheet, and pick a device profile. You can select connected devices at the
same time. The app always opens straight away in DroidSim and appears under
**Connected Android Devices** while it runs, where you can see its screen size and
Android version, take a screenshot, or stop it. Closing its window also stops it.
App data is kept for the next time you open the same app and profile.

Recording, Logcat, mirroring, device settings, links, and app actions are not
available for DroidSim apps.

## Create and manage emulators

Choose **Create Android Emulator** in the main toolbar. Select a device type,
hardware profile, Android image, unique name, and maximum storage size.
Choose **Create** to leave it stopped or **Create & Start** to launch it.
Images already installed are marked with a drive icon; downloadable images
are marked with a download icon. Disk space is allocated as needed.

Creation needs the Android SDK's emulator, its command-line tools and a Java that they can use,
such as the one in Android Studio. If the image is not installed, ADBuddy asks before it downloads
it, because that accepts the licenses of the Android SDK. It never
replaces an existing emulator. Settings → Emulators lets you choose another Java.

Start a stopped emulator from its play button or by double-clicking its row.
Its menu also offers Cold Boot, Reveal in Finder, and confirmed deletion.
Running emulators have a stop button; double-click one to reveal its window.
Wipe Data and Start requires confirmation because it removes installed apps
and settings. Advanced AVD configuration and snapshot management are not included.

If coding agents on this Mac reserve emulators with `adbuddy`, `@androperator/emulator` or
Androperator, ADBuddy shows who is using each one and until when. On Apple silicon
it will not start, stop, wipe or delete an emulator that another task is using. If a task ended
without giving its emulator back, choose **Clear Leftover Lease…** from the
emulator's menu.

## Android Auto

Choose **Create Android Emulator** in the main toolbar, then select
**Android Auto** as the device type. If the Desktop Head Unit is not installed, choose
**Install…** and accept the licenses of the Android SDK. That needs the SDK's command-line tools and Java.
The package stays in your SDK. Then choose a connected phone, and click
**Start Android Auto**. If another task has leased the phone, ADBuddy asks first.

On the phone, update Android Auto, enable Android Auto developer mode, select
**Start head unit server**, enable **Add new cars to Android Auto**, and unlock
the screen. Accept the first connection prompts on the phone. The panel links
to [Google's setup guide](https://developer.android.com/training/cars/testing/dhu).

**Stop**, closing the DHU window, or quitting ADBuddy ends the session and
removes its temporary ADB forward. Closing Create Android Emulator retains the session; reopen the window
and select Android Auto to stop it. One DHU session runs at a time.
The session indicator describes the process lifetime, not a verified connection
to Android Auto. Existing ADB forwards are retained.

Select **Automotive** in the same device-type picker for Android Automotive OS.
DHU console commands, USB accessory
transport and custom car configurations are not exposed in this initial UI.

## macOS emulator appearance

Settings → Emulators shows an `ugly` or `pretty` appearance tag and offers
**Learn More…** using bundled `@androperator/emulator-macos-tweaks` 1.0.4.
The preview compares original and tweaked icons and links to the open-source
project. The installed and supported versions appear in Settings; backup information
lives under **Details**.

Healthy applied tweaks open an info-only preview with **Done** and **Repair…**.
Applying or repairing requires a fresh signing acknowledgment before **Make Pretty**:
Google's signature is replaced by a local ad-hoc signature while retaining
entitlements and hardened runtime on the private copy. **Restore Original** switches
ADBuddy back to the stock SDK executable. No developer certificate or private key is used.

ADBuddy applies the patch to a private copy of the emulator package. Restart
running emulators to see changes. If a customized launch fails during startup and has
certainly ended, ADBuddy retries once with the stock SDK. If that is not certain, it asks you to
choose **Clear Leftover Lease…** first. **Wipe Data and Start** uses the stock SDK
directly so a destructive launch is never repeated. Terminal, Android Studio, and
MCP use the stock SDK.

The patch supports Apple Silicon builds when the executable structure and
embedded icons match. Applying the patch requires Node.js 22+. The native
launcher can then start the customized emulator without Node.js.

If an older ADBuddy release modified the shared SDK, **Restore Original** uses
its verified backup when available. If the backup is missing, reinstall Android
Emulator through Android Studio’s SDK Manager. Patches installed with a custom
standalone CLI backup directory must be managed through that CLI directory.

## Agent access

The bundled local MCP server lets an agent list devices and emulators, start
and stop emulators, and capture screenshots or recordings. It shares the app’s
media destination and saved recording defaults. See [MCP setup](mcp.md).

## More detail

- [Logcat controls and behavior](logcat.md)
- [Supported workflows and scope](product-scope.md)
- [Recording backend and limitations](recording-backend.md)
- [Emulator appearance tweaks attribution](../vendor/emulator-tweaks/README.md)
