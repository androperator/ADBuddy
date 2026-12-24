#!/usr/bin/env bash
# Checks that a built adbuddy runs where nothing it might rely on is installed: with an
# empty environment on macOS, and also in a minimal container on Linux.
set -euo pipefail

if [[ $# -ne 1 || ! -x "$1" ]]; then
  echo "usage: $0 path/to/adbuddy" >&2
  exit 2
fi
program="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT

run() {
  if [[ "$(uname -s)" == Linux ]]; then
    docker run --rm --network none --volume "$program:/adbuddy:ro" debian:12-slim /adbuddy "$@"
  else
    env -i HOME="$home" PATH=/usr/bin:/bin "$program" "$@"
  fi
}

expect() {
  local wanted="$1" output
  shift
  output="$(run "$@" || true)"
  if [[ "$output" != *"$wanted"* ]]; then
    echo "adbuddy $*: expected $wanted, got: $output" >&2
    exit 1
  fi
  echo "adbuddy $*: ok"
}

expect '"ok":true' version
expect '"exists":false' avds
expect '"code":"ADB_NOT_FOUND"' devices
expect '"code":"USAGE"' nope
expect '"code":"ANDROID_SDK_TOOL_MISSING"' emulator profiles
if [[ "$(uname -sm)" == "Darwin arm64" ]]; then
  expect '"leases":{"available":false,"reason":"notBuilt"}' capabilities
  expect '"code":"LEASES_NOT_READY"' lease status
  expect '"code":"LEASES_NOT_READY"' emulator stop Pixel
else
  expect '"leases":{"available":false,"reason":"unsupportedPlatform"}' capabilities
  expect '"code":"LEASE_UNSUPPORTED_PLATFORM"' lease status
  expect '"code":"ADB_NOT_FOUND"' emulator stop Pixel
fi
echo "$(wc -c <"$program" | tr -d ' ') bytes"
