#!/usr/bin/env bash
# Builds the adbuddy command and adbuddy-media, which draws on images for it, and puts them, with
# their licenses, into an app's Contents directory.
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "$ROOT_DIR/../.." && pwd)"
USAGE="usage: prepare_command_line.sh Contents [arm64|x86_64|universal]"
DESTINATION="${1:?$USAGE}"
VARIANT="${2:-$(uname -m)}"
case "$VARIANT" in
  arm64) TARGETS=(aarch64-apple-darwin) ;;
  x86_64) TARGETS=(x86_64-apple-darwin) ;;
  universal) TARGETS=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  *) echo "$USAGE" >&2; exit 2 ;;
esac
mkdir -p "$DESTINATION"
DESTINATION="$(cd "$DESTINATION" && pwd)"

command -v cargo >/dev/null || PATH="$PATH:$HOME/.cargo/bin"
command -v cargo >/dev/null || {
  echo "error: ADBuddy needs Rust to build. Install it from https://rustup.rs." >&2
  exit 1
}

source "$ROOT_DIR/scripts/local_toolchain.sh"
cd "$REPO_ROOT"
export MACOSX_DEPLOYMENT_TARGET=14.0
# A folder of its own: Cargo would reuse a program that was built for another macOS version.
BUILD_DIRECTORY="$REPO_ROOT/target/mac-app"
unset ADBUDDY_COMMIT
if [[ -z "$(git status --porcelain 2>/dev/null || echo unknown)" ]]; then
  ADBUDDY_COMMIT="$(git rev-parse HEAD)"
  export ADBUDDY_COMMIT
fi
PROGRAMS=()
MEDIA_PROGRAMS=()
MEDIA_PACKAGE="$REPO_ROOT/helpers/mac-media"
for target in "${TARGETS[@]}"; do
  # Always a release build: others refuse to use this Mac's leases.
  cargo build --locked --release --package adbuddy --target "$target" --target-dir "$BUILD_DIRECTORY"
  PROGRAMS+=("$BUILD_DIRECTORY/$target/release/adbuddy")

  architecture="${target%%-*}"
  media_build=(-c release --product adbuddy-media --arch "${architecture/aarch64/arm64}"
    --package-path "$MEDIA_PACKAGE" --scratch-path "$MEDIA_PACKAGE/.build/$architecture")
  adbuddy_swift build "${media_build[@]}"
  MEDIA_PROGRAMS+=("$(adbuddy_swift build "${media_build[@]}" --show-bin-path)/adbuddy-media")
done

mkdir -p "$DESTINATION/Helpers"
/usr/bin/lipo -create "${PROGRAMS[@]}" -output "$DESTINATION/Helpers/adbuddy"
/usr/bin/lipo -create "${MEDIA_PROGRAMS[@]}" -output "$DESTINATION/Helpers/adbuddy-media"
chmod 755 "$DESTINATION/Helpers/adbuddy" "$DESTINATION/Helpers/adbuddy-media"
packaging/app_notices.py "$DESTINATION/Resources/CommandLine"
