#!/usr/bin/env bash
# Checks the adbuddy command inside a signed app, and runs it where nothing is installed.
set -euo pipefail

if [[ $# -lt 2 || ! -d "$1/Contents" ]]; then
  echo "usage: $0 path/to/ADBuddy.app arm64|x86_64..." >&2
  exit 2
fi
app="$(cd "$1" && pwd)"
shift
program="$app/Contents/Helpers/adbuddy"
fail() { echo "error: $*" >&2; exit 1; }

expected="$(printf '%s\n' "$@" | sort | xargs)"
actual="$(/usr/bin/lipo -archs "$program" | tr ' ' '\n' | sort | xargs)"
[[ "$actual" == "$expected" ]] || fail "it is built for $actual, not for $expected"
for architecture in "$@"; do
  minimum="$(/usr/bin/xcrun vtool -arch "$architecture" -show-build "$program" | awk '$1 == "minos" { print $2 }')"
  [[ "$minimum" == 14.0 ]] || fail "$architecture needs macOS $minimum, not 14.0"
done
signature="$(/usr/bin/codesign --display --verbose=2 "$program" 2>&1)"
grep -qx 'Identifier=com.androperator.adbuddy.command-line' <<<"$signature" || fail "its identifier is wrong: $signature"
grep -q '^CodeDirectory.*runtime' <<<"$signature" || fail "it lacks Hardened Runtime"
for license in LICENSE THIRD_PARTY_NOTICES THIRD_PARTY_NOTICES_RUST.html; do
  [[ -s "$app/Contents/Resources/CommandLine/$license" ]] || fail "$license is missing"
done

home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
# A released program uses this Mac's real leases and adb server unless it is told not to.
mkdir -p "$home/leases" "$home/an sdk/platform-tools"
touch "$home/leases/made-for-tests"
cat >"$home/an sdk/platform-tools/adb" <<'ADB'
#!/bin/sh
device='PHONE device model:Pixel_9 transport_id:1'
case "$1" in
  devices) printf 'List of devices attached\n%s\n\n' "$device" ;;
  track-devices) printf '%04x%s\n' $((${#device} + 1)) "$device"; exec sleep 60 ;;
  *) exit 1 ;;
esac
ADB
chmod 755 "$home/an sdk/platform-tools/adb"

run() {
  env -i HOME="$home" ADBUDDY_TEST_LEASE_ROOT="$home/leases" ANDROID_AVD_HOME="$home/avd" \
    ANDROID_ADB_SERVER_PORT=1 "$program" "$@"
}
expect() {
  local wanted="$1" output="$2"
  [[ "$output" == *"$wanted"* ]] || fail "expected $wanted, got: $output"
}
expect '"ok":true' "$(run version)"
expect '"name":"Pixel 9"' "$(run devices --sdk "$home/an sdk")"
watched="$( (sleep 2) | run devices --sdk "$home/an sdk" --watch)"
expect '"name":"Pixel 9"' "$watched"
expect '"ended":"inputClosed"' "$watched"
expect '"ok":false' "$(run guard path || true)"
/usr/bin/codesign --verify --deep --strict "$app"
echo "The command in $(basename "$app") works ($actual)."
