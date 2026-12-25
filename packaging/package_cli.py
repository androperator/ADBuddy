#!/usr/bin/env python3
"""Packs built adbuddy programs for a release: npm packages, plain archives and checksums.

Usage: packaging/package_cli.py --binaries DIR --output DIR [--base-url URL | --registry]

--binaries has one folder per Rust target, each holding `adbuddy`. --base-url is where the
packages will be downloaded from: the version's GitHub release unless you name another. With
--registry they are made for an npm registry instead, and SHA256SUMS covers only the archives.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parent.parent
PACKAGING = ROOT / "packaging"
# Rust target: (npm's platform, npm's architecture, how the program file starts)
MACH_O, ELF = b"\xcf\xfa\xed\xfe", b"\x7fELF\x02\x01"
TARGETS = {
    "aarch64-apple-darwin": ("darwin", "arm64", MACH_O, 0x0100000C),
    "x86_64-apple-darwin": ("darwin", "x64", MACH_O, 0x01000007),
    "aarch64-unknown-linux-musl": ("linux", "arm64", ELF, 0xB7),
    "x86_64-unknown-linux-musl": ("linux", "x64", ELF, 0x3E),
}
# npm package of a program: its Rust target. npm installs the right one with `adbuddy`.
PROGRAMS = {f"@androperator/adbuddy-{system}-{arch}": target for target, (system, arch, _, _) in TARGETS.items()}
LICENSE_FILE = re.compile(r"(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)", re.IGNORECASE)


def run(*command, cwd=ROOT):
    return subprocess.run(command, cwd=cwd, check=True, stdout=subprocess.PIPE, text=True).stdout


def cargo_version():
    return re.search(r'^version = "(.+)"$', (ROOT / "Cargo.toml").read_text(), re.MULTILINE)[1]


def tarball_name(package, version):
    return f"{package.removeprefix('@').replace('/', '-')}-{version}.tgz"


def packed_manifest(archive):
    return json.load(archive.extractfile("package/package.json"))


def check_program(path, target):
    """Refuses a missing program, or one built for another system."""
    if not path.is_file():
        raise SystemExit(f"No program for {target}: {path} is missing.")
    check_program_start(path.read_bytes()[:20], target, path)


def check_program_start(start, target, path):
    _, _, magic, machine = TARGETS[target]
    offset, form = (4, "<I") if magic == MACH_O else (18, "<H")
    if not start.startswith(magic) or len(start) < 20 or struct.unpack_from(form, start, offset)[0] != machine:
        raise SystemExit(f"{path} is not a program for {target}.")


def license_texts(name, folder):
    texts = [path.read_text(errors="replace").strip() for path in sorted(folder.iterdir())
             if path.is_file() and LICENSE_FILE.match(path.name)]
    if not texts:
        raise SystemExit(f"{name} has no license file in {folder}.")
    return texts


def cargo_metadata():
    return json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))


def rust_notices_file():
    file = Path(run("rustc", "--print", "sysroot").strip()) / "share/doc/rust/COPYRIGHT-library.html"
    if not file.is_file():
        raise SystemExit(f"Rust's library notices are missing: {file}")
    return file


def notices(metadata, targets=tuple(TARGETS)):
    """The licenses of everything inside the programs, except Rust's own library."""
    linked = set()
    for target in targets:
        linked.update(run("cargo", "tree", "--locked", "-p", "adbuddy", "-e", "normal,no-proc-macro",
                          "--target", target, "--prefix", "none", "--no-dedupe", "--format", "{p}").splitlines())
    linked = {tuple(line.split()[:2]) for line in linked}
    users = {}  # One text is often shared by several crates.
    for package in metadata["packages"]:
        if package["source"] and (package["name"], "v" + package["version"]) in linked:
            name = f"{package['name']} {package['version']} ({package['license']})"
            for text in license_texts(name, Path(package["manifest_path"]).parent):
                users.setdefault(text, []).append(name)
    in_linux = (("musl, in the Linux programs", "musl.txt"),
                ("LLVM libunwind, in the Linux programs", "libunwind.txt"))
    for name, file in in_linux if any("linux" in target for target in targets) else ():
        users.setdefault((PACKAGING / "licenses" / file).read_text().strip(), []).append(name)
    # Rust's own notices name this license but leave out its text.
    unicode = (PACKAGING / "licenses/unicode.txt").read_text().strip()
    users.setdefault(unicode, []).append("Unicode data, in Rust's standard library")
    rule = "=" * 80
    parts = ["adbuddy includes the software below. Rust's standard library is covered by\n"
             "THIRD_PARTY_NOTICES_RUST.html."]
    parts += [f"{rule}\n" + "\n".join(sorted(names)) + f"\n{rule}\n\n{text}" for text, names in users.items()]
    return "\n\n".join(parts) + "\n"


def write_licenses(folder, notices_text, rust_notices):
    shutil.copyfile(ROOT / "LICENSE", folder / "LICENSE")
    (folder / "THIRD_PARTY_NOTICES").write_text(notices_text)
    shutil.copyfile(rust_notices, folder / "THIRD_PARTY_NOTICES_RUST.html")


def write_program(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    destination.chmod(0o755)  # Passing through CI artifacts loses it.


def without_owner(entry):
    entry.uid = entry.gid = 0
    entry.uname = entry.gname = ""
    return entry


def npm_pack(folder, manifest, output):
    """Returns the packed file's name. npm's own report of it differs between versions."""
    (folder / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
    run("npm", "pack", "--silent", "--ignore-scripts", "--pack-destination", output, cwd=folder)
    name = tarball_name(manifest["name"], manifest["version"])
    if not (output / name).is_file():
        raise SystemExit(f"npm pack did not write {name}.")
    return name


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--base-url")
    source.add_argument("--registry", action="store_true")
    options = parser.parse_args()
    programs = {target: options.binaries / target / "adbuddy" for target in TARGETS}
    for target, program in programs.items():
        check_program(program, target)

    metadata = cargo_metadata()
    package = next(p for p in metadata["packages"] if p["name"] == "adbuddy" and not p["source"])
    version, repository = package["version"], package["repository"]
    base_url = (options.base_url or f"{repository}/releases/download/cli-v{version}").rstrip("/")
    rust_notices = rust_notices_file()
    notices_text = notices(metadata)

    if options.output.exists():
        raise SystemExit(f"{options.output} already exists.")
    common = {
        "version": version,
        "license": "Apache-2.0",
        "homepage": f"{repository}#readme",
        "repository": {"type": "git", "url": f"git+{repository}.git"},
    }
    with tempfile.TemporaryDirectory() as temporary:
        work = Path(temporary)
        output = work / "output"
        output.mkdir()
        downloads = {}
        for name, target in PROGRAMS.items():
            program = programs[target]
            system, arch = TARGETS[target][:2]
            folder = work / target
            write_program(program, folder / "bin/adbuddy")
            write_licenses(folder, notices_text, rust_notices)
            (folder / "README.md").write_text(f"The `adbuddy` program for {system} on {arch}. Install `adbuddy`, not this.\n")
            file = npm_pack(folder, {
                "name": name, "description": f"The adbuddy program for {system}-{arch}", **common,
                "os": [system], "cpu": [arch],
            }, output)
            downloads[name] = version if options.registry else f"{base_url}/{file}"

            plain = work / f"adbuddy-{version}-{target}"
            write_program(program, plain / "adbuddy")
            write_licenses(plain, notices_text, rust_notices)
            with tarfile.open(output / f"{plain.name}.tar.gz", "w:gz") as archive:
                archive.add(plain, plain.name, filter=without_owner)

        launcher = work / "adbuddy"
        shutil.copytree(PACKAGING / "npm/adbuddy", launcher)
        shutil.copyfile(ROOT / "LICENSE", launcher / "LICENSE")
        npm_pack(launcher, {
            "name": "adbuddy", "description": package["description"], **common,
            "type": "module",
            "exports": {".": {"types": "./index.d.ts", "default": "./index.js"}, "./package.json": "./package.json"},
            "bin": {"adbuddy": "cli.js"},
            "engines": {"node": "^22.15 || >=23.11"},
            "optionalDependencies": downloads,
        }, output)

        # npm keeps its own checksums, and the GitHub release has only the archives then.
        files = sorted(output.glob("*.tar.gz" if options.registry else "*"))
        sums = "".join(f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n" for file in files)
        (output / "SHA256SUMS").write_text(sums)
        shutil.copytree(output, options.output)  # Only once everything worked.
    sys.stdout.write(sums)


if __name__ == "__main__":
    main()
