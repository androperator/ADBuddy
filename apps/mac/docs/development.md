# Development

## Setup

- macOS 14 or newer;
- Xcode, its command-line tools, and a Swift toolchain compatible with
  `apps/mac/Package.swift`;
- CMake, pkg-config, Python 3, and network access for the first bundled recorder
  build; see [recording-backend.md](recording-backend.md);
- Rust, from [rustup](https://rustup.rs), for the bundled `adbuddy` command. Release
  packaging also needs both Mac targets:
  `rustup target add aarch64-apple-darwin x86_64-apple-darwin`,
  and Rosetta on Apple silicon, to run the Intel command once;
- an Android SDK containing `platform-tools/adb` for live-device checks;
- Node.js 22 or newer, only for the emulator appearance tweaks.

The local scripts use the selected Xcode installation. If Xcode setup is
incomplete, they can use separately installed Command Line Tools with the
macOS 26.5 SDK. Full Xcode must still be installed for the XCTest frameworks
and runner. The scripts do not accept Xcode licenses or change the system's
developer-directory selection. Release builds require fully configured Xcode.

## Build and run

From the repository root:

```sh
scripts/build_and_run.sh
```

This stops the previous local app instance, builds the SwiftPM package, packages
and ad-hoc signs `dist/ADBuddy.app`, and launches it. Use the packaged app for
GUI testing so bundle identity and macOS activation match normal app usage.
The bundle version comes from `VERSION` at the repository root. Commands in this
guide run from the root, where `scripts/` forwards `build_and_run.sh`, `test.sh` and
`package_release.sh` to `apps/mac/scripts/`. Other `scripts/` paths in the Mac
documentation are relative to `apps/mac`.

For a launch smoke check:

```sh
scripts/build_and_run.sh --verify
```

This performs the same build and launch, then checks that the app process is
running after one second. It does not verify UI behavior or device operations.
For public signing, notarization, and packaging, see [release.md](release.md).

## Tests

Run the suite or select relevant test classes:

```sh
scripts/test.sh
scripts/test.sh ADBuddyTests.CommandLineToolTests,ADBuddyTests.EmulatorStoreTests
```

The script builds the tests and invokes XCTest directly. With fully configured
Xcode, ordinary `swift build` and `swift test` are also available from `apps/mac`. Unit tests use
fake process runners and do not require an Android SDK or connected device;
passing them does not prove live ADB behavior.

### Pull request checks

[The Tests workflow](../../../.github/workflows/tests.yml) runs the complete unit suite
on every pull request update and on pushes to `main`. It uses a standard
`macos-26` runner with Xcode 26.6 and invokes `scripts/test.sh`. The stable
check name is `macOS tests`; GitHub branch protection requires this check to
pass before merging into `main`. New commits cancel superseded test runs.

`Bundled CLI` puts the `adbuddy` command and `adbuddy-media` into an empty app for both
architectures, signs them ad hoc, and runs `apps/mac/scripts/check_command_line.sh` on Apple silicon and Intel.

These checks compile the app and its core library, but do not package
or launch the whole app, build the bundled recorder, or verify live Android behavior.
No signing credentials or connected devices are required.

Manual checks live with the features they verify:

- [Product workflows](product-scope.md#manual-verification): discovery,
  screenshots, emulators, app actions, installation, and Settings.
- [Recording](recording-backend.md#manual-verification): options, rotation,
  fold transitions, saved clips, and Show taps restoration.
- [Logcat](logcat.md#verification): streaming, filtering, inspection, and layout.
- [MCP](mcp.md#verification): protocol smoke checks and agent media capture.

## Debugging

Each mode rebuilds and packages the app before starting:

| Command | Purpose |
| --- | --- |
| `scripts/build_and_run.sh --debug` | Run the packaged executable under LLDB. |
| `scripts/build_and_run.sh --logs` | Launch and stream logs for the ADBuddy process. |
| `scripts/build_and_run.sh --telemetry` | Launch and stream logs for the `com.androperator.adbuddy` subsystem. |

Contribution and agent workflow rules are in the [repository guide](../../../AGENTS.md)
and the [Mac app guide](../AGENTS.md).

## Emulator creation prototype

The app uses its own `adbuddy` command. The SDK's tools, its images and Java stay external.

Run focused checks with:

```sh
scripts/test.sh ADBuddyTests.EmulatorCreationTests,ADBuddyTests.AppPreferencesTests,ADBuddyTests.EmulatorStoreTests
```

In the packaged app, open **Create Emulator**, choose an installed phone or TV
image, enter a unique disposable name and storage capacity, and create. Verify
success and list refresh. Verify Create leaves the emulator stopped and Create & Start
launches it after successful creation. Check duplicate-name and
invalid-capacity feedback. Verify automatic downloadable catalog loading, offline fallback to installed images, retry, and installed state
and device-family/ABI selection. A missing image may be downloaded on creation;
ADBuddy asks before that, because it accepts the SDK's licenses. Do not accept licenses or remove an existing
user AVD as part of routine testing.
Use `adbuddy emulator delete` to clean up only the disposable AVD created for validation after
stopping it. Record actual boot/storage results separately from configured size.
Stopped AVD menus support confirmed deletion.

Draft validation on Apple Silicon (2026-10-04, before integration onto current main):

- Packaged app built and launched with `scripts/build_and_run.sh --verify`.
- 32 focused creation, preferences, emulator-service and emulator-store tests passed.
- Native UI created disposable TV API 36 and Pixel phone API 35 AVDs from installed
  images. Both launched as standalone emulators and reported `sys.boot_completed=1`.
- Confirmed duplicate-name protection, remote catalog loading, installed/download
  labels, and the new AVD's Starting state. Existing running devices stayed available.
- The TV image reported about 5.8 GB on `/data` with a requested 4 GB configuration;
  configured storage must not be presented as guaranteed actual capacity.
- Stopped and deleted only the two disposable AVDs after verification. No image
  packages or existing user AVDs were removed.
- Missing-image installation, license failures, Intel execution, and nonstandard
  runtime installations have not been live-verified by this prototype pass.

Stopped-emulator deletion checks: inspect the action/context menus and cancel the
named confirmation on existing AVDs. Use only a disposable AVD for a confirmed
deletion; verify disappearance, shared-image retention, and a visible error when
the command refuses deletion. State changes before confirmation must prevent it.

Integration validation (2026-10-10):

- Reapplied the creation, hardware filtering, and stopped-emulator deletion flows
  from `avd-management-draft` onto a fresh `avd-management` branch from `main`.
- Packaged build and launch smoke check passed, along with 25 focused creation,
  preferences, and emulator-store tests.
- Confirmed the main window exposes Create Emulator alongside the newer device
  controls. Automated UI interaction was unavailable for completing the sheet
  checks in this pass; no AVD was created or deleted during integration.
- The earlier live creation results above belong to the draft validation.

## Emulator appearance verification

Run `scripts/test.sh ADBuddyTests.EmulatorTweaksTests,ADBuddyTests.EmulatorCreationTests`
and `scripts/build_and_run.sh --verify`. Confirm the packaged archive hash matches
`apps/mac/bundled-dependencies.json` and `codesign --verify --deep --strict dist/ADBuddy.app`.

In Settings → Emulators, verify status and refresh never patch the SDK. Check the
appearance tag, support/error state, and version/backup information under Details.
Open Learn More via the button or tag. Verify the linked without/with comparison,
accessible image descriptions, and that all content fits without scrolling.

Healthy applied tweaks must show Done and Repair without signing controls.
Repair must reopen fresh signing consent. Original or unhealthy patches must show
Make Pretty disabled until consent, and unsupported builds must keep it disabled.
On the supported Apple Silicon build, cancel and verify no SDK change; acknowledge
signing and apply; restart a test AVD and check its Dock/Cmd-Tab name and device icon.
Restore via the app and compare the SDK executable with the original vendor hash
and signature. Reapply only with explicit consent. Keep backup generations and
unrelated running devices intact.

## DroidSim verification

Run `scripts/test.sh ADBuddyTests.DroidSimStoreTests`, and `cargo test -p adbuddy droidsim`
for the command. Neither starts the real DroidSim. Follow the live checks in
[product scope](product-scope.md#droidsim) on an Apple silicon Mac where
`ANDROID_CLI_APKSIM=1 ~/.android/bin/android-cli apksim -- profiles` works.
List units with `… apksim -- instances`. Send only SIGTERM to `android-cli`: a
forced kill leaves its child process running.

## Emulator leases

`ADBuddyTests.EmulatorLeaseTests` covers how holders are shown. Tests of the app never run the
real command, and must never use the real `~/.androperator/devices`. For a live check, use an
emulator you hold a lease on.

## Release dependency signing checks

Run `python3 apps/mac/scripts/test_sign_emulator_tweaks.py` on macOS with Node installed
to validate derived tweaks archives using ad-hoc signing. The checks verify
upstream integrity validation, unchanged non-native payloads, corrupt-archive
rejection, and preservation of the original archive when signing fails. They do
not require a certificate or modify the Android SDK.

## Android Auto verification

Run `scripts/test.sh ADBuddyTests.DesktopHeadUnitTests,ADBuddyTests.CommandLineToolTests`, and
`cargo test -p adbuddy head_unit` for the command. No test starts the real head unit, or
proves that a phone connects.

With a phone that is set up:

1. In Create Android Emulator, choose Android Auto, then the phone. Start its head unit server and
   unlock it.
2. Choose Start Android Auto and accept what the phone asks. The car's screen must appear.
3. Close it with Stop, then by closing its window, then by quitting ADBuddy. Each time,
   `adb forward --list` must no longer have its port, and must still have every other one.

## Android Auto setup layout

Verify SDK setup in the fixed 600×400 Create Android Emulator window using
a missing-package status with setup busy. The device-type picker and footer
progress must remain visible. Long setup errors scroll inside the content
region, with no overlap of the picker or session actions. Check the installed
state and ordinary Phone form as well.

On 2026-10-15, temporary local store simulations verified missing-package
download progress and a long installation error, including scrolling to its
end. These simulations were removed before the final build; no SDK packages
or preferences were changed.

## Android Auto input protection

The DHU must not prompt for Input Monitoring. A test of `adbuddy` asks macOS whether the program
that it started can reach the permission service.

Live startup verification on the installed Google-signed DHU 2.0 (2026-10-15)
confirmed its Input Monitoring request failed at the blocked permission-broker
connection and startup reached the ADB connection attempt. A disconnected
loopback endpoint was used; no phone handshake or voice input was verified.
The SDK binary was not changed or re-signed.

## Android Auto device setup verification

Live verification on 2026-10-15 reproduced an immediate DHU transport disconnect
with exit code zero against a Google Play emulator containing only the Android
Auto stub. The emulator's Play Store required sign-in. A connected Pixel 10 Pro
had the full app and developer mode enabled, but its head-unit server was stopped.
The new settings action opened Android Auto on that device; starting its server
and rechecking enabled Start. ADBuddy launched a persistent DHU session under
input protection. A separate protected DHU verification session completed the
phone handshake and captured its real dashboard using the DHU screenshot command.
Maps requested phone-side location access, which was not granted during testing.

## Compact Android Auto readiness UI

Check the ready phone, a stub-only emulator, and a phone with its head-unit
server stopped. Show only the applicable recovery action, keep Setup help
collapsed initially, and verify its expansion stays within the scrolling form.
Return focus after starting the phone server and verify readiness refreshes.
Close DHU without Stop to check Connection ended and Details; using Stop must
not show an unexpected-disconnection message. Diagnostics remain available
during automatic checks until an explicit retry or device selection clears them.

## Device-list Android Auto entry points

On 2026-10-15, native UI verification opened Android Auto from the Pixel 10 Pro's
More menu with that phone selected, started a session, and confirmed Auto appeared
only on its row. Closing controls retained the session; Auto → Show Controls
reopened it. Create Emulator → Android Auto showed the same active phone and Stop
control. Auto → Stop Android Auto terminated the DHU, removed its owned forward,
and removed the Auto row action. Tests cover shared selection, session-owner
selection protection, cancelled panel checks, and diagnostic retention on reopen.
