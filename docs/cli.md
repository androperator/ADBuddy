# The `adbuddy` command

`adbuddy` finds Android devices, captures their screens and runs emulators, for scripts and
coding agents. It runs on macOS and Linux.

It is under development. Its commands can still change between development builds.

| Command | What it does |
| --- | --- |
| `adbuddy devices` | Lists connected phones and emulators |
| `adbuddy avds` | Lists configured Android Virtual Devices |
| `adbuddy screenshot --output FILE` | Saves one screen as a PNG. With `--folder` it picks the name, and can add a frame and a label |
| `adbuddy mirror` | Shows a device in a window, and controls it from there. Only in the Mac app's `adbuddy` |
| `adbuddy record --folder FOLDER` | Records a screen as video, for up to three minutes. Only in the Mac app's `adbuddy` |
| `adbuddy install` | Installs an APK |
| `adbuddy app` | Starts, stops, clears and removes apps |
| `adbuddy open-link` | Opens a link on a device |
| `adbuddy device show` | Shows a device's Android version, language and screens. Other `device` commands change its theme, navigation or drawing aids, and open Android's Settings |
| `adbuddy logcat` | Reads a device's log, and can follow it |
| `adbuddy emulator start NAME` | Starts an AVD, and waits until Android on it is up. Other `emulator` commands stop, create and delete AVDs and download system images |
| `adbuddy droidsim open FILE` | Opens an APK in a window of its own, without an emulator. Needs a Mac with Apple silicon and Google's DroidSim |
| `adbuddy head-unit start` | Shows Android Auto in a window, as a car does. Only on macOS |
| `adbuddy lease …` | Keeps a phone or emulator for you while you use it. Needs a Mac with Apple silicon |
| `adbuddy guard …` | Makes `adb` refuse devices that you have not leased. Needs a Mac with Apple silicon |
| `adbuddy settings` | Shows or changes how captures are made for the Mac app and for `mcp` |
| `adbuddy mcp` | Serves coding agents over the Model Context Protocol |
| `adbuddy version` | Shows which `adbuddy` this is |
| `adbuddy capabilities` | Shows what this `adbuddy` can do |

Only `app`, `device`, `emulator`, `head-unit`, `install`, `lease`, `mirror`, `open-link` and
`record --show-taps` change anything on a device or an AVD, and what you do with the `adb` of
`guard`. Run a command with `--help` for its options.

## Installing

To build it, install [Rust](https://rustup.rs) and run `cargo build --release` in this
repository. The program is `target/release/adbuddy`.

Development builds are
[prereleases on GitHub](https://github.com/androperator/ADBuddy/releases) tagged
`cli-v` and their version. They are not on npm or Homebrew. To install one with npm,
which needs Node 22.15 or later, but not 23.0 to 23.10:

```sh
version=0.1.0-dev.3
npm install --global --allow-remote=all \
  "https://github.com/androperator/ADBuddy/releases/download/cli-v$version/adbuddy-$version.tgz"
```

- npm 12 blocks packages from URLs unless `--allow-remote=all` is given, to `npm ci` too.
  With `--allow-remote=root` it reports success but leaves the program out.
- npm installs the program for this computer as an optional package, so it also reports
  success if that download fails. Run `adbuddy version` before relying on an install. The
  result is `BINARY_NOT_INSTALLED` if the program is missing, and `NODE_TOO_OLD` if Node is.
- In a project, add that URL as a dependency. The lockfile then pins the programs for all
  systems by checksum, whichever system it was made on.
- In Node, `binaryPath()` from the `adbuddy` package gives the program's path. Running
  that directly avoids starting Node each time.

Without Node, take `adbuddy-VERSION-TARGET.tar.gz` from the same page. `SHA256SUMS` has the
checksums. The Mac programs need macOS 14 or later and are not notarized, so download them
with `curl`: macOS blocks a copy that a browser downloaded.

## Results

Every command prints one JSON object on one line. Only [`devices --watch`](#devices---watch),
[`mirror`](#mirror), [`record`](#record), [`logcat --follow`](#following),
[`droidsim open`](#droidsim) and [`head-unit start`](#head-unit) print lines before that.

```json
{"protocolVersion":1,"ok":true,"data":{}}
```

```json
{"protocolVersion":1,"ok":false,"error":{"code":"NO_DEVICE","message":"No device is ready.","hint":"Run adbuddy devices to see what is connected.","details":{"connected":[]}}}
```

| Exit code | Meaning |
| --- | --- |
| 0 | It worked |
| 1 | The operation failed |
| 2 | The command itself was wrong (`USAGE`) |

- Make decisions from `code` and `details`. `message` and `hint` are for reading, and
  their wording can change. `hint` and `details` are left out when there is nothing to say.
- In `data`, a value that is not known is `null`. It is never left out.
- A success can have a `hint` too, beside `data`, such as when nothing is connected.
- New fields can appear at any time. `protocolVersion` goes up only when a field is
  removed or changes meaning.
- `screenshot --stdout` puts the image on stdout, so its JSON goes to stderr.
- Ctrl-C, SIGTERM and SIGHUP end any `adb` it started, and the result is `CANCELED`.
  A signal that was already ignored when it started stays ignored, as with `nohup` or a
  shell script's background jobs. SIGTERM works in those. Node resets signals, so this does
  not hold for the `adbuddy` that npm puts on the `PATH`; use `binaryPath()` there.

## Finding `adb`

The first of these is used:

1. `--adb FILE`
2. `--sdk FOLDER`
3. `ADB_PATH`
4. `ANDROID_HOME`
5. `ANDROID_SDK_ROOT`
6. `adb` on the `PATH`
7. `~/Library/Android/sdk`, then `~/Android/Sdk`

If one of the first three is set but cannot be used, the result is `ADB_INVALID`; no
other `adb` is tried. The rest are skipped if they hold no `adb`. With both options, `--sdk`
is only for the SDK's other tools.

An app opened from Finder does not have your shell's variables, so it should pass
`--adb` or `--sdk`. Use one `adb` version on a computer: a different version can
restart the shared `adb` server and interrupt other tools.

## `devices`

`data.adb` says which `adb` was used and where it was found. Each entry of
`data.devices` has:

| Field | Meaning |
| --- | --- |
| `serial` | The name `adb -s` takes |
| `state` | `device` (ready), `unauthorized`, `authorizing`, `offline`, `connecting`, `bootloader`, `recovery`, `rescue`, `sideload`, `host`, `detached`, `noPermissions` or `unknown` |
| `adbState` | The state in `adb`'s own words |
| `kind` | `physical`, `emulator` or `droidsim` |
| `name` | A name for people: the AVD, DroidSim instance (without the `adbuddy-` that the Mac app puts first) or model, else the serial |
| `model`, `product`, `device` | As `adb` reports them |
| `transportId` | This connection's number, as text. It is only valid until the `adb` server restarts |
| `avd` | `{name, path}` of the AVD an emulator runs |
| `droidsim` | `{instance}` of a DroidSim unit |
| `identityError` | Why `avd` or `droidsim` is missing |

No connected devices is a success with an empty list. An emulator that was added with
`adb connect` is reported as `physical`, because `adb` does not say what it is.

### `devices --watch`

Keeps running and prints one line for each change. While nothing changes, it starts no
other program.

```json
{"protocolVersion":1,"event":"devices","data":{"adb":{},"devices":[]}}
{"protocolVersion":1,"event":"unavailable","error":{"code":"ADB_FAILED","message":"adb exited with status 1."}}
{"protocolVersion":1,"ok":true,"data":{"ended":"inputClosed"}}
```

- `devices` is always the whole list, as above. The first one comes
  at once if the `adb` server runs and every emulator answers.
- `unavailable` means that there is no list for now, such as when the `adb` server ends.
  It tries again every second, which starts the server. The next `devices` ends this.
- The last line is the only one with `ok`. It gives up
  without one, with exit code 1, if nobody reads its output for 10 seconds.
- It ends when its input closes, so it cannot outlive a program that gave it a pipe. With
  `</dev/null` it ends at once. In a terminal, use Ctrl-C.
- An emulator that does not answer is listed after 2 seconds with an `identityError`, and
  asked again later.
- `--timeout` does not apply.

## `avds`

Reads the AVD files directly, so it needs neither `adb` nor the emulator.
`data.avdHome` is `{path, source, exists}`: `ANDROID_AVD_HOME`, else
`ANDROID_USER_HOME/avd`, else `~/.android/avd`. Each entry of `data.avds` has:

| Field | Meaning |
| --- | --- |
| `name` | The AVD's name |
| `path` | Its content folder, with symbolic links resolved |
| `apiLevel` | Text, because it can be `37.2` or a preview name such as `Baklava` |
| `abi`, `deviceProfile` | From its settings |
| `systemImage` | The SDK package of its system image, or `null` if it is not in an SDK's `system-images` folder |
| `playStore` | Whether its system image includes the Play Store or its settings turn it on. `null` if its settings are missing |
| `screen` | `width`, `height` and `densityDpi` from its settings, or `null` if one is missing |
| `problem` | `missingFolder`, `missingConfig` or `unreadable`, else `null` |
| `lease` | Who has it, as the [lease records](#lease) say, or `null` if nobody has it or there are no leases here |
| `diskBytes` | Only with `--storage`, which has to look at all its files: the room it takes on the disk, or `null` if that cannot be read |

A `lease` has:

- `state`: `leased`, `stale` (no longer in force, and nobody took over), `reserved` (being
  started or changed), `stopping` or `corrupt`.
- `holder`, with `owner`, `purpose`, `expiresAt`, `expiresInSeconds` and `staleReason`, or
  `null` if the record is not a lease or cannot be read.
- `recordFiles`.
- `recoverable`: whether `lease recover --avd NAME` would try to clear a record. It can still
  refuse, because only it looks at what is running.

It comes from the records alone, so an emulator that somebody started without a lease shows
only in `devices`, and one that a finished lease left running is nobody's. If the records
cannot be read, the AVDs are listed all the same, every `lease` is `null`, and
`data.leaseError` has the `code` and `message`.

To find a running emulator's AVD, match `devices[].avd.path` with `avds[].path`. Two
AVDs can name the same folder; then compare names too. A running emulator can also use
an AVD that is not listed, such as one managed by Gradle.

The list can differ from `emulator -list-avds`. The emulator ignores
`ANDROID_USER_HOME`, also reads `ANDROID_SDK_HOME`, and uses the default folder when
`ANDROID_AVD_HOME` names one that does not exist.

## `screenshot`

```sh
adbuddy screenshot --output screen.png
adbuddy screenshot --device emulator-5554 --stdout > screen.png
adbuddy screenshot --folder shots --frame --label
```

Without `--device`, `ANDROID_SERIAL` is used, else the only device that is ready. If
several are ready, or several share the serial you named, the result is
`DEVICE_AMBIGUOUS`.

Emulators use the same serials again. If somebody chose a device a while ago, add
`--transport-id` with its `transportId` from [`adbuddy devices`](#devices). If another device, or
a new connection of the same one, has the serial by then, the result is `DEVICE_REPLACED` and
nothing is done. All commands with `--device` take it, except `emulator stop`, `lease check` and
`lease holder`.
It needs `--device` too. If two connected devices share a serial, `mirror`, `record` and commands
that change something may still refuse, as their tools know only the serial.

- `data` has `device` (`{serial, kind}`), `output`, `display`, `width`, `height`, `bytes`,
  `diagnosticBytes`, `original`, `halfSize` and `frame`. The size is that of the image in
  `output`. `diagnosticBytes` is how much text the device wrote besides the image. That text
  can be private, so it is never repeated. The last three are for `--folder`.
- The file appears complete or not at all. On a disk without hard links, such as exFAT,
  an empty file holds the name for a moment first. An existing file is replaced only with
  `--overwrite`. If it is a symbolic link, the link itself is replaced.
- If a capture fails part-way, what arrived is kept beside the output as a hidden
  `.partial` file only you can read, named by `details.partialPath`. It is not a
  screenshot.
- With `--stdout`, nothing is written until the image is complete. Check the exit code:
  the image is cut short if you stop reading or the time runs out.
- `--display ID` picks a physical display by the ID that
  `adb shell dumpsys SurfaceFlinger --display-id` shows.
- DroidSim needs its Android CLI in `~/.android/bin`. It has only one display.
- The image is checked for completeness, not for content. A dark screen is a valid image.

### In a folder

`--folder FOLDER` makes the folder if necessary, and names the file after the device and the
time here, such as `Pixel-9_2026-12-25_093005_042.png`. It never replaces a file: if a name is
taken, it adds `-2` and so on. It gives up after 60 seconds instead of 30.

| Option | Effect |
| --- | --- |
| `--frame` | Draws a frame around the image. An emulator gets its skin from the Android SDK if one fits, and `frame` is `skin`. Otherwise `frame` is `generic`. The name ends in `_framed` |
| `--original` | With `--frame`: also saves the image without the frame, named by `original` |
| `--label` | Writes the Android version and API level on every image |
| `--half-size` | Also saves a copy of half the width and height, named by `halfSize`. The name ends in `_50` |

- All files of one screenshot have the same number.
- Nothing appears in the folder until every image is ready, and a failure or Ctrl-C before
  that leaves nothing. If saving itself fails, `details.saved` lists the files that are there.
- Without these options, the file is exactly what the device sent.
- They need the program `adbuddy-media` beside `adbuddy`, which so far only the Mac app has.
  `capabilities` says in `framing` whether it is there.

## `mirror`

```sh
adbuddy mirror --device emulator-5554
adbuddy mirror --view-only
```

Opens a window with the device's screen, where the mouse and keyboard work as on the device.
It runs until the window closes. The device is chosen as for `screenshot`. There is no sound,
and the two clipboards stay apart.

This needs the scrcpy that ADBuddy.app contains, so it works only with the app's own command,
`ADBuddy.app/Contents/Helpers/adbuddy`. Elsewhere the result is `RECORDER_MISSING`.

```json
{"protocolVersion":1,"event":"started","data":{"device":{"serial":"PHONE1","kind":"physical"},"pid":4711}}
{"protocolVersion":1,"ok":true,"data":{"ended":"closed"}}
```

- `pid` is the process that has the window, for bringing it to the front. The window itself
  can take a few seconds more. If it cannot open, an error follows.
- `ended` is `closed` if somebody closed the window, and `requested` after Ctrl-C, SIGTERM or
  SIGHUP, or once a pipe it was given as input closes. Before `started`, any
  of these gives the error `CANCELED`.
- Unlike `devices --watch`, it goes on with `</dev/null`.
- If the device is unplugged, the result is `DEVICE_NOT_READY`.
- Another mirror of the same device opens another window.
- DroidSim has a window of its own already.

**Leases:** a device that somebody else has leased, reserved or put on hold is refused, before
anything is shown. Name your own lease with `--lease ID` or `ADBUDDY_LEASE`. `--view-only`
sends nothing to the device, so it needs no lease. `--ignore-lease` is for an app that has
asked a person. A lease that somebody gets later does not close a window that is open.

## `record`

```sh
adbuddy record --folder ./shots --time-limit 20s
adbuddy record --folder ./shots --scale 50 --show-taps
```

Records the screen as H.264 video, without sound. The device is chosen as for `screenshot`.
Like `mirror`, it needs the scrcpy inside ADBuddy.app. DroidSim cannot be recorded.

| Option | What it does |
| --- | --- |
| `--folder FOLDER` | Where the video goes. The folder is made if it is not there |
| `--time-limit TIME` | Ends by itself after this long. `3m`, the default, is the longest |
| `--bit-rate MBPS` | Megabits per second, from 1 to 200. The default is 8 |
| `--scale PERCENT` | 100, 75, 50 or 25 percent of the screen's own width and height |
| `--frame` | Also saves each clip with the device drawn around it, as for `screenshot` |
| `--label` | Writes the Android version and API level on the framed copy |
| `--show-taps` | Turns on the device's setting that shows a dot where the screen is touched, and afterwards off again. If it was on already, it stays on |

To stop it earlier, press Ctrl-C, send SIGTERM or SIGHUP, or close the pipe it was given as
input. With `</dev/null` it goes on until the time limit. Then wait for the last line. After
SIGKILL the recorder goes on until its time limit, and the clips stay in the hidden folder.
After the `stopped` event the clips are safe, and only an unfinished frame can stay there. It
has every warning except those about frames, for whoever does not wait for those.

```json
{"protocolVersion":1,"event":"ready","data":{"device":{"serial":"PHONE1","kind":"physical"},"timeLimitSeconds":20}}
{"protocolVersion":1,"event":"stopped","data":{"ended":"timeLimit","clips":["/shots/Pixel-9_2026-12-25_093005_042.mp4"],"warnings":[]}}
{"protocolVersion":1,"ok":true,"data":{"device":{"serial":"PHONE1","kind":"physical"},"ended":"timeLimit","clips":[{"output":"/shots/Pixel-9_2026-12-25_093005_042.mp4","original":null,"frame":null}],"warnings":[]}}
```

- `ready` means that the first picture is being recorded. Wait for it before doing what the
  video should show.
- `ended` is `requested`, `timeLimit`, or `interrupted` if the device was unplugged or the
  recorder failed. What was recorded until then is saved, and the command succeeds.
- There is a new clip each time the size of the picture changes, such as when a foldable is
  opened. Several clips are named `…_01.mp4`, `…_02.mp4` and so on, in order.
- Nothing is ever replaced. If a name is taken, all clips get `-2` after the time.
- If nothing was recorded, the result is an error and there is no `stopped`. Stopping it before
  there is a picture gives `CANCELED`. If there is none within 30 seconds, or before a short
  `--time-limit` ends, the result is `TIMEOUT`.
- A video ends about a second after the last change on the screen, even if the recording went on.
- With `--frame`, each framed copy is named after its clip, such as `…_framed.mp4`. Drawing
  starts after `stopped`, and a clip of three minutes can take one to three, depending on how
  much moves. In the last line
  `output` is the framed copy, `original` the clip and `frame` its kind, `skin` or `generic`.
  To leave out the frames that are not finished, send another signal after `stopped`. Closing
  the input does not.
- While it works, the folder has a hidden folder named `.adbuddy-recording-…`.

Each entry of `warnings` has `code`, `message`, and in `file` the clip that it is about, or
`null`:

| Warning | Meaning |
| --- | --- |
| `ENDED_EARLY` | `ended` is `interrupted`; `message` says why |
| `CLIP_LOST` | The last part could not be saved |
| `CLIP_NOT_MOVED` | A clip could not get its name. It stays in the hidden folder, and `file` says where |
| `FRAME_FAILED` | A clip got no framed copy; `message` says why |
| `FRAME_CANCELED` | The same, because of a signal |
| `SHOW_TAPS_NOT_SET` | The device did not turn the setting on |
| `SHOW_TAPS_NOT_RESTORED` | The setting is still on, or nobody can tell, such as after unplugging. If the recording failed, the error has this message in `details.showTaps` |

**Leases:** recording changes nothing on the device, so it needs no lease. `--show-taps`
does, as for `mirror`.

If two recordings of one device both use `--show-taps`, the dots disappear from the second
when the first ends.

## `install`

```sh
adbuddy install app.apk --device PHONE1 --open
```

Installs one APK. If the app is there already, it is updated and keeps its data. Nothing is ever
removed or downgraded for it.

```json
{"protocolVersion":1,"ok":true,"data":{"device":{"kind":"physical","serial":"PHONE1"},"file":"/work/app.apk","open":{"activity":"com.example.MainActivity","opened":true,"package":"com.example"}}}
```

- `--open` opens the app afterwards. This needs `aapt2` from the Android SDK Build-Tools. If it
  does not work, the app is installed all the same, so `ok` is `true`. `open` then has `opened`
  `false`, a `code` and a `message`. If opening was cut off, `opened` is `null`. Without
  `--open`, `open` is `null`.
- `INSTALL_FAILED` has the device's reason in `details.reason`, such as
  `INSTALL_FAILED_VERSION_DOWNGRADE`, if it gave one.
- It gives up after 10 minutes, or `--timeout`.
- App bundles and split APKs do not work.

## `app`

```sh
adbuddy app current
adbuddy app restart com.example.app
adbuddy app clear --foreground --restart
adbuddy app uninstall com.example.app
```

| Command | What it does |
| --- | --- |
| `current` | Says which app is in front |
| `start` | Starts the app as its icon does. Needs Android 7 or later |
| `stop` | Stops the app at once. The device does not say whether the app is installed |
| `restart` | Both |
| `clear` | **Deletes all of the app's data on the device.** `--restart` starts it again |
| `uninstall` | **Removes the app and its data** |

Name the app's package, or use `--foreground` for the app in front. `uninstall` always needs the
name, because another app can come to the front meanwhile. If an app is there for several users of
the device, such as in a work profile, `clear` clears that of the main user. `data` has `device` and the `package`.

If a step fails, `details.step` names it, and `details.done` lists the steps before it that worked.

## `open-link`

```sh
adbuddy open-link 'https://example.com/?a=1&b=2'
adbuddy open-link myapp://page --package com.example.app
```

Opens a link in the app that Android chooses, or in that of `--package`. Put the link in quotes. It
reaches the device exactly as you wrote it. `data` has `device`, `uri` and `package`.

### Devices and leases

`install`, `app` and `open-link` choose the device as [`mirror`](#mirror) does, and all but
`app current` need its lease if it is leased. DroidSim is not supported. Closing the input does not
end them.

If a command is interrupted, takes too long or loses the device when it may have begun to change
something, the error has `details.outcome` `unknown`: the device may have done it anyway. That is
also so if the device's answer tells neither that it was done nor why not.

## `device`

```bash
adbuddy device show
adbuddy device set dark-theme toggle
adbuddy device set navigation gestures
adbuddy device set layout-bounds on
adbuddy device set gpu-bars off
adbuddy device open-settings
```

The device is chosen as [`install`](#devices-and-leases) does. All but `device show` need its lease
if it is leased, and do not work with DroidSim.

`device show` answers with `device` and:

| Field | Meaning |
| --- | --- |
| `androidVersion`, `apiLevel` | Such as `"16"` and `36` |
| `language` | Such as `en-AU`, or null if the device does not say |
| `screen` | `width`, `height` and `density` as they are now, `physicalWidth` and `physicalHeight`, and `isOverridden`: whether somebody changed the size or density. Null if the device does not say |
| `internalDisplays` | For a device with several built-in screens, such as a foldable: the `id`, `width`, `height` and `density` of each, the largest first. Otherwise empty |

For DroidSim, `screen` is that of its window.

| Setting | Values | What it is |
| --- | --- | --- |
| `dark-theme` | `on`, `off`, `toggle` | Android's dark theme |
| `navigation` | `gestures`, `buttons` | How people go back and home |
| `layout-bounds` | `on`, `off` | Outlines around everything on the screen |
| `gpu-bars` | `on`, `off` | Bars that show how long each frame took to draw |

`device set` answers with `device`, `setting` and its new `value`. After `toggle`, that is `on` or
`off`. Drawing aids are gone when the device restarts.

If a setting fails with `DEVICE_SETTING_FAILED`, `details.step` says where: `read`, `unsupported`,
`set`, `verify` or `refresh`. `details.changed` is true, false, or null if nobody knows. After
`refresh` the setting is on the device, but apps that were running may not show it yet. An
interrupted change has both details too.

## `logcat`

```sh
adbuddy logcat
adbuddy logcat --package com.example.app --level w
adbuddy logcat --since 2m
adbuddy logcat --for 20s --package com.example.app
adbuddy logcat --follow
```

Prints the newest entries of a device's log, and ends. With `--follow` or `--for` it
[goes on](#following).

```json
{"protocolVersion":1,"ok":true,"data":{"device":{"kind":"physical","serial":"PHONE1"},"entries":[{"level":"E","message":"FATAL EXCEPTION: main\nProcess: com.example, PID: 4711","package":"com.example","pid":4711,"tag":"AndroidRuntime","tid":4730,"time":"2026-12-24T06:03:07.045123Z","uid":10234}],"hasOlder":false}}
```

| Option | Effect |
| --- | --- |
| `--lines N` | At most this many past entries, up to 50000. Default: 500. With `--package` or `--level`, only those that match count |
| `--since TIME` | Only past entries since then: such as `30s`, `5m` or `2h` ago by the device's clock, or a `time` from an earlier answer |
| `--package PACKAGE` | Only entries of this app |
| `--level LEVEL` | Only entries of this level and above: `v`, `d`, `i`, `w`, `e` or `f`, for fatal |
| `--follow` | Goes on with new entries until it is stopped |
| `--for TIME` | As `--follow`, but only for this long, up to `1h` |

- `entries` are in the order in which Android keeps them, the oldest first. `hasOlder` says that
  more matched, so a larger `--lines` shows them, up to 32 MiB of text.
- `time` is in UTC, from the device's clock. One entry can have several lines in `message`.
- `package` is found by the account (`uid`) that Android gives each app, so it is also there for an
  app that has crashed. Some apps share an account, as Google Play services does with others. For
  these `package` is null, and `--package` shows the entries of all of them. What an app runs in an
  isolated process, as browsers do, has another account.
- `--package` fails with `APP_NOT_INSTALLED` if the app is not there, unless it goes on.
- It only reads. No lease is needed, and the device's log is never cleared.
- It needs Android 7, and `--package` needs Android 8. DroidSim has no log.
- The device is chosen as [`mirror`](#mirror) does.

### Following

```json
{"protocolVersion":1,"event":"connected","data":{"device":{"kind":"physical","serial":"PHONE1"},"packageInstalled":null}}
{"protocolVersion":1,"event":"entries","data":{"entries":[]}}
{"protocolVersion":1,"event":"gap","data":{"count":1840,"reason":"slowReader"}}
{"protocolVersion":1,"event":"disconnected","error":{"code":"DEVICE_NOT_READY","message":"The connection to PHONE1 broke off.","details":{"serial":"PHONE1"}}}
{"protocolVersion":1,"ok":true,"data":{"device":{"kind":"physical","serial":"PHONE1"},"ended":"requested"}}
```

- `connected` comes first, and again after each lost connection. `packageInstalled` says whether the
  app of `--package` is there. Its entries also appear if it is installed later. All that is logged
  after the first `connected` is shown, so wait for it before you do what you want to see.
- `entries` has up to 500 of them: first past ones, as many as `--lines` says, and then new ones,
  mostly within a tenth of a second. `--lines 0` leaves out the past.
- If the connection is lost, it waits for the device and goes on after the last entry, so nothing is
  missing or there twice. If another device has the serial by then, it ends with `DEVICE_REPLACED`.
  It also ends if the connection is lost while it still reads the past entries.
- `gap` says that entries are missing between those before and after it:

| `reason` | Meaning |
| --- | --- |
| `slowReader` | Whoever reads this output was too slow, so `count` entries were dropped |
| `notInLog` | The last entry is no longer in the device's log, so others may be gone too |
| `clockChanged` | The same, and the device's clock was set back |
| `restarted` | Android was restarted. The end of its earlier log is gone |

  Only `slowReader` has a `count`. Some losses cannot be seen: Android limits how much it keeps for
  each part of the system, and skips entries if its connection to the computer is too slow.
- While nobody reads its output, it goes on and waits, for as long as the output is open. After it
  has ended, it waits 10 seconds at most, and then gives up without a last line, with exit code 1.
- It ends after `--for`, when it is interrupted, or when a pipe that is its input closes. `ended`
  is `timeLimit` or `requested`. The time of `--for` begins after the past entries.

## `emulator`

```sh
adbuddy emulator start Pixel_9 --headless
adbuddy emulator stop Pixel_9
```

On Macs with Apple silicon, starting, stopping, creating and deleting respect
[leases](#lease).

`emulator start` returns once Android is up. `data` has `avd`, `serial`, `started` (whether
this command started it) and `log` (the emulator's output, if it did). The emulator goes on
after the command, and after the terminal is closed.

| Option | What it does |
| --- | --- |
| `--mode cold` | Android starts as after a power cut, with its data kept. This is the default |
| `--mode quick` | It goes on where the emulator last stopped, if that was saved |
| `--mode wipe` | It starts as new. **This erases the AVD's data** |
| `--headless` | No window and no sound |
| `--reuse` | Uses the emulator as it is if the AVD runs already. Otherwise that is `EMULATOR_ALREADY_RUNNING` |
| `--developer-options` | Also turns on Developer Options and USB debugging |
| `--boot-timeout 5m` | Waits longer than 3 minutes for Android |
| `--lease ID` | Starts the emulator of your lease if it is not running, as `lease acquire` would |

- If Android is not up in time, or you cancel, the emulator goes on. `details` has its `avd`,
  its `log`, and its `serial` if it has one.
- If the emulator ends early (`EMULATOR_START_FAILED` with `details.exited`), `details` also has
  `emulatorOutput`, the end of its log, and `wasUp`: whether Android had started by then. If so,
  somebody may have closed the window.
- `emulator stop NAME`, or `--device SERIAL`, returns once adb no longer lists the
  emulator. `data` has `avd`, `serial` and `stopped`. It stops only emulators that run one of
  this account's AVDs.
- Where there are leases, neither command touches an emulator that someone has leased, and
  neither works during maintenance. An emulator that you start without a lease is not
  reserved for you: use `lease acquire` for that.
- Elsewhere nothing keeps two people from starting or stopping the same AVD.

### Creating and deleting AVDs

```sh
adbuddy emulator images --installed
adbuddy emulator profiles
adbuddy emulator create Test_9 --image 'system-images;android-36;google_apis;arm64-v8a' --profile pixel_9
adbuddy emulator delete Test_9
```

These use `avdmanager` and `sdkmanager` from the Android SDK Command-line Tools. Those need Java:
the one that `JAVA_HOME` names, else the one inside Android Studio if it is in `/Applications` or
`~/Applications`, else whichever they find themselves.

| Command | What it does |
| --- | --- |
| `create NAME` | Makes an AVD. `--storage 12G` sets its internal storage, which is 10G otherwise. `data` is one entry as in [`avds`](#avds), without `lease` and `diskBytes` |
| `create NAME --replace` | Also deletes the AVD of this name if there is one. **This erases everything on it** |
| `delete NAME` | **Erases the AVD and everything on it.** `data` has `avd` and `deleted` |
| `images` | `data.images` lists system images: `id`, `apiLevel`, `tag`, `abi`, `description` and `installed`. `--installed` leaves out the others and does not ask for them |
| `profiles` | `data.profiles` lists the device profiles |
| `install-image ID` | Downloads a system image, which can be more than a gigabyte. `data` has `image` and `installed`, which is `false` if it was there already |

- `install-image` downloads nothing unless you add `--accept-licenses`, because installing an
  image accepts the Android SDK licenses. Add it only if whoever owns the SDK agrees to them.
- `create` and `delete` leave alone an AVD that is running or, where there are leases, leased.
  Deletion and replacement require an unshared standard folder named `NAME.avd`
  in the AVD home. Linked folders, custom content locations, relative `path=` entries
  and nonempty folders without a matching readable AVD are refused with
  `AVD_FOLDER_SHARED`. Android's separate `path.rel` fallback still works when
  a moved AVD resolves to its standard folder.
- Where there are no leases, an emulator that began to start a moment ago may not count as
  running yet.
- An AVD appears complete or not at all. If `create` fails or you cancel it, everything is as
  before. If it is killed, a hidden `.adbuddy-new-` folder can stay in the AVD folder, which a
  later `create` erases after a day.

## `droidsim`

```sh
adbuddy droidsim profiles
adbuddy droidsim open app.apk --profile tablet
adbuddy droidsim stop adbuddy-com.example-tablet
```

DroidSim is Google's way to run one app in a window on a Mac, without an emulator. It needs Apple
silicon, and Google's Android CLI with its DroidSim pack in `~/.android`. `adbuddy` installs
neither.

| Command | What it does |
| --- | --- |
| `profiles` | `data.profiles` has the devices that a window can look like, including your own |
| `open FILE` | Opens the app and waits until its window closes. `--profile` is `phone` unless you choose another |
| `stop INSTANCE` | Closes a window, whoever opened it. `data.wasOpen` is `false` if there was none |

```json
{"protocolVersion":1,"event":"started","data":{"instance":"adbuddy-com.example-tablet","profile":"tablet","serial":"emulator-5584"}}
{"protocolVersion":1,"ok":true,"data":{"ended":"closed","instance":"adbuddy-com.example-tablet"}}
```

- **The window outlives the command.** When `open` is interrupted, or its input closes, `ended` is
  `detached` and the window stays. `stop` closes it. After that, or if `open` was killed, a window
  that somebody closes by hand stays in `adb`'s list until `stop`.
- `started` comes when DroidSim runs. The app may need a moment more, and can still fail to start.
- An app with the same profile is open only once. Its data is kept for the next time.
- `serial` is how the window is listed by [`adbuddy devices`](#devices), which takes a moment.
  It is `null` if DroidSim had to choose a port itself.
- A `warning` line has an `error`. With the step `adbd`, `adb` does not list the window, which still
  works. Otherwise the window is closed, but `adb` may still list it; `stop` tries again.
- `stop` answers when the window is gone, so the app can be opened again at once.
- The package's name comes from `aapt2` in the Android SDK's build tools. Without it, the window
  is named after the file, and has other data than a window named after the package.
- [`screenshot`](#screenshot) and [`device show`](#device) work with these windows. Most other
  commands refuse them, because DroidSim lacks what they need.

There are no leases for DroidSim windows. Close only those that you opened.

## `head-unit`

```sh
adbuddy head-unit install --accept-licenses
adbuddy head-unit status --device PHONE1
adbuddy head-unit start --device PHONE1
```

Runs the Desktop Head Unit of the Android SDK, which shows Android Auto from a phone or an emulator
as a car would. It works only on macOS.

| Command | What it does |
| --- | --- |
| `status` | `data` has `installed` and `executable`. With `--device`, `androidAuto` has `version` (`null` if the app is not there), `isStub` and `serverRunning` (`null` if the device does not say) |
| `install` | Downloads the head unit into the first Android SDK that `adbuddy` finds, or that of `--sdk`. It needs `--accept-licenses`, as [`emulator install-image`](#emulator) does. `data` has `executable` and `installed`, which is `false` if it was there already |
| `open settings` | Opens Android Auto's settings on the device |
| `open store` | Opens Android Auto in Google Play on the device |
| `start` | Shows the head unit in a window until that closes |

The device needs the full Android Auto app. Phones come with a stub, which `isStub` tells and
Google Play updates. In the settings, tap **Version** ten times for developer mode, then choose
**Start head unit server** from the menu. Keep the device unlocked.

```json
{"protocolVersion":1,"event":"started","data":{"device":{"kind":"physical","serial":"PHONE1"},"pid":4711}}
{"protocolVersion":1,"ok":true,"data":{"ended":"closed","warning":null}}
```

- `start` ends, and chooses the device, as [`mirror`](#mirror) does.
- `closed` also covers a head unit that ended by itself without an error, such as after losing the
  phone.
- It opens a free port of this computer that leads to the phone, and closes it at the end. If that
  fails, `warning` has the `code` `TUNNEL_LEFT` and a `message`. After an error of the head unit,
  `details.warning` has the message. The port also goes when the device is unplugged.
- The head unit runs in a macOS sandbox that keeps it from watching the keyboard and the mouse,
  which it would otherwise ask for. It is never started without that.

**Leases:** `open` and `start` need your lease if somebody has leased the device, as `mirror`
does. `status` only looks.

## `lease`

A lease keeps a device for you while others on this Mac look for one. It needs a Mac with
Apple silicon. Elsewhere every `lease` command fails with `LEASE_UNSUPPORTED_PLATFORM`, and
`capabilities` says `"leases":{"available":false,"reason":"unsupportedPlatform"}`.

`adbuddy` and `@androperator/emulator` 0.4 share the same leases, so both can be used on one
Mac.

```sh
adbuddy lease acquire --purpose "Test the sign-in screen"
adbuddy lease check --lease 1a2b3c4d
adbuddy lease release --lease 1a2b3c4d
```

| Command | What it does |
| --- | --- |
| `lease acquire --purpose TEXT` | Gets a free emulator, and starts it if needed. `--avd NAME` or `--phone SERIAL` asks for one device; `--api`, `--form` and `--playstore` narrow the choice |
| `lease check --lease ID` | Confirms that the device is still yours and answers |
| `lease renew --lease ID` | Sets a new end, `--ttl` from now. Without it, an hour |
| `lease restart --lease ID` | Starts the lease's emulator again |
| `lease release --lease ID` | Ends the lease. The emulator goes on for the next holder unless you add `--stop` |
| `lease status` | Shows every AVD and phone, and who has it |
| `lease holder --device SERIAL` | Shows who has leased one device. Waits for no other command or device |
| `lease recover --avd NAME` | For a person: clears what ended leases left on an AVD |
| `lease hold --phone SERIAL` | For the phone's owner: ends its lease and keeps everyone off |
| `lease unhold --phone SERIAL` | For the phone's owner: ends the hold |
| `lease maintenance on` | Pauses new leases. `off` lets them begin again |

- Use only the `serial` from `acquire` or `check`. A phone's can change when it reconnects.
- An expired lease is not taken away until someone asks for its device with `--reclaim`. Until
  then, `renew` brings it back.
- `--wait 15m` waits for a device in use. Without it, the result is `LEASE_HELD` or
  `LEASE_NONE_AVAILABLE` at once. If `details.retryable` is `true`, trying again later can help.
- Leases never start, stop or change a phone. They only read its serial, model and boot ID.
- A lease records an owner for others to see: `--owner`, else `ANDROPERATOR_LEASE_OWNER`,
  `CLAUDE_SESSION_ID` or `CODEX_THREAD_ID`. It also records the folder you work in. Once that
  is deleted, others can take over the lease. If you work on another computer, pass
  `--owner-host NAME`. No folder is recorded then unless you add `--worktree` with a full path.
- The `adb` server must be on this Mac.

### Results

`expiresAt` is a time in UTC and `expiresInSeconds` counts from now. A lease that has expired
has a negative number. What is not known, or does not apply, is `null`.

| Command | `data` for an emulator | `data` for a phone |
| --- | --- | --- |
| `acquire` | `lease`, `avd`, `serial`, `expiresAt`, `expiresInSeconds`, `launch`, `adopted`, `reclaimed` | `lease`, `phone`, `model`, `serial`, `transports`, `expiresAt`, `expiresInSeconds`, `reclaimed` |
| `check` | `lease`, `avd`, `serial`, `bootId`, `expiresAt`, `expiresInSeconds` | The same as `acquire`, without `reclaimed` |
| `renew` | `lease`, `avd`, `expiresAt`, `expiresInSeconds` | `lease`, `phone`, `expiresAt`, `expiresInSeconds` |
| `restart` | `lease`, `avd`, `serial`, `expiresAt`, `expiresInSeconds`, `launch` | |
| `release` | `released` (the lease), `avd`, `stopped` | `released`, `phone` |
| `recover` | `avd`, `records` | |
| `hold` | | `phone`, `model`, `note`, `since`, `ended` (the holder whose lease this ended) |
| `unhold` | | `phone`, `removed` (whether it was on hold) |

- `launch` has `id`, `pid` and `log` (the emulator's output). It is `null` if something else
  started the emulator.
- `adopted` says whether the emulator was running already, and `reclaimed` which lease this
  one took over from.
- `phone` is the hardware serial and `transports` every name that `adb` has for the phone.
- `maintenance` has `maintenance`, which is `true` while it is on.
- A holder, here and in `details.holder`, has `lease`, `purpose`, `owner` (`label`, `worktree`,
  `host`), `expiresAt`, `expiresInSeconds` and `staleReason`, which says why the lease is no
  longer in force.
- Each of the `records` of `recover` has `kind`, `id`, `file`, `state`, `action`, `code`,
  `signaled`, `inconsistent` and `groupMembers`. `action` is `stopped` (its emulator was
  stopped and the record removed), `discarded` (another emulator runs the AVD now, so only the
  record was removed), `removed`, `skipped` or `kept`; `code` says why it was one of the last
  two. `inconsistent` is what an interrupted SDK command may have left behind, and
  `groupMembers` are processes that may be left of a removed emulator or command.

`status` has `avds`, `phones`, `orphans`, `unidentified`, `maintenance`, `endpoint` (the `adb`
server) and `root` (the folder of the records):

- Each of the `avds` has `name`, `aliases`, `api`, `form`, `playStore`, `serial`, `state`,
  `holder` and `recordFiles`.
- Each of the `phones` has `phone`, `model`, `serial`, `transports`, `state`, `holder`, `hold`
  (`note`, `since`, `endedLease`) and `recordFile`.
- `state` is `free`, `leased`, `stale` (its lease is no longer in force, and nobody took over),
  `idle` (left running by a finished lease), `reserved`, `stopping`, `unleased-running`, `hold`
  or `corrupt`.
- The `holder` of an AVD also describes records that are not leases, so it has `kind`,
  `recordState`, `note` and `heldAs` (the name the record is filed under) as well. If `kind`
  is not `lease`, its `lease` is only the record's own ID, and nobody is named.
- `orphans` are records of AVDs that are not there, with `holder` and `recordFiles`.
  `unidentified` are devices that did not say what they are, with `serial` and `reason`.

`holder` has `device` (the serial you asked for), `holder` and `hold`:

- `holder` and `hold` are as in `status`, or `null`. The command succeeds whoever has the device.
- `holder` is only ever a lease, also one that is no longer in force. An emulator that is idle,
  reserved or runs without a lease has `null`, and so has a device that is not connected and is
  not in any record.
- `null` is never a guess. If there are records and the device or its record cannot be read, the
  command fails: `ADB_QUERY_FAILED`, `ADB_NOT_FOUND` (its server does not run, and there is no
  `adb` to start it), `PHONE_UNIDENTIFIED`, `LEASE_CORRUPT_RECORD`, `LEASE_CONFLICTING_RECORDS`,
  `LEASE_STORE_ERROR` or, if the records keep changing, `LEASE_LOCK_TIMEOUT`.
- It uses neither `ADBUDDY_LEASE` nor `EMULATOR_LEASE`. Compare `holder.lease` with your own.
- The answer is true for now. Someone can lease the device a moment later.

[How leases work](leases.md) has the rules behind this.

## `settings`

How captures are made when nobody says otherwise: by the tools of [`mcp`](#mcp). The commands
`screenshot` and `record` do not use them; they do what their options say.

```sh
adbuddy settings
adbuddy settings set --screenshot-frame on --recording-bit-rate 20
```

`set` changes what it names and leaves the rest alone.

| Option | Default | What it does |
| --- | --- | --- |
| `--folder FOLDER` | `default` | Where captures go. `default` is Screenshots in your home folder |
| `--screenshot-frame on` | `off` | Draws the device around screenshots |
| `--screenshot-keep-original on` | `off` | Also saves framed screenshots without the frame |
| `--screenshot-half-size on` | `off` | Also saves a copy of half the width and height |
| `--screenshot-label on` | `off` | Writes the Android version on screenshots and on framed recordings |
| `--recording-bit-rate MBPS` | `8` | Megabits per second, from 1 to 200 |
| `--recording-scale PERCENT` | `100` | 100, 75, 50 or 25 percent of the screen's own size |
| `--recording-show-taps on` | `off` | Shows a dot where the screen is touched |
| `--recording-frame on` | `off` | Also saves each clip with the device drawn around it |

Both commands answer with all settings, the `file` they are in, and `exists`, which is `false`
as long as nobody has changed anything:

```json
{"protocolVersion":1,"ok":true,"data":{"exists":false,"file":"/Users/you/Library/Application Support/ADBuddy/settings.json","folder":null,"recording":{"bitRate":8,"frame":false,"scale":100,"showTaps":false},"screenshot":{"frame":false,"halfSize":false,"keepOriginal":false,"label":false}}}
```

A `folder` of `null` is the default one.

## `mcp`

A Model Context Protocol server for coding agents, on stdin and stdout. It opens no network port.
Your MCP client starts it, with a configuration such as:

```json
{"mcpServers":{"adbuddy":{"command":"/path/to/adbuddy","args":["mcp"]}}}
```

Add `--sdk` or `--adb` as for the other commands if it cannot [find `adb`](#finding-adb).

| Tool | Arguments | What it does |
| --- | --- | --- |
| `list_devices` | | Lists what `adb` sees |
| `list_emulators` | | Lists AVDs, and which of them run |
| `start_emulator` | `name`, `mode` | Starts an AVD, or uses it if it runs. `mode` is `quick_boot` (default) or `cold_boot` |
| `stop_emulator` | `serial` | Stops an emulator |
| `take_screenshot` | `serial` | Saves the screen as a PNG |
| `start_screen_recording` | `serial`, `bitRateMegabitsPerSecond`, `resolutionPercentage`, `showsTaps`, `lease` | Records for up to three minutes. Only in the Mac app's `adbuddy` |
| `stop_screen_recording` | `recordingId` | Ends a recording, or gets one that has ended by itself, and saves its `clips` |

Files go where the [settings](#settings) say, which also decide about frames, copies and labels,
and about a recording's arguments that were left out. They are read for each call.

Results are in `structuredContent`, and as text. If `isError` is `true`, they have `error` and
`code`, which is one of the [error codes](#error-codes) or `RECORDING_ACTIVE`,
`RECORDING_NOT_FOUND`, `RECORDING_STOPPING` or `COMMAND_FAILED`, and maybe `hint` and `details`.
A recording can be saved and still have a `warning`.

The tools respect [leases](#lease), and cannot override one. To show taps on a device that you have
leased yourself, pass your `lease`, or set `ADBUDDY_LEASE` for the server. `start_emulator` and
`stop_emulator` refuse every leased emulator, also yours: use `adbuddy lease` for it. Nothing here
can erase an AVD.

A call that the client cancels ends without an answer. A recording whose stop is canceled
is still saved, and can be asked for again. When the client closes the input, recordings end and
their clips are saved; frames are finished after that. Emulators go on, and calls that still run
get no answer.

## `version` and `capabilities`

- `version`: `version`, `commit` (`null` unless it was set when building) and
  `platform` (`{os, arch}`).
- `capabilities`: `platform`, `commands`, and `leases`, `framing`, `mirroring`, `recording` and
  `droidsim` (`{available, reason}`).

## `guard`

Leases only work if everyone respects them, and `adb` itself knows nothing of them. The guard
is a program named `adb` that runs the real one only for a device that you have leased.

```sh
adbuddy guard path                        # {"ok":true,"data":{"folder":"/some/where/guard"}}
export PATH="/some/where/guard:$PATH"
export ADBUDDY_LEASE=0123abcd
adb shell getprop ro.build.version.sdk
```

- `guard path` makes the folder with the guard, beside the `adbuddy` program, and gives its
  name in `folder`. It changes no settings. Put the folder first on the `PATH` of the agents and
  scripts that should be held to their leases. Leases work without it too. The `adbuddy` inside
  the Mac app refuses, because a new file would break the app's signature.
- `guard status` says what `adb` means in the shell that runs it: `active`, `adb` (the first on
  the `PATH`), `folder` (`null` until `guard path` made it) and `real` (the `adb` that the guard
  would run, found [as usual](#finding-adb)).
- `ADBUDDY_LEASE` names your lease. `EMULATOR_LEASE`, which older tools set, works too. Without
  either, only commands that touch no device run, such as `adb devices`.
- The device is the leased one. `-s` or `ANDROID_SERIAL` may name it, by the serial that `adb`
  lists, and naming another is refused.
- Before each command the guard makes sure of the lease, as `lease check` does. The command then
  goes to the connection that was checked, even if another device gets the same serial.
- `adb wait-for-device` waits about two minutes for a phone and 30 seconds for an emulator, then
  says what is wrong. Use it after `adb root` and `adb unroot`, which do not wait for the device
  themselves here. Like that of `adb`, it can end too early if the device has not gone yet.
- After installing another version of `adbuddy`, run `guard path` again and look at `guard
  status`: without the folder, `adb` is the real one again.
- Input, output and exit status are those of the real `adb`. A refusal is on stderr, begins with
  `adb: refused by adbuddy:` and has the exit status 1.

These are refused whatever you have leased, because they concern everyone's devices, could make
yours unreachable or are not known to be safe:

- `kill-server`, `reconnect`, `connect`, `disconnect`, `pair`, `mdns`, `forward --remove-all`,
  `keygen`, `tcpip`, `usb`, `attach`, `detach`, `emu`, `sideload`, `remount -R`,
  `disable-verity` and `enable-verity`
- `reboot` of an emulator, which would end its lease: use `lease restart`
- `wait-for-…`, except `wait-for-device` on its own
- `-a`, `-d`, `-e`, `-t`, `-H`, `-P` and `-L` before the command, and anything the guard does not
  know

The guard also refuses if its `adb` has another version than the running server, because `adb`
would then restart the server.

It guards against mistakes, not against someone who wants to get around it: the real `adb` still
works by its path. It does not see what a command does on the device, so `adb shell reboot` ends
an emulator's lease, and `adb forward` can take or remove a local port that someone else uses.
If the server restarts just after the check, a command can fail or, in theory, reach another
device.

## Error codes

| Code | Meaning |
| --- | --- |
| `SYSTEM_IMAGE_NOT_INSTALLED` | The system image is not in the SDK. `emulator images` lists those there are |
| `USAGE` | The command or an option is wrong |
| `ADB_NOT_FOUND` | No `adb` in any of the places in `details.searched` |
| `ADB_INVALID` | The `adb` or SDK you named cannot be used |
| `ADB_FAILED` | `adb` could not run or reported a failure |
| `TIMEOUT` | It took longer than `--timeout` (10 seconds for `devices`, 30 for `screenshot`, 60 with `--folder`) |
| `CANCELED` | It was interrupted |
| `NO_DEVICE` | No device is ready |
| `DEVICE_NOT_FOUND` | The device you named is not connected |
| `DEVICE_REPLACED` | The serial you named has another connection than `--transport-id`; `details.transportIds` has the present ones. From `logcat`: another device has the serial now |
| `DEVICE_AMBIGUOUS` | Several devices are ready, or share the serial you named |
| `DEVICE_NOT_READY` | The device is connected but cannot be used, or disconnected |
| `UNSUPPORTED_DEVICE` | The device cannot do this |
| `AVD_HOME_UNREADABLE` | The AVD folder is there but cannot be read |
| `APK_INVALID` | The file is not a readable `.apk`. `details.file` names it |
| `APK_NOT_LAUNCHABLE` | Only in `open` of [`install`](#install): the app has nothing to open |
| `INSTALL_FAILED` | The device refused the app. `details.reason` says why, or is `null` |
| `NO_FOREGROUND_APP` | It cannot be told which app is in front |
| `APP_ACTION_FAILED` | `details.step` did not work: `start`, `stop`, `clear` or `uninstall`. `details.done` lists those that did |
| `DEVICE_SETTING_FAILED` | A setting could not be changed or confirmed. `details.changed` says what is left of it |
| `APP_NOT_INSTALLED` | The app is not on the device. `details.package` names it |
| `LOGCAT_FAILED` | The log could not be read. `details.adbOutput` has what the device said about it |
| `OPEN_FAILED` | Android opened nothing. `details.adbOutput` has the reason |
| `CAPTURE_FAILED` | The device could not capture its screen |
| `INVALID_IMAGE` | What arrived is not one complete PNG |
| `SETTINGS_UNREADABLE` | The settings file is damaged or cannot be read. `details.file` names it |
| `SETTINGS_NOT_SAVED` | The settings could not be saved, and are as they were |
| `OUTPUT_EXISTS` | The output file is already there |
| `OUTPUT_FAILED` | The image could not be saved |
| `IMAGE_PROCESSING_FAILED` | A frame, label or smaller copy could not be made. `details.step` is `frame`, `label`, `halfSize` or `helper` |
| `MEDIA_HELPER_MISSING` | The program for frames, labels and smaller copies is not beside this `adbuddy` |
| `RECORDER_MISSING` | This `adbuddy` is not the one inside ADBuddy.app, which has the program for this |
| `RECORDING_FAILED` | Nothing was recorded. `details.recorderOutput` has the reason, if scrcpy gave one |
| `MIRROR_FAILED` | The screen could not be shown. `details.recorderOutput` has the reason, if scrcpy gave one |
| `DROIDSIM_NOT_SET_UP` | DroidSim cannot run here, or is not installed |
| `DROIDSIM_ALREADY_OPEN` | The app is open with this profile. `details.instance` names the window |
| `DROIDSIM_FAILED` | `details.step` did not work: `profiles`, `ping`, `look` (at the running programs), `app`, `adbd` (listing the window in `adb`), `leftover` (ending what lists a closed window) or `quit`. For `app`, `details.reason` is `crashed`, `notResponding` or `null`, and `details.droidsimOutput` has what DroidSim said about it |
| `HEAD_UNIT_FAILED` | The head unit ended with an error, and `details.output` has what it said. Or `details.step` did not work: `tunnel` (the port to the phone) or `open`, for which `details.adbOutput` has the reason |
| `HEAD_UNIT_NOT_INSTALLED` | The head unit is not in the SDK. `details.license` is `true` if `install` needs `--accept-licenses`, and `false` if installing failed. `details.hasSdk` is `false` if there is no SDK to install it into |
| `HEAD_UNIT_PROTECTION_MISSING` | macOS has no `sandbox-exec`, so the head unit was not started, or refused it, as where `adbuddy` runs in a sandbox itself. That is known only after `started` |
| `ADB_QUERY_FAILED` | This Mac or `adb` could not answer something that the lease depends on. Nothing was decided |
| `ANDROID_AVD_ALREADY_EXISTS` | There is an AVD of this name already |
| `ANDROID_AVD_CREATE_FAILED` | The AVD could not be made. Nothing was changed, unless `details.notPutBack` lists files that could not be put back, or `details.made` says that the AVD was made but could not be read |
| `ANDROID_CATALOG_QUERY_FAILED` | The SDK's tools could not list system images or profiles |
| `ANDROID_SDK_TOOL_MISSING` | The SDK's emulator, or its tool in `details.tool`, is in none of the places in `details.searched` |
| `ANDROID_SYSTEM_IMAGE_INSTALL_FAILED` | The image could not be downloaded. `details.license` is `true` if that is because `--accept-licenses` was not given |
| `AVD_FOLDER_SHARED` | The AVD's folder is not its own, so it is not deleted. `details.sharedWith` names the other AVD, if there is one |
| `EMULATOR_ALREADY_RUNNING` | The AVD runs, or is starting or stopping. `details.serial` names it if it is up |
| `EMULATOR_BOOT_TIMEOUT` | Android was not up after `--boot-timeout`. For a lease, `details.leaseKept` says whether it is still there |
| `EMULATOR_DELETE_FAILED` | The AVD's files could not be removed |
| `EMULATOR_NOT_FOUND` | There is no AVD with this name, or its files are not all there |
| `EMULATOR_NOT_RUNNING` | No emulator runs this AVD or has this serial |
| `EMULATOR_SETUP_FAILED` | The emulator is up, but Developer Options could not be turned on |
| `EMULATOR_START_FAILED` | The emulator did not run, or ended early. `details.log` is its output |
| `EMULATOR_STOP_FAILED` | The emulator could not be told to stop, or was still there after the wait |
| `EMULATOR_UNKNOWN_AVD` | The emulator does not run one of this account's AVDs |
| `LEASE_BOOT_UNCONFIRMED` | Android did not answer, or restarted while it was looked at |
| `LEASE_CONFLICTING_RECORDS` | One AVD has several records, or one serial several leases |
| `LEASE_CORRUPT_RECORD` | A record cannot be read. `details.file` names it |
| `LEASE_ENDPOINT_MISMATCH` | The lease was made with another `adb` server |
| `LEASE_EXPIRED` | The lease has expired. `renew` can bring it back |
| `LEASE_HELD` | Someone else has the device. `details.holder` says who |
| `LEASE_LOCK_TIMEOUT` | Another program kept the lease files locked, or kept changing them |
| `LEASE_MAINTENANCE` | New leases are paused |
| `LEASE_MARKER_FAILED` | The emulator could not be marked as leased |
| `LEASE_MARKER_MISMATCH` | The emulator is marked with someone else's lease |
| `LEASE_NO_MATCHING_AVD` | No AVD has this name or fits the options |
| `LEASE_NONE_AVAILABLE` | AVDs fit, but none can be had now. `details.excluded` says why |
| `LEASE_NOT_FOUND` | There is no such lease, or nothing to recover |
| `LEASE_NOT_GONE` | The emulator was still there after the wait. Its record stays |
| `LEASE_NOT_READY` | The lease's emulator is starting, stopping or failed |
| `LEASE_OPTION_REFUSED` | A lease does not allow this emulator option |
| `LEASE_PORT_BUSY` | The emulator port, or every one, is in use |
| `LEASE_REBOOTED` | Android on the emulator restarted, so the lease does not cover it anymore |
| `LEASE_REMOTE_ENDPOINT` | The `adb` server is not on this Mac |
| `LEASE_RESERVED` | Another command is starting, stopping or changing the AVD |
| `LEASE_RUNNING_UNLEASED` | The AVD runs without a lease. `--take-running` takes it over |
| `LEASE_STORE_ERROR` | The lease files cannot be used |
| `LEASE_UNSUPPORTED_PLATFORM` | Leases need a Mac with Apple silicon |
| `LEASE_WRONG_DEVICE` | The lease is for another device |
| `LEASES_NOT_READY` | This `adbuddy` was built without `--release`, or `ADBUDDY_TEST_LEASE_ROOT` is set to something it cannot use. See [the architecture page](architecture.md#parts) |
| `PHONE_NOT_CONNECTED` | No connected phone answers by this name |
| `PHONE_ON_HOLD` | The phone's owner keeps everyone off it |
| `PHONE_UNIDENTIFIED` | It cannot be told which phone this is |

The `adbuddy` that npm installs can also report `BINARY_NOT_INSTALLED` and `NODE_TOO_OLD`; see
[Installing](#installing).
