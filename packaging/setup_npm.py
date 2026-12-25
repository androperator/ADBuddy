#!/usr/bin/env python3
"""Prepares npm for the first release. For an owner of the packages, once, after `npm login`.

Usage: packaging/setup_npm.py [--dry-run]

npm lets a workflow publish only packages that exist. So this publishes an empty version 0.0.0
of each missing package, then lets the release workflow publish it. It shows what it will do and
asks first. --dry-run only shows it, and needs no login. Safe to run again.

npm forgets a workflow that has not published within 2 days, so run this just before the release.
"""
import argparse
import json
import os
from pathlib import Path
import pty
import re
import subprocess
import sys
import tempfile
import time

from publish_npm import PACKAGES, npm_view, use_npm_registry

REPOSITORY = "androperator/ADBuddy"  # npm compares capitals too.
WORKFLOW = "cli-release.yml"


def check_npm():
    version = subprocess.run(["npm", "--version"], check=True, capture_output=True, text=True).stdout.strip()
    if tuple(map(int, version.split("-")[0].split("."))) < (11, 15, 0):
        raise SystemExit(f"This needs npm 11.15 or later, not {version}.")
    if not sys.stdin.isatty():
        raise SystemExit("Run this in a terminal: npm asks for your second factor.")
    if subprocess.run(["npm", "whoami"]).returncode != 0:
        raise SystemExit("Run `npm login` first.")


def shown(*command):
    """Runs a command that may ask something, and returns what it printed. npm asks only if its
    output is a terminal."""
    ours, its = pty.openpty()
    with subprocess.Popen(command, stdout=its) as process:
        os.close(its)
        printed = b""
        while True:
            try:
                data = os.read(ours, 4096)
            except OSError:  # How Linux says that it ended.
                break
            if not data:
                break
            printed += data
            sys.stdout.buffer.write(data)
            sys.stdout.flush()
        os.close(ours)
    if process.returncode != 0:
        raise SystemExit(f"{' '.join(command)} failed.")
    return printed.decode(errors="replace")


def is_set_up(package):
    """Whether our workflow may publish the package. Stops if something else may."""
    printed = shown("npm", "trust", "list", package, "--color=false")
    found = dict(re.findall(r"^(\w+): (.*?)\r?$", printed, re.MULTILINE))
    if "id" not in found and "No trust configurations found" in printed:
        return False
    permissions = found.get("permissions", "").split(", ")
    if (found.get("type"), found.get("repository"), found.get("file")) != ("github", REPOSITORY, WORKFLOW) \
            or "publish" not in permissions or "environment" in found or printed.count("id: ") != 1:
        raise SystemExit(f"{package} is set up in another way. Look at it on npmjs.com, or remove it with\n"
                         f"npm trust revoke {package} --id ID")
    print(f"{package} is already set up. If that was over 2 days ago and nothing was published since, it no\n"
          f"longer works: run npm trust revoke {package} --id {found['id']}, then this again.")
    return True


def publish_placeholder(package):
    with tempfile.TemporaryDirectory() as folder:
        Path(folder, "package.json").write_text(json.dumps({
            "name": package, "version": "0.0.0", "license": "Apache-2.0",
            "description": "Holds the name until the first release of adbuddy",
            "repository": {"type": "git", "url": f"git+https://github.com/{REPOSITORY}.git"},
        }))
        Path(folder, "README.md").write_text(
            f"Nothing is in this version yet. See https://github.com/{REPOSITORY}.\n")
        subprocess.run(["npm", "publish", folder, "--access", "public"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dry-run", action="store_true")
    dry_run = parser.parse_args().dry_run
    use_npm_registry()
    if not dry_run:
        check_npm()
    missing = [package for package in PACKAGES if npm_view(package, "version") is None]
    # Only an owner can ask who may publish.
    waiting = [package for package in PACKAGES if package in missing or dry_run or not is_set_up(package)]
    if not waiting:
        print("Nothing to do.")
        return
    print("This will:")
    for package in missing:
        print(f"- publish an empty {package} 0.0.0")
    for package in waiting:
        unless = "" if package in missing or not dry_run else ", unless it already may"
        print(f"- let {WORKFLOW} in {REPOSITORY} publish {package}{unless}")
    if dry_run:
        return
    if input("Type yes to go on: ").strip() != "yes":
        raise SystemExit("Nothing was changed.")
    for package in missing:
        publish_placeholder(package)
    for package in waiting:
        subprocess.run(["npm", "trust", "github", package, "--file", WORKFLOW, "--repo", REPOSITORY,
                        "--allow-publish", "--yes"], check=True)
        time.sleep(2)  # npm asks for this, so that it does not refuse the next one.
    print("Done. Publish the release within 2 days.")


if __name__ == "__main__":
    main()
