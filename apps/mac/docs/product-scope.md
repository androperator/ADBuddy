# Product scope

## Product intent

ADBuddy is a native macOS utility for Android developers who need quick access
to Android SDK and ADB capabilities without launching Android Studio. It should
feel fast, small, reliable, and obvious.

The app is not an Android Studio replacement. It should remain a focused tool
for a small number of high-value workflows.

## Supported workflows

The following capabilities are implemented. These requirements describe the
current product contract; they are not an outstanding implementation plan.

### Device discovery and app surfaces

- Build and launch a native macOS app.
- Provide both a `MenuBarExtra` and a conventional app window.
- Allow the menu bar utility to open and activate the main window.
- Locate a usable Android SDK and ADB executable.
- Show connected devices and their changes as they happen.
- Represent device serial, display name, connection state, and physical,
  emulator, or DroidSim kind as typed data.
- Display each available device's Android version and API level as
  `Android {version} / API {apiLevel}`. Read connected-device values from
  the device and stopped AVD values from their configured system images.
- Show emulator disk usage in GiB beside Android version details for stopped and
  running emulators. Measure allocated space in the AVD directory, including
  snapshots but excluding shared SDK system images, in the background about every
  30 seconds. Omit the value when the directory cannot be measured.
- Show clear UI states for a missing SDK, missing ADB, no devices,
  unauthorized devices, offline devices, and usable devices.

### Screenshots and shared media

- Offer **Take Screenshot** for each usable connected device from the menu bar
  and basic main window.
- Capture with the bundled `adbuddy screenshot` command, as the MCP server does.
- Write a valid local PNG to the configured screenshot directory.
- Default the directory to `~/Screenshots` and use a safe timestamped filename,
  for example `Pixel-9-Pro_2026-08-22_121530_123.png`.
- Use a running emulator's configured AVD name, rather than its Android system
  image model, as the user-facing prefix for saved screenshots and recordings.
  If the AVD name cannot be resolved, retain the parsed device name.
- Offer a Settings preference to add a device frame to screenshots. For an
  emulator, use the matching Android SDK skin configured by its AVD when one
  is available; otherwise use a generic black frame. The preference can also
  retain the original screenshot alongside its `_framed.png` version.
- Offer an opt-in Settings preference to overlay the captured device's Android
  version and API level in the top-left corner of saved screenshots and framed
  recordings.
- Offer an opt-in Settings preference to also save a 50%-size PNG copy of the
  final screenshot. It must use the same one-device capture and preserve any
  optional frame and device-details label.
- Report a concise native success state and a useful failure if capture fails.
- All app notifications must be silent.
- Deliver a native system notification for a successful capture, including a
  preview of the saved PNG and a **Reveal in Finder** action.
- Copy successful screenshots and saved MP4 recordings to the clipboard as file
  URLs by default, so clipboard managers can reveal the saved media. This
  behavior is a persisted preference exposed by the app's Settings window.
- Optionally reveal each saved screenshot and MP4 recording in Finder through a
  persisted Settings preference.
- Let users choose the shared media destination from the Settings window. The
  selected folder is used for both screenshots and recordings.

### Device mirroring

- Offer **Mirror Device** for each usable connected physical device from the
  main-window controls, contextual menu, and menu bar. Place its row button in
  the rightmost slot used by **Stop Emulator** on emulator rows, and hide
  mirroring actions for emulators. Double-clicking a physical device
  also opens its mirror; emulator double-clicks retain their host-window action.
- Open a standalone scrcpy window titled with the device's friendly name, with
  keyboard and mouse control enabled and audio disabled.
- Keep one mirror session per device. Reopening an active mirror brings its
  window forward. Multiple devices may be mirrored independently.
- Disable automatic clipboard synchronization. Explicit scrcpy paste shortcuts
  remain available.
- Closing a mirror ends that session. Quitting ADBuddy stops its mirror sessions.
  Report launch and device-disconnection failures with a native alert.
- If an agent or another tool has leased the device, say who has it before opening
  a window, and offer **View Only**, **Continue Anyway**, and **Cancel**.
- Use the bundled helper and resolved Android SDK ADB; no separate scrcpy
  installation is required. Mirroring does not start or replace screen recording.

### Screen recording

- Offer **Record Screen** for each usable connected device from the menu bar
  and main window.
- Present native controls for the requested recording options:
  - bit rate in Mbps, defaulting to 8 Mbps;
  - resolution as 100%, 75%, 50%, or 25% of physical display size, defaulting
    to 100%;
  - Show taps, defaulting to disabled.
- Capture through a bundled headless recorder with fixed arguments, passing a
  bit rate and scaled size when selected. Keep one video in the device's natural
  orientation, allowing content to rotate inside it at full display size.
- Keep one recording session across fold transitions. When the encoded display
  dimensions change, finish the current MP4 and begin the next at a keyframe.
  Ordinary rotation within the locked capture canvas does not split a clip.
- Name multi-clip sessions with one shared timestamp and ordered `_01`, `_02`
  suffixes. A session without a dimension change keeps its ordinary filename.
- Limit each recording session to three minutes.
- Stop the selected recording and finalize its MP4 clips. Preserve completed clips if
  recording fails later. Quitting ADBuddy saves a running recording first.
- Save MP4s into the same configured destination as screenshots. Do not create
  a separate recording directory or a per-recording destination picker.
- Offer an opt-in Settings preference to add a device frame to saved screen
  recordings. For an emulator, use its configured Android SDK skin when it is
  available and compatible; otherwise use a generic black device frame. Keep
  the original MP4 and save the processed recording as a collision-safe
  `_framed.mp4` sibling.
- Deliver one silent success notification when the recording session finishes,
  including the clip count when split, a first-frame preview, and a **Reveal in
  Finder** action that selects all primary clips. Copy all primary clips together
  when clipboard copying is enabled. Frame each clip using its own dimensions.
- When Show taps is enabled, turn the Android setting off again when the recording finishes,
  unless it was on before. If an agent or another tool has leased the device, say who has it
  first, and offer **Record Without Taps**, **Continue Anyway**, and **Cancel**.

### Android Auto

- Offer Android Auto in the Create Android Emulator device-type picker, with
  phone selection, installation and Start/Stop controls in that same window.
- Offer Android Auto… in each usable connected device's More menu. Open the same
  readiness UI in an Android Auto window with that device selected. Both entry
  points share device selection and one owned session; opening or closing the
  controls does not stop the session. While active, show an Auto menu only on
  the owning device row, with Show Controls and Stop Android Auto actions.
- Keep the device-type picker and session actions visible while setup content scrolls.
  Display SDK setup progress in the footer without changing the window size.
- Check and explicitly install Google's SDK Desktop Head Unit package without accepting licenses.
- Select a usable Android device and run one DHU session with an allocated ADB tunnel.
- Check that the selected device has the full Android Auto app and a listening head-unit
  server before launch. Explain stub updates and server setup in the creation window,
  with only the relevant Google Play or Android Auto settings recovery action.
  Keep setup instructions in an optional disclosure and recheck when device selection
  or window focus changes. Collapse ready devices to a server-detected status.
  Put connection diagnostics behind Details with a concise Connection ended state.
  If Android restricts socket inspection, explain that the server check is unavailable.
- Explain phone-side Android Auto setup and surface setup and launch failures.
- Prevent the DHU from requesting system-wide keystroke access. Launch with
  per-process input protection and refuse to fall back to an unprotected launch.
- Stop the owned session and remove its forward on DHU exit, Stop or app quit.
- Closing the creation window retains the session. USB accessory transport, console commands
  and custom vehicle configuration are deferred.

### Emulator management

- Offer **Delete Emulator…** in stopped-AVD action and contextual menus. Confirm
  the named AVD's permanent data loss, retain shared system images, and refuse
  deletion if its state changes before confirmation. Use the bundled helper's
  live running-device checks; disable launch while deletion is in progress and
  show deletion failures in a native alert.
- Offer a prototype **Create Android Emulator** window from the main-window toolbar.
  Use the pinned bundled `@androperator/emulator` helper with catalog
  capabilities and an externally installed Node.js 24+ runtime. Settings provides explicit helper,
  Node and Java path overrides for development, with checked version and paths.
- Select a hardware type first (Phone, Tablet, Foldable, TV, Automotive, Android Auto, Wear OS,
  Desktop, XR, Glasses, or Other), then a profile from that type and a matching
  native-architecture image. AVD types come from the SDK catalog; Android Auto is always available.
  Load installed images first and automatically fetch downloadable choices. Keep
  installed images available if the remote catalog fails, with a retry action.
  Mark installed choices with a drive icon and remote choices with a download icon. Reserve the native checkmark for the selected image; creation downloads the selected image.
- Suggest names in the form `Nexus_10_API_37.2`, updating with device and image
  selection while preserving manually entered names. Require a unique name and
  internal-storage capacity, defaulting to 24 GB.
  Never replace existing AVDs or accept SDK licenses automatically. Report
  prerequisite and license failures visibly. Offer **Create** and **Create & Start** actions, with **Create & Start** as the
  default Return-key action. Create leaves the emulator stopped; Create & Start
  launches it after successful creation. Use the red close button or Escape to cancel.
- Initial AVD loading hides the configuration form and footer, including the
  separator, while keeping device-type selection available. A centered progress
  indicator preserves the window size. Its native red close button and Escape dismiss it except during
  creation. Both creation buttons remain hidden until local options are ready;
  Escape remains available during loading. Errors expose recovery controls. Downloadable images then load quietly without disabling the form or
  creation with an installed image. Creation progress, validation, and retry controls
  share a fixed-height area at the bottom left. Technical errors open in a popover without resizing
  the sheet. Image availability is shown by picker icons, with spoken status for accessibility.
  Dismissal is disabled during creation; cancellation and byte-level download progress are deferred.
  Configured capacity is not a host-disk quota, guaranteed guest capacity, or
  existing-userdata resizing. Dynamic allocation and snapshot policy use SDK defaults.

- Show all connected Android devices, physical and emulator, together in the
  compact main-window list. A connected emulator is shown once, with its AVD
  name, ADB serial, stop control, and device actions.
- Identify whether a connected emulator has a standalone macOS window, is
  displayed through Android Studio, or is headless. Double-clicking a connected
  emulator reveals its standalone Emulator window or its Android Studio host
  window when available.
- Offer a contextual menu for each connected device that copies its ADB device
  ID. For a connected emulator matched to an AVD, also offer **Reveal in
  Finder** for its local AVD data directory.
- Offer **Reveal in Finder** from the contextual menu of every displayed
  installed AVD, including stopped and transitional emulators.
- Show every installed AVD and whether it is stopped, starting, running, or
  stopping. To avoid duplicate rows, a running AVD is represented by its
  connected Android device row; the installed-emulators section keeps stopped
  and transitional AVDs.
- Let users start a stopped AVD with Quick Boot through its Start control or by
  double-clicking its row, use Cold Boot from its action menu, or stop a
  running AVD.
- Require an explicit confirmation before **Wipe Data and Start**, because it
  removes the AVD's installed apps and settings.
- Start each mode with the SDK's `emulator` executable and fixed arguments:
  `-avd <name>` for Quick Boot, `-no-snapshot-load` for Cold Boot, and
  `-wipe-data` for a confirmed reset. Do not use Android Studio
  embedded-window flags, so the Android Emulator owns its normal standalone
  macOS window and Dock presence.
- Stop a running AVD through `adb -s <serial> emu kill`.
- On Apple silicon, once this Mac has shared emulator lease records
  (`~/.androperator/devices/fleet.lock`), start, stop, wipe and delete AVDs only
  through the bundled helper. It refuses an emulator that another task holds.
  Never fall back to the SDK tools when the helper refuses, fails or is missing.
  Without those records, and on Intel, use the SDK tools directly.
- Show who holds a leased emulator and until when, on its row and in its tooltip.
  Treat holder text as untrusted: show it as one short plain line.
- Offer **Clear Leftover Lease…**, with confirmation, only for a lease that has
  expired or was left behind, or while a start or change that caused a
  refusal stays unfinished. A damaged record is never cleared: name its file instead. Never offer it for a current lease. ADBuddy itself
  takes no lasting lease on the emulators it opens.

### DroidSim apps

- Offer DroidSim as a destination in the **Install APK** sheet, beside connected
  devices, when it is already set up on an Apple silicon Mac. Hide it otherwise.
  Do not add a separate command for it, and do not download or bundle DroidSim.
- Let users select a device profile (including their own), and open the app in
  its own macOS window. Select DroidSim by default only when no device is usable.
- List each unit once under **Connected Android Devices** with its instance
  name, serial, and Android version. Offer only device information,
  screenshot, stop, and copy device ID there; the remaining device controls do
  not work in DroidSim.
- Stop a unit through DroidSim's own command, then end its ADB connection. A
  unit whose instance cannot be identified has no stop action.
- Keep app data between openings of the same app and profile. Refuse to open a
  second window for that pair.
- Quitting ADBuddy leaves open units running, as it does emulators.

### Foreground app actions

- Offer a compact **Foreground App Actions** menu for every usable device from
  the main window and menu bar.
- Resolve the foreground package from the device when an action begins; do not
  require a persistent package selection or an Android Studio project.
- Support start, kill, restart, clear app data, and clear app data and restart.
- Require a native confirmation that names the resolved package before
  uninstalling it.
- Keep all ADB invocation in a typed service using fixed argument arrays.

### Device information

- Show both internal displays for connected foldables, with separate physical
  pixel and default logical sizes for the larger inner and smaller outer screen.
  Refresh device information when its popover opens. If Android does not expose
  multiple internal displays, retain the default-screen information.

### Device settings

- Offer a gear button beside the connected-device information button to open
  Android system Settings on that device. Disable it while the device is unavailable
  or a device-setting action is running.

- Offer a compact per-device **Device Settings** menu from both the main window
  and menu bar utility.
- Offer an inline **Toggle Dark Theme** button for each connected device and a
  matching menu bar action. Read the effective theme on each click and switch
  to the opposite theme, including when Android uses an automatic schedule.
- Support Gesture and 3-Button navigation, and developer rendering overlays
  for layout bounds and GPU rendering bars in the Device Settings menu.
- Keep rendering overlays reversible with separate Show and Hide actions.
- Use fixed ADB arguments and show an actionable failure when a device or OEM
  does not permit one of the Android setting writes.

### Deep-link launcher

- Offer a compact **Open Link** sheet from the main-window toolbar and menu
  bar utility.
- Let developers paste an absolute URI, select any usable device, and
  optionally target a package such as `com.android.chrome`.
- Launch the URI through Android's `ACTION_VIEW` intent using fixed ADB
  arguments. Leave the target package blank to use Android's normal intent
  resolution.

### Local APK installation

- Offer **Install APK** from the main-window toolbar and menu bar utility.
- Accept a local `.apk` file dropped onto a usable connected-device row.
- Register APK documents so Finder can offer **Open With ADBuddy** without
  taking over the user's preferred default application.
- Present one native install sheet that lets users select one or more usable
  devices, DroidSim, or both, and optionally open the app after installation.
- Install each selected device with `adb -s <serial> install -r <path>` using
  a fixed argument array. Do not allow downgrades or uninstall existing apps
  implicitly.
- For optional opening, read the APK's package and launcher activity through
  the newest available Android SDK `aapt2`, then use an explicit ADB activity
  launch. A missing `aapt2` or non-launchable APK must not turn a successful
  installation into a failure.
- Installation supports one ordinary APK at a time. Defer split APKs,
  `.apks` archives, and Android App Bundles until their install behavior can be
  presented clearly.

### Local MCP access

- Provide a local stdio MCP server for agents that need the completed device,
  emulator, screenshot, and recording actions without automating the macOS UI.
- Expose discovery before actions. Require an ADB serial for screenshots,
  recording start, and emulator stop; use an AVD name for emulator start and
  the returned recording ID for recording stop.
- Reuse the app's configured shared media folder and recording defaults.
- Keep the server local-only. Do not add HTTP, SSE, or a network listener.
- Allow Quick Boot and Cold Boot AVD launch plus stopping by serial. Do not
  expose destructive wipe-data startup through MCP.
- Apply the same lease rules as the app: refuse to start or stop an emulator that
  another task holds. Do not expose clearing leases through MCP.

### Logcat

- Open one native streaming Logcat window per device, with recent history,
  application and minimum-level filters, text search, and crash filtering.
- Support pause, follow, clear, copy, optional columns, and message wrapping.
- Retain at most 50,000 entries per window and reconnect after a device returns.
- Persist shared table layout and severity colors; keep filters and retained
  logs local to each window session.
- See [`logcat.md`](logcat.md) for the complete behavior and validation contract.

## Screenshot acceptance flow

1. Launch ADBuddy.
2. See its menu bar item with the default settings.
3. Connect one or more Android devices or launch an emulator.
4. See device state refresh in the menu and main window.
5. Choose **Take Screenshot** for a usable device.
6. Receive a valid PNG promptly in the configured folder (`~/Screenshots` by
   default).
7. Repeat without Android Studio running.

## Manual verification

Use a local device or emulator where available. Run checks relevant to the
changed behavior and record which device-dependent checks were performed.
Check SDK discovery when launching outside an interactive shell as well.

### Discovery and screenshots

- SDK found through each supported discovery path;
- no-device and non-usable-device UI states;
- a physical device or emulator becoming visible after a refresh;
- direct screenshot capture creating a valid PNG;
- a successful screenshot notification offering **Reveal in Finder**;
- automatic clipboard copy for successful screenshots and recordings when
  that preference is enabled;
- automatic Finder reveal for successful screenshots and recordings when that
  preference is enabled;
- a failed ADB invocation presenting an actionable error.

### Emulator lifecycle and windows

- Stopped and transitional AVDs appearing in **Android Emulators**, with
  running AVDs represented once in **Connected Android Devices**.
- Quick Boot and Cold Boot opening an AVD in the Android Emulator's own
  standalone window, with its ADB serial shown after discovery.
- A running AVD stopping through its control. Exercise **Wipe Data and
  Start** only as far as its confirmation in routine manual testing; do not
  erase a developer's AVD unless that reset is intentional.
- Double-click a connected standalone emulator to reveal its window. For
  an Android Studio-managed emulator, verify the Android Studio host opens.
  Headless or unidentified hosts must not offer a window-reveal action.
  Check device-ID copying and AVD-folder reveal from contextual menus.

### DroidSim

- With no usable device, choose **Install APK** and confirm DroidSim is selected.
- Open an APK with a phone and a tablet profile. Confirm two windows and two
  listed units, a screenshot of each at its own size, and that stopping one
  closes only its window and row.
- Close a unit's window directly and confirm its row disappears. Open a file
  that is not a valid APK and confirm the reason is shown.

### Device mirroring

- Open a mirror from the device row, contextual menu, and menu bar. Confirm
  keyboard and mouse input on a connected test device and no audio playback.
- Reopen the same device and verify its existing window is brought forward;
  mirror two devices and confirm each action selects the correct window.
- Close and reopen a mirror, disconnect a mirrored device, and quit ADBuddy
  with mirrors open. Confirm session cleanup and actionable disconnect feedback.
- Lease a phone with `adbuddy lease acquire` and mirror it from the app. Confirm
  that the alert names the holder and that each of its three choices works.
- Double-click a physical device to mirror it and an emulator to reveal its
  existing host window. Verify screenshots and recordings still work while
  mirroring, including orientation changes.

### App actions, links, and installation

- Each foreground-app action resolves the active package on the selected
  device, shows success or actionable failure feedback, and uses the resolved
  package in the uninstall confirmation. Do not confirm an uninstall during
  routine verification unless that removal is intentional.
- Open the Link sheet, select a usable device, and launch a URI. Verify an
  optional package target such as `com.android.chrome` receives
  `https://techmeme.com` when Chrome is installed on the selected device.
- On an emulator, apply each Device Settings action, check the corresponding
  Android system value, then restore light mode, gesture navigation, and
  disabled rendering overlays. Do not change a physical device's system
  settings during routine verification unless that is intentional.
- Choose **Install APK**, select a single APK and one or more usable devices,
  then verify each device reports its own installation outcome. If `aapt2` is
  available and the APK has a launcher activity, verify **Open after install**
  opens the installed app. Also drag an APK onto a usable device row and open
  the packaged app from Finder using **Open With ADBuddy**, with its window open,
  closed, and before launch. Confirm that only one main window appears.

### Settings

- Check Settings tabs, shared media destination, framing, original retention,
  device-details overlay, half-size PNG output, menu bar visibility, and
  success-banner preferences. Relaunch to verify persistence.

Recording checks are in [recording-backend.md](recording-backend.md#manual-verification).
Use the dedicated [Logcat](logcat.md#verification) and [MCP](mcp.md#verification)
checks when changing those features.

## Outside the current scope

The following capabilities are not implemented. Add them only as deliberate
scope changes, without placeholder interfaces:

- Advanced AVD configuration, resizing, and snapshot management;
- saved Logcat filter presets, log export, advanced field or regex filters,
  device-buffer mutation, and multiple Logcat tabs per window;
- split APKs, `.apks` archives, and Android App Bundles;
- DroidSim screen recording, Logcat, APK installation into an open unit, and
  MCP tools;
- in-app automatic updates.

Keep the source structure focused on implemented behavior rather than
prebuilding abstractions for these possible extensions.

## Emulator helper distribution

Emulator creation catalogs, confirmed deletion, and lease-checked starts and stops
use ADBuddy's pinned bundled helper with external Node.js 24+. Settings supports explicit helper-package/compiled-CLI
and Node executable overrides for local development, and displays the checked
helper version and paths. Invalid or incompatible overrides report actionable
errors without fallback. Normal launches never discover a sibling checkout or
global helper. Android SDK tools, system images and Java remain external.

### Emulator Node.js prerequisite

When Node.js is missing, unusable, or older than version 24, the creation window
shows dedicated installation guidance with a link to the official Node.js installation
webpage. **Check Again** repeats discovery after installation, while **Choose Existing
Node…** opens Settings for an executable override. Creation stays unavailable
until the runtime and emulator tools pass validation.

### Opt-in macOS emulator appearance

- Settings → Emulators can inspect, apply and restore the pinned tweaks package.
- Apply requires a fresh explicit ad-hoc signing acknowledgment; no automatic
  patching occurs on launch, discovery or status refresh.
- Supported builds receive automatic device icons and AVD Dock/Cmd-Tab labels.
- The SDK patch is global to that SDK; the CLI owns version checks, backups,
  locking, original signature restoration and updated-SDK refusal.
- Node is external and its recorded path must remain available for AVD naming.
- Unsupported builds and failed operations are visible; running apps require a restart.
