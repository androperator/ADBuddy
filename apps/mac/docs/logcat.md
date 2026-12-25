# Logcat

ADBuddy provides a native per-device Logcat window for inspecting Android logs
without opening Android Studio. This document describes its implemented
behavior, service boundaries, and validation requirements.

## Entry points and window identity

Each usable device row in the main window has an **Open Logcat** glyph button.
It sits beside the screenshot and recording controls, separated from those
media actions by a short vertical divider. The divider communicates that
Logcat opens a separate workflow rather than creating media.

The corresponding device submenu in the menu bar also offers
**Open Logcat**.

Opening Logcat follows these rules:

- One Logcat window exists per device. Emulators use the same serials again, so for them the AVD
  counts as well: another emulator gets another window, and the old window says that another device
  has the serial now.
- Reopening Logcat for the same device focuses its existing window. An emulator that has not said
  yet which AVD it runs counts as another one.
- Different devices can have Logcat windows open simultaneously.
- A window title uses `Logcat - <device name>` and retains the serial as
  secondary context where useful.
- Closing a Logcat window stops its stream and releases its retained entries.
- Logcat windows do not participate in automatic macOS window tabbing.

The Logcat scene owns window-specific state. It must not place the selected
application, minimum level, pause state, scroll position, or retained messages
in the global `DeviceStore`.

## Window layout

The window has a compact toolbar above a dense, monospaced log table.

The toolbar contains:

1. an editable application-ID picker;
2. a minimum-level menu that shows the selected full level name;
3. a local **Search Logcat** field, focused with `Command-F`;
4. a toggle to show crashes and exceptions;
5. a **Wrap** toggle for long messages;
6. **Pause** or **Resume**;
7. **Clear**;
8. **Jump to Latest**, shown or emphasized when follow mode is disabled.

Controls need labels in accessibility and Help text even when their visible
form is only a glyph or level letter. Filters should update the visible result
without blocking stream ingestion.

The default visible column order is:

```text
HH:MM:SS.SSS | level | tag | message
```

- Time is left-aligned, `HH:MM:SS.SSS`, in the time zone of this Mac.
- A message with several lines has a row for each.
- The level is a narrow colored badge containing its single-letter value.
- Tag and message remain visually distinct without adding card chrome.
- PID, TID, and Application ID are hidden by default. Column controls can show
  them or hide Tag; column headers can be reordered and resized.
- Application ID comes from the account (UID) that logged, so it stays after a process has ended.
  It is blank for what is no application, and for applications that share an account.
- Long messages remain on one line by default and can scroll horizontally.
  **Wrap** displays the full message over as many word-wrapped lines as needed.
- Double-clicking a visible column divider sizes that column to its widest
  current header or retained entry.
- Rows support selection and standard macOS copy behavior with `Command-C`.
  Live updates preserve selected entries while they remain visible.
- Selected rows use the system selected-text color, including level badges and
  severity-colored messages.

The log table uses a virtualized `NSTableView` bridge and batched updates.
Batches are decoded off the main actor.

### Missing entries

Where entries are missing, a row says so in gray, such as "1,840 entries are missing here. This
Mac was too busy." No filter hides these rows. They also appear if the device removed
entries, was restarted, or had its clock set back while it was away.

## Application-ID filtering

The application picker defaults to **All Applications**. It lists the application
IDs that have logged since the window was opened, and any other can be typed.

Selecting an application ID includes all processes belonging to that package,
including colon-suffixed secondary processes, and goes on when the application
restarts. It works by the application's account, so it also shows other
applications that share it, and not what an application runs in isolated
processes. It needs Android 8.

Another application means another `adbuddy logcat` and an empty table, which then
fills with the last entries of that application. Until it logs something, the
window says what it waits for, and whether the application is installed.

Application selection is window-specific and returns to **All Applications**
when a new Logcat window is created.

## Minimum-level filtering

Log levels use Android's standard severity order:

```text
Verbose < Debug < Info < Warn < Error < Assert
```

Assert is what Android calls fatal, such as a crash in native code.

The level menu selects a minimum rather than independent visibility toggles.
It shows the selected full level name, with every option named in the menu.
For example, selecting Info displays Info, Warn, Error, and Assert. The default
minimum is Debug, so Verbose messages are initially hidden.

The selected minimum level is window-specific and does not alter device-wide
Logcat settings.

## Text search

Each Logcat window has a local text search field that matches tag and message
text case-insensitively. Press `Command-F` to focus it. Search narrows the
already retained entries, does not restart ADB Logcat, and combines with the
application and minimum-level filters. It is window-scoped and is not
persisted between launches.

## Crash and exception filter

Each Logcat window has a one-click **Show Crashes and Exceptions** toolbar
toggle. It narrows retained entries without restarting ADB Logcat, retaining
only entries that identify an exception, crash, fatal condition, ANR, or
stack-trace frame. Routine Error and Assert messages are excluded. It combines
with the application, minimum-level, and text-search filters. The toggle is
window-scoped and is not persisted between launches. When the filter is turned
off with a selected entry, the first selected entry remains selected and is
centered with its surrounding logs visible. This also stops following live
output.

## Color theme

Priority is communicated with color while retaining the level letter, so color
is never the only indicator. Default colors are:

| Level | Default color |
| --- | --- |
| Verbose | neutral gray |
| Debug | sky blue |
| Info | green |
| Warn | light brown or ochre |
| Error | red |
| Assert | deep red |

Colors apply to the level badge and message emphasis while preserving readable
contrast in both Light and Dark appearances. Message colors brighten toward
white in Dark mode. The app should avoid tinting the entire row with a
saturated background.

All six colors are global persisted preferences. The Logcat tab in Settings
provides a native color picker for each level plus **Reset to Defaults**.
Changing a color updates all open Logcat windows.

## Initial history and retention

A window begins with the last 5,000 entries, or the last 5,000 of the chosen
application, and goes on with new ones. Minimum level, search, and crash filters apply
locally to retained entries, so fewer may be visible at first.

Each Logcat window retains at most 50,000 parsed entries in memory. Once the
limit is reached, discard the oldest entries in bounded batches. The limit is
not user-configurable.

**Clear** removes the retained entries from this ADBuddy window only. It does
not run `adb logcat -c` or alter the device-wide Logcat buffers.

## Follow, scrolling, and pause behavior

The window begins in follow mode, pinned to the newest visible message.

- New visible messages scroll into view while follow mode is active.
- Scrolling upward disables follow mode immediately.
- New messages continue to stream and accumulate while follow mode is off.
- The app must never pull the user back to the bottom after they scroll up.
- **Jump to Latest** returns to the bottom and enables follow mode.
- If filtering removes the current scroll anchor, preserve the nearest sensible
  visible position rather than jumping to the bottom.

**Pause** freezes the displayed snapshot but continues bounded ingestion in the
background. **Resume** applies accumulated messages. Resuming does not enable
follow mode unless it was active when the user paused.

## Stream states and failures

The window presents connecting, streaming, paused, disconnected,
waiting-for-application, stopped, and failed states without replacing retained logs unnecessarily.

- If the device disconnects, retain visible entries and show it in the context bar.
- If the device returns, go on after the last entry, without duplicates.
- If `adbuddy` ends with an error, retain entries, show why, and start it again after
  five seconds. The entries are replaced once it is connected, as it begins with the
  recent ones again.
- If another device has the serial, retain entries and say so. Start again, with an
  empty table, once the window's own device is back.
- Closing the window or quitting ADBuddy ends only the corresponding
  `adbuddy logcat`, also if ADBuddy crashes.

## Service and data boundaries

The app has no Logcat code that talks to a device. `CommandLineTool.followLogcat` runs
[`adbuddy logcat --follow`](../../../docs/cli.md#logcat), which finds the device again, reads the
log, knows which application an entry belongs to, and never clears the device's log.
Each line that it prints is decoded once, into `LogcatEntry` values, and handed to
`LogcatStore` before the next line is read. So nothing piles up in the app, and
`adbuddy` counts what a busy app misses.

`LogcatStore` numbers the entries, filters them and keeps them. Views consume these
values rather than raw output. No text of an entry is written to ADBuddy's own log.

## Persistence

`AppPreferences` persists global severity colors and table preferences: column
visibility, order, widths, and message wrapping. These settings are shared
across Logcat windows and survive app relaunch.

Application selection, minimum level, text search, crash filtering, pause/follow
state, retained entries, selection, and scroll position belong to the individual
window session and are not restored after app relaunch.

## Unsupported features

The viewer does not implement:

- device-buffer mutation or `adb logcat -c`;
- regex or field-specific tag, PID, or TID filters;
- saved filter presets;
- exporting a log file;
- remote log-level configuration;
- multiple Logcat tabs inside one window.

## Verification

Automated tests should cover:

- reading the saved answers of `adbuddy`, all six priorities and every kind of gap;
- `HH:MM:SS.SSS` formatting;
- minimum-level ordering and filtering;
- choosing an application, and late entries of the one before;
- the 5,000-entry initial-history limit and 50,000-entry retention limit;
- follow-mode transitions when the user scrolls and jumps to latest;
- pause and resume behavior;
- the end of the command with its window, starting again after a failure, and another
  device with the same serial;
- that a busy app holds up the command;
- table preference persistence, column sizing, wrapping, and selection
  preservation through reloads.

Manual verification should confirm:

1. a device-row or menu-bar action opens the correct device's Logcat window;
2. reopening focuses the existing window, while a second device opens another;
3. recent history appears before live messages continue;
4. application and minimum-level filters update correctly;
5. `Command-F` focuses search and filters tag and message text without
   restarting the stream;
6. rows remain smooth under sustained high-volume logging;
7. the window follows new messages until the user scrolls up;
8. **Jump to Latest** restores follow mode;
9. custom colors persist and update open windows;
10. disconnecting and reconnecting a device preserves the window and goes on
    without duplicates;
11. visibility, order, widths, and wrapping update across windows and persist
    after relaunch, while session filters reset;
12. crash filtering preserves selection when returning to surrounding logs.
