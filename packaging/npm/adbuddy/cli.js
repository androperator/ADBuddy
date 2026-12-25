#!/usr/bin/env node
import { binaryPath } from "./index.js";

const args = process.argv.slice(2);
const { arch, platform } = process;

function fail(code, message, hint, details) {
  const reply = { protocolVersion: 1, ok: false, error: { code, message, hint, details } };
  // As in adbuddy itself, stdout belongs to the image when --stdout is given.
  (args.includes("--stdout") ? console.error : console.log)(JSON.stringify(reply));
  process.exit(1);
}

const isSupported = ["darwin", "linux"].includes(platform) && ["arm64", "x64"].includes(arch);
if (isSupported && !process.execve) {
  fail(
    "NODE_TOO_OLD",
    `adbuddy cannot start with Node ${process.versions.node}.`,
    "Use Node 22.15 or later, but not 23.0 to 23.10. Or run the adbuddy program itself, which needs no Node.",
    { node: process.versions.node },
  );
}
let path;
try {
  path = binaryPath();
} catch (error) {
  const hint = isSupported
    ? "Install adbuddy again without --omit=optional. With npm 12, add --allow-remote=all to install a development build."
    : "adbuddy runs only on macOS and Linux, on arm64 and x64.";
  fail(error.code, error.message, hint, { platform, arch });
}
// Node becomes adbuddy, so signals, streams and the exit code need no forwarding.
process.execve(path, [path, ...args], process.env);
