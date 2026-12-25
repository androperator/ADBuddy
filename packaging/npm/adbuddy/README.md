# adbuddy

Work with Android devices from scripts and coding agents: find phones and emulators,
start and stop emulators, install and control apps, and take screenshots. On a Mac with Apple
silicon, agents can also reserve a device for themselves. Commands print JSON.

[Install it](https://github.com/androperator/ADBuddy/blob/main/docs/cli.md#installing), then:

```sh
adbuddy devices
adbuddy screenshot --output screen.png
```

It runs on macOS 14 or later and on Linux. This package needs Node 22.15 or later, but not 23.0
to 23.10. The program itself is native. npm installs only the one for your computer, and no
install scripts run.

A program that calls adbuddy often can skip Node:

```js
import { execFile } from "node:child_process";
import { binaryPath } from "adbuddy";

execFile(binaryPath(), ["devices"], (error, stdout) => console.log(stdout));
```

[Commands, results and error codes](https://github.com/androperator/ADBuddy/blob/main/docs/cli.md)
