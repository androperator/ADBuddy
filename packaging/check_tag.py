#!/usr/bin/env python3
"""Checks that a tag may start a release, and prints which kind: `kind=development` or `kind=stable`.

Usage: packaging/check_tag.py cli-vVERSION
"""
import re
import sys

from package_cli import cargo_version

NUMBER = "(?:0|[1-9][0-9]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(-dev\.{NUMBER})?")


def release_kind(version):
    form = VERSION.fullmatch(version)
    if not form or version == "0.0.0":  # setup_npm.py uses that one to claim the names.
        raise SystemExit(f"{version} cannot be released. Use a version like 0.1.0 or 0.1.0-dev.1.")
    return "development" if form[1] else "stable"


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    version = cargo_version()
    if sys.argv[1] != f"cli-v{version}":
        raise SystemExit(f"The tag is {sys.argv[1]} but Cargo.toml has version {version}.")
    print(f"kind={release_kind(version)}")


if __name__ == "__main__":
    main()
