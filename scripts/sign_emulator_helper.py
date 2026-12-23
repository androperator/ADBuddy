#!/usr/bin/env python3
"""Sign the native lease helper inside a packaged copy of the emulator helper."""
from pathlib import Path
import stat
import subprocess
import sys

HELPER = 'Resources/Emulator/package/helper/darwin-arm64/lease-helper'


def sign_helper(contents, identity):
    helper = contents / HELPER
    if helper.is_symlink() or not helper.is_file():
        raise ValueError(f'Emulator lease helper is missing: {helper}')
    if stat.S_IMODE(helper.stat().st_mode) != 0o755:
        raise ValueError(f'Emulator lease helper must have mode 0755: {helper}')
    architectures = subprocess.run(['/usr/bin/lipo', '-archs', str(helper)], check=True,
                                   capture_output=True, text=True).stdout.split()
    if architectures != ['arm64']:
        raise ValueError(f'Emulator lease helper must be arm64 only, found {architectures}')
    timestamp = '--timestamp=none' if identity == '-' else '--timestamp'
    subprocess.run(['/usr/bin/codesign', '--force', '--options', 'runtime', timestamp,
                    '--sign', identity, str(helper)], check=True)
    subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(helper)], check=True)
    print('Signed the emulator lease helper')


if __name__ == '__main__':
    if len(sys.argv) != 3:
        raise SystemExit('usage: sign_emulator_helper.py <app Contents> <signing identity>')
    sign_helper(Path(sys.argv[1]).resolve(), sys.argv[2])
