#!/usr/bin/env python3
"""Writes the licenses of the adbuddy inside the Mac app. Usage: packaging/app_notices.py FOLDER"""
from pathlib import Path
import sys

sys.dont_write_bytecode = True
import package_cli  # noqa: E402

if len(sys.argv) != 2:
    raise SystemExit(__doc__)
folder = Path(sys.argv[1])
folder.mkdir(parents=True, exist_ok=True)
targets = [target for target in package_cli.TARGETS if target.endswith("-apple-darwin")]
text = package_cli.notices(package_cli.cargo_metadata(), targets)
package_cli.write_licenses(folder, text, package_cli.rust_notices_file())
