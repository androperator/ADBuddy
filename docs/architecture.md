# Project architecture

ADBuddy is changing from a Mac app into a shared device layer: a command-line tool and
library, `adbuddy`, with the Mac app on top. This page describes that shape and says
which parts exist.

## Parts

| Part | Location | Status |
| --- | --- | --- |
| ADBuddy for Mac | [`apps/mac`](../apps/mac) | Available |
| MCP server, `adbuddy-mcp` | [`apps/mac/Sources/ADBuddyMCP`](../apps/mac/Sources/ADBuddyMCP) | Available, bundled with the app |
| `adbuddy` command and device library (Rust) | [`crates`](../crates) | In development, not released. Lists devices and AVDs, takes screenshots, and starts, stops, creates and deletes emulators |
| Apple media framing (Swift) and the screen recorder | `helpers/` | Planned; both are inside `apps/mac` today |

The Rust code has three parts. `crates/core` does the device work; it never prints or
reads arguments. `crates/cli` is the command: options, JSON results, signals and exit
codes. `crates/lease` is device leases for emulators and phones: the shared lock and records,
starting a program that is on record before it runs, and every lease operation.
[How leases work](leases.md) has the rules.

The released command does not offer leases until they are proven to work beside the older
tool. The Cargo feature `test-leases` turns them on for tests, and then they work only in the
folder that `ADBUDDY_TEST_LEASE_ROOT` names, and only if it has a file `made-for-tests` in
it, which the real one never has.

The lease files are shared with `@androperator/emulator` 0.4, so their fields, folder
and lock cannot change while anyone still uses that. The tests in `crates/lease` run
both against the same files.

## Boundaries

- **`adbuddy`** finds devices, AVDs and `adb`, and takes screenshots, on macOS and
  Linux. It will also own emulator lifecycle, leases that keep agents off each other's
  devices, recording, installs and settings. Leases, framing and recording will start
  as macOS features.
- **The Mac app** owns windows, menus, notifications, the clipboard, Finder, and
  anything else a person sees. It will call `adbuddy` for device work instead of doing
  it itself.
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
