#!/usr/bin/env python3
"""Publishes the five packed npm packages, the one that people install last.

Usage: packaging/publish_npm.py FOLDER [--dry-run]

FOLDER is what package_cli.py --registry wrote. Everything is checked before anything is
published. Safe to run again: a package that npm already has is skipped if it is the same file,
and stops everything if it is not. --dry-run checks the files and practices, whatever npm has.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tarfile

from check_install import REGISTRY, integrity
from check_tag import release_kind
from package_cli import PROGRAMS, cargo_version, check_program_start, packed_manifest, tarball_name

PACKAGES = (*PROGRAMS, "adbuddy")  # In the order of publishing.


def use_npm_registry():
    """Makes every npm started from here use npm's own registry, whatever this computer's settings say."""
    registry = f"{REGISTRY}/"  # As npm writes it. `npm trust` warns about any other spelling.
    os.environ.update({"npm_config_registry": registry, "npm_config_@androperator:registry": registry})


def npm_view(package, field):
    """What npm says about a package, or None if it has no such package or version."""
    done = subprocess.run(["npm", "view", package, field, "--json"], capture_output=True, text=True)
    try:
        reply = json.loads(done.stdout)
    except ValueError:
        reply = None
    if done.returncode == 0 and reply:
        return reply[0] if isinstance(reply, list) else reply  # npm 12 gives a list.
    if done.returncode != 0 and isinstance(reply, dict) and reply.get("error", {}).get("code") == "E404":
        return None
    raise SystemExit(f"npm did not say whether it has {package}:\n{done.stdout}{done.stderr}")


def check_package(file, package, version):
    """Refuses a file that is not this package, complete and made for the registry."""
    def require(holds, what):
        if not holds:
            raise SystemExit(f"{file} {what}.")

    require(file.is_file(), "is missing")
    target = PROGRAMS.get(package)
    try:
        with tarfile.open(file) as archive:
            contents = {entry.name: entry for entry in archive.getmembers()}  # Reads all of it.
            manifest = packed_manifest(archive)
            program = contents.get("package/bin/adbuddy" if target else "package/cli.js")
            require(program and program.mode & 0o111, "has no program that can run")
            start = archive.extractfile(program).read(20)
    except (tarfile.TarError, OSError, EOFError, KeyError, ValueError) as error:
        raise SystemExit(f"{file} cannot be read: {error}")
    require((manifest.get("name"), manifest.get("version")) == (package, version), f"is not {package} {version}")
    if target:
        check_program_start(start, target, file)
    else:
        require(manifest.get("optionalDependencies") == dict.fromkeys(PROGRAMS, version),
                f"does not install version {version} of the programs from npm")


def still_to_publish(files):
    """Those that npm does not have. Stops if one of them cannot be published."""
    missing = []
    for package, file in files.items():
        name = f"{package}@{cargo_version()}"
        published = npm_view(name, "dist.integrity")
        if published is None:
            if npm_view(package, "version") is None:
                raise SystemExit(f"{package} is not on npm yet. Run packaging/setup_npm.py first.")
            missing.append(package)
        elif published == integrity(file):
            print(f"{name} is already published.")
        else:
            raise SystemExit(f"npm has another {name}. Publish a new version instead.")
    return missing


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--dry-run", action="store_true")
    options = parser.parse_args()
    use_npm_registry()
    version = cargo_version()
    if not options.dry_run and release_kind(version) != "stable":
        raise SystemExit(f"{version} is a development version. Only stable versions go to npm.")
    files = {package: options.folder.resolve() / tarball_name(package, version) for package in PACKAGES}
    for package, file in files.items():
        check_package(file, package, version)
    # Even in practice npm refuses a version that it already has, except with --force.
    practice = ("--dry-run", "--force") if options.dry_run else ()
    for package in files if options.dry_run else still_to_publish(files):
        subprocess.run(["npm", "publish", files[package], "--access", "public", *practice], check=True)


if __name__ == "__main__":
    main()
