# adbuddy

Work with Android devices from scripts and coding agents: list phones and emulators, list
AVDs and take screenshots. Every command prints one JSON object.

```sh
npx adbuddy devices
npx adbuddy screenshot --output screen.png
```

It runs on macOS 14 or later and on Linux, and needs Node 22.15 or later. The program itself
is native. npm installs only the one for your computer, and no install scripts run.

A program that calls adbuddy often can skip Node:

```js
import { execFile } from "node:child_process";
import { binaryPath } from "adbuddy";

execFile(binaryPath(), ["devices"], (error, stdout) => console.log(stdout));
```

[Commands, results and error codes](https://github.com/androperator/ADBuddy/blob/main/docs/cli.md)
