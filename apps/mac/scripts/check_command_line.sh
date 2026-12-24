#!/usr/bin/env bash
# Checks the adbuddy command inside a signed app, and runs it where nothing is installed.
set -euo pipefail
export LC_ALL=C # For the order of files.

has_recorder=false
if [[ "${1:-}" == --with-recorder ]]; then
  has_recorder=true
  shift
fi
if [[ $# -lt 2 || ! -d "$1/Contents" ]]; then
  echo "usage: $0 [--with-recorder] path/to/ADBuddy.app arm64|x86_64..." >&2
  exit 2
fi
app="$(cd "$1" && pwd)"
shift
program="$app/Contents/Helpers/adbuddy"
fail() { echo "error: $*" >&2; exit 1; }

expected="$(printf '%s\n' "$@" | sort | xargs)"
check_program() {
  local program="$app/Contents/Helpers/$1" identifier="$2" actual architecture minimum signature
  actual="$(/usr/bin/lipo -archs "$program" | tr ' ' '\n' | sort | xargs)"
  [[ "$actual" == "$expected" ]] || fail "$1 is built for $actual, not for $expected"
  for architecture in $expected; do
    minimum="$(/usr/bin/xcrun vtool -arch "$architecture" -show-build "$program" | awk '$1 == "minos" { print $2 }')"
    [[ "$minimum" == 14.0 ]] || fail "$1 for $architecture needs macOS $minimum, not 14.0"
  done
  signature="$(/usr/bin/codesign --display --verbose=2 "$program" 2>&1)"
  grep -qx "Identifier=$identifier" <<<"$signature" || fail "the identifier of $1 is wrong: $signature"
  grep -q '^CodeDirectory.*runtime' <<<"$signature" || fail "$1 lacks Hardened Runtime"
}
check_program adbuddy com.androperator.adbuddy.command-line
check_program adbuddy-media com.androperator.adbuddy.media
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
  -t)
    case "$*" in
      *screencap*) base64 -D <<<'iVBORw0KGgoAAAANSUhEUgAAACgAAABQCAAAAABO5GgdAAAAJElEQVR42u3KoQEAAAwCIM/3bF9YXIBMehRRFEVRFEVRFMVfcSsTpFswT2WMAAAAAElFTkSuQmCC' ;;
      *version.release*) echo 16 ;;
      *version.sdk*) echo 36 ;;
    esac ;;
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
expect '"name":"take_screenshot"' "$(run mcp <<<'{"jsonrpc":"2.0","id":1,"method":"tools/list"}')"
# The drawing program too, with every image it can make. The device's screen is 40 x 80 pixels.
expect '"framing":{"available":true' "$(run capabilities)"
expect '"mirroring":{"available":'"$has_recorder" "$(run capabilities)"
expect '"frame":"generic"' "$(run screenshot --sdk "$home/an sdk" --folder "$home/shots" \
  --frame --original --label --half-size)"
sizes="$(cd "$home/shots" && /usr/bin/sips -g pixelWidth -g pixelHeight ./*.png | awk '/pixel/ { print $2 }' | xargs)"
[[ "$sizes" == "40 80 80 120 40 60" ]] || fail "the images have the wrong sizes: $sizes"
# And a video of one second. Only a recording asks for that, which needs a device.
base64 -D >"$home/clip.mp4" <<<'AAAAIGZ0eXBpc29tAAACAGlzb21pc28yYXZjMW1wNDEAAAAIZnJlZQAAAu1tZGF0AAACrwYF//+r3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NSByMzIyMiBiMzU2MDVhIC0gSC4yNjQvTVBFRy00IEFWQyBjb2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyNSAtIGh0dHA6Ly93d3cudmlkZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNhYmFjPTEgcmVmPTE2IGRlYmxvY2s9MTowOjAgYW5hbHlzZT0weDM6MHgxMzMgbWU9dW1oIHN1Ym1lPTEwIHBzeT0xIHBzeV9yZD0xLjAwOjAuMDAgbWl4ZWRfcmVmPTEgbWVfcmFuZ2U9MjQgY2hyb21hX21lPTEgdHJlbGxpcz0yIDh4OGRjdD0xIGNxbT0wIGRlYWR6b25lPTIxLDExIGZhc3RfcHNraXA9MSBjaHJvbWFfcXBfb2Zmc2V0PS0yIHRocmVhZHM9MiBsb29rYWhlYWRfdGhyZWFkcz0xIHNsaWNlZF90aHJlYWRzPTAgbnI9MCBkZWNpbWF0ZT0xIGludGVybGFjZWQ9MCBibHVyYXlfY29tcGF0PTAgY29uc3RyYWluZWRfaW50cmE9MCBiZnJhbWVzPTggYl9weXJhbWlkPTIgYl9hZGFwdD0yIGJfYmlhcz0wIGRpcmVjdD0zIHdlaWdodGI9MSBvcGVuX2dvcD0wIHdlaWdodHA9MiBrZXlpbnQ9MjUwIGtleWludF9taW49MiBzY2VuZWN1dD00MCBpbnRyYV9yZWZyZXNoPTAgcmNfbG9va2FoZWFkPTYwIHJjPWNyZiBtYnRyZWU9MSBjcmY9MjMuMCBxY29tcD0wLjYwIHFwbWluPTAgcXBtYXg9NjkgcXBzdGVwPTQgaXBfcmF0aW89MS40MCBhcT0xOjEuMDAAgAAAAB9liIEAAp/+98dPwJ7YLLnUU7qRBTcgyjHdpcEhxeU/AAAAC0GaCC2IJf/+tSzaAAADD21vb3YAAABsbXZoZAAAAAAAAAAAAAAAAAAAA+gAAAPoAAEAAAEAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIAAAJedHJhawAAAFx0a2hkAAAAAwAAAAAAAAAAAAAAAQAAAAAAAAPoAAAAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAQAAAAAAoAAAAUAAAAAAAJGVkdHMAAAAcZWxzdAAAAAAAAAABAAAD6AAAAAAAAQAAAAAB1m1kaWEAAAAgbWRoZAAAAAAAAAAAAAAAAAAAQAAAAEAAVcQAAAAAAC1oZGxyAAAAAAAAAAB2aWRlAAAAAAAAAAAAAAAAVmlkZW9IYW5kbGVyAAAAAYFtaW5mAAAAFHZtaGQAAAABAAAAAAAAAAAAAAAkZGluZgAAABxkcmVmAAAAAAAAAAEAAAAMdXJsIAAAAAEAAAFBc3RibAAAAMFzdHNkAAAAAAAAAAEAAACxYXZjMQAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAoAFAASAAAAEgAAAAAAAAAAQxMYXZjIGxpYngyNjQAAAAAAAAAAAAAAAAAAAAAAAAAABj//wAAADdhdmNDAWQACv/hABpnZAAKrHIETL5fARAAAAMAEAAAAwBA8SJYRgEABmjoQ48si/34+AAAAAAQcGFzcAAAAAEAAAABAAAAFGJ0cnQAAAAAAAAXKAAAAAAAAAAYc3R0cwAAAAAAAAABAAAAAgAAIAAAAAAUc3RzcwAAAAAAAAABAAAAAQAAABxzdHNjAAAAAAAAAAEAAAABAAAAAgAAAAEAAAAcc3RzegAAAAAAAAAAAAAAAgAAAtYAAAAPAAAAFHN0Y28AAAAAAAAAAQAAADAAAAA9dWR0YQAAADVtZXRhAAAAAAAAACFoZGxyAAAAAAAAAABtZGlyYXBwbAAAAAAAAAAAAAAAAAhpbHN0'
drawn="$("$app/Contents/Helpers/adbuddy-media" video "{\"version\":1,\"input\":\"$home/clip.mp4\",
  \"output\":\"$home/framed.mp4\",\"frame\":{},\"label\":\"Android 16\"}" || true)"
expect '"frame":"generic"' "$drawn"
[[ -s "$home/framed.mp4" ]] || fail "the framed video is missing"
/usr/bin/codesign --verify --deep --strict "$app"
echo "The command in $(basename "$app") works ($expected)."
