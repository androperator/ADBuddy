#!/usr/bin/env bash
# Package the checksum-verified emulator appearance tweaks; Node remains external.
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESTINATION="${1:?usage: prepare_emulator_tweaks.sh Contents}"
MANIFEST="$ROOT_DIR/bundled-dependencies.json"
manifest_value() {
  /usr/bin/plutil -extract "$1" raw -o - "$MANIFEST"
}
# Copy the verified upstream archive. Public packaging signs a derived copy
# and refreshes its internal and archive checksums before sealing the app.
TWEAKS="$ROOT_DIR/$(manifest_value emulatorTweaks.archive)"
[[ "$(shasum -a 256 "$TWEAKS" | cut -d ' ' -f 1)" == "$(manifest_value emulatorTweaks.sha256)" ]] || {
  echo "Emulator tweaks checksum mismatch: $TWEAKS" >&2; exit 1;
}
mkdir -p "$DESTINATION/Resources/EmulatorTweaks"
cp "$TWEAKS" "$DESTINATION/Resources/EmulatorTweaks/package.tgz"
cp "$MANIFEST" "$DESTINATION/Resources/EmulatorTweaks/bundled-dependencies.json"
cp "$ROOT_DIR/vendor/emulator-tweaks/README.md" "$DESTINATION/Resources/EmulatorTweaks/Provenance.md"

cp "$ROOT_DIR/Resources/EmulatorTweaks/"*.png "$DESTINATION/Resources/EmulatorTweaks/"
