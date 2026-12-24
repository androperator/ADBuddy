# Project architecture

ADBuddy is changing from a Mac app into a shared device layer: a command-line tool and
library, `adbuddy`, with the Mac app on top. This page describes that shape and says
which parts exist.

## Parts

| Part | Location | Status |
| --- | --- | --- |
| ADBuddy for Mac | [`apps/mac`](../apps/mac) | Available |
| MCP server, `adbuddy-mcp` | [`apps/mac/Sources/ADBuddyMCP`](../apps/mac/Sources/ADBuddyMCP) | Available, bundled with the app |
| `adbuddy` command and device library (Rust) | [`crates`](../crates) | In development. Not released on its own; the Mac app and its MCP server include it and take their device list, screenshots and mirrors from it. Lists and follows devices, lists AVDs, takes screenshots, shows a device in a window, records screens, starts, stops, creates and deletes emulators, and leases devices |
| Device frames and labels for images and videos (Swift) | [`helpers/mac-media`](../helpers/mac-media) | Available, in the app. The library `MediaFraming` is shared with the app; its program `adbuddy-media` draws for `adbuddy` and nobody else |
| The screen recorder | `helpers/` | Planned; it is inside `apps/mac` today |

The Rust code has three parts. `crates/core` does the device work; it never prints or
reads arguments. `crates/cli` is the command: options, JSON results, signals and exit
codes. `crates/lease` is device leases for emulators and phones: the shared lock and records,
starting a program that is on record before it runs, and every lease operation.
[How leases work](leases.md) has the rules.

Only a build made with `--release` uses the leases of the Mac it runs on, and that includes
the prereleases. A debug build refuses, so no test can touch them, whatever it forgets.
`ADBUDDY_TEST_LEASE_ROOT` names another folder for either build, but only one with a file
`made-for-tests` in it, which the real one never has. Such a folder knows nothing of who has
leased this Mac's devices. So it also needs an adb server and an AVD folder of its own, named
by `ANDROID_ADB_SERVER_PORT` and `ANDROID_AVD_HOME`. `adbuddy` refuses port 5037 and the
account's `.android/avd`, but it cannot know of others that are in use.
Anything that runs a release build to check it has to set all three, as `scripts/check_cli.sh`
does.

The lease files are shared with `@androperator/emulator` 0.4, so their fields, folder
and lock cannot change while anyone still uses that. The tests in `crates/lease` run
both against the same files.

## Boundaries

- **`adbuddy`** finds devices, AVDs and `adb`, takes screenshots, and starts, stops, creates
  and deletes emulators, on macOS and Linux. On Macs with Apple silicon it also has leases,
  which keep agents off each other's devices, and a [guard](cli.md#guard) for `adb`. It
  will own installs and settings too. Frames and labels need macOS. Mirroring and recording
  need the scrcpy inside the Mac app, which still records with code of its own.
- **The Mac app** owns windows, menus, notifications, the clipboard, Finder, and
  anything else a person sees. It takes the device list, screenshots and mirrors from
  `adbuddy`, and will call it for other device work instead of doing it itself.
- **UI automation** is out of scope. Tools that read screens and tap controls can use
  `adbuddy` to find, reserve and capture devices.

Features move one at a time. The command-line tool can gain a feature before the app
uses it. The pull request that switches the app over also deletes the app's own version.

## Versions

`VERSION` at the repository root is the Mac app's version, and tags such as `v1.0.3`
are Mac app releases. The command-line tool's version is in `Cargo.toml`, and its tags look
like `cli-v0.1.0-dev.1`. [`packaging`](../packaging) turns it into npm packages and plain
downloads.

## More

- [The `adbuddy` command](cli.md): results, fields and error codes
- [How leases work](leases.md)
- [Mac app architecture](../apps/mac/docs/architecture.md)
- [Mac app scope](../apps/mac/docs/product-scope.md)
- [Development guide](../apps/mac/docs/development.md)
