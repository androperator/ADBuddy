#!/usr/bin/env bash
# Runs the Mac app's script from the repository root.
exec "$(dirname "${BASH_SOURCE[0]}")/../apps/mac/scripts/package_release.sh" "$@"
