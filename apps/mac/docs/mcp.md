# Connect a coding agent

ADBuddy has a Model Context Protocol server, so that agents can list devices, start and stop
emulators, take screenshots and record the screen without driving the app. It is the `adbuddy`
command inside the app. Your MCP client starts it on this Mac, and it opens no network port.

## Set it up

Add this to your MCP client's configuration:

```json
{
  "mcpServers": {
    "adbuddy": {
      "command": "/Applications/ADBuddy.app/Contents/Helpers/adbuddy",
      "args": ["mcp"]
    }
  }
}
```

A local build has it at `<repository>/dist/ADBuddy.app/Contents/Helpers/adbuddy`. If the client
wraps the command in a shell script, the script must not print anything itself.

Versions up to 1.0.3 had a program of its own, `Contents/MacOS/adbuddy-mcp serve`. It is gone:
change the configuration as above. The tools and their arguments are the same.
Two answers differ: `start_emulator` answers when Android is up, not `starting`, and
`stop_emulator` when the emulator is gone, not `stopping`.

## What agents can do

[The command's guide](../../../docs/cli.md#mcp) has the tools, their arguments and errors. In short:

- Captures go to the folder chosen in ADBuddy's settings, with the frames, labels, copies and
  recording quality chosen there. Results name the files. Agents' captures do not
  notify you, touch the clipboard or open Finder.
- A device that somebody else has leased cannot be changed. Screenshots, and recordings without
  taps, still work, because they only look.
- An agent cannot erase an emulator.
- Recordings end when the client closes the server, and are saved. They last at most three
  minutes, and a foldable device can give several clips.
- The app does not have to be open.

## Check a build

Send `initialize`, `notifications/initialized` and `tools/list`, one JSON object per line, then
call `list_devices`. There are seven tools. For screenshots and recordings you need a connected
device or an emulator; for a foldable, look that `clips` has every part in order and that each
one plays.
