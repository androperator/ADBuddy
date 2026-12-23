#!/usr/bin/env node
import { binaryPath } from "./index.js";

const args = process.argv.slice(2);
let path;
try {
  path = binaryPath();
} catch (error) {
  const reply = {
    protocolVersion: 1,
    ok: false,
    error: {
      code: error.code,
      message: error.message,
      hint: "Install adbuddy again without --omit=optional. With npm 12, add --allow-remote=all to install a development build.",
      details: { platform: process.platform, arch: process.arch },
    },
  };
  // As in adbuddy itself, stdout belongs to the image when --stdout is given.
  (args.includes("--stdout") ? console.error : console.log)(JSON.stringify(reply));
  process.exit(1);
}
// Node becomes adbuddy, so signals, streams and the exit code need no forwarding.
process.execve(path, [path, ...args], process.env);
