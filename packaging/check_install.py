#!/usr/bin/env python3
"""Installs packed adbuddy files the ways people and other projects will, and runs each.

Usage: packaging/check_install.py SOURCE [--npm VERSION]

SOURCE is the folder package_cli.py wrote for a base URL on 127.0.0.1, which is then served
from there, or the URL of a published release. Everything happens in a temporary folder.
"""
import argparse
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tarfile
import tempfile
import threading
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
SYSTEM = {"Darwin": "darwin", "Linux": "linux"}[platform.system()]
ARCH = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64"}[platform.machine()]
TARGET = {"arm64": "aarch64", "x64": "x86_64"}[ARCH] + {"darwin": "-apple-darwin", "linux": "-unknown-linux-musl"}[SYSTEM]
OTHER = ("--os=linux", "--cpu=x64") if SYSTEM == "darwin" else ("--os=darwin", "--cpu=arm64")
# npm 12 blocks packages from URLs unless told otherwise. Older versions ignore the option.
INSTALL = ("--allow-remote=all", "--ignore-scripts", "--omit=dev", "--no-audit", "--no-fund")


class Files(http.server.BaseHTTPRequestHandler):
    """Serves the packed files through a redirect, as GitHub does."""
    folder = None
    missing = None

    def do_GET(self):
        name = urllib.parse.urlsplit(self.path).path.rsplit("/", 1)[-1]
        file = self.folder / name
        if name == self.missing or not file.is_file():
            self.send_error(404)
        elif not self.path.startswith("/files/"):
            self.send_response(302)
            self.send_header("Location", f"/files/{name}?token=temporary")
            self.send_header("Content-Length", "0")
            self.end_headers()
        else:
            data = file.read_bytes()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    def log_message(self, *_):
        pass


@contextlib.contextmanager
def served(folder, version):
    """The base URL the packages were made for, with the folder served there."""
    with tarfile.open(folder / f"adbuddy-{version}.tgz") as archive:
        manifest = json.load(archive.extractfile("package/package.json"))
    url = next(iter(manifest["optionalDependencies"].values())).rsplit("/", 1)[0]
    address = urllib.parse.urlsplit(url)
    if address.hostname != "127.0.0.1":
        raise SystemExit(f"These packages download from {url}. Pass that URL to check a published release.")
    Files.folder = folder
    server = http.server.ThreadingHTTPServer(("127.0.0.1", address.port), Files)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield url
    finally:
        server.shutdown()


class Check:
    def __init__(self, work, url, version, npm):
        self.work, self.url, self.version = work, url, version
        self.package = f"{url}/adbuddy-{version}.tgz"
        self.npm = ["npx", "--yes", f"npm@{npm}"] if npm else ["npm"]
        self.environment = {**os.environ, "npm_config_update_notifier": "false"}
        # Set if this runs inside `npx --package`, and then npx would not run npm.
        self.environment.pop("npm_config_package", None)

    def run_npm(self, folder, *arguments, cache="cache"):
        done = subprocess.run([*self.npm, *arguments, "--cache", self.work / cache], cwd=folder,
                              env=self.environment, capture_output=True, text=True)
        if done.returncode != 0:
            raise SystemExit(f"npm {' '.join(map(str, arguments))} failed:\n{done.stderr}")

    def project(self, name, dependencies):
        folder = self.work / name
        folder.mkdir()
        (folder / "package.json").write_text(json.dumps(
            {"name": name, "version": "1.0.0", "private": True, "dependencies": dependencies}))
        return folder

    def expect_version(self, how, *command):
        done = subprocess.run([*command, "version"], capture_output=True, text=True, timeout=60)
        reply = json.loads(done.stdout) if done.stdout else {}
        if done.returncode != 0 or reply.get("data", {}).get("version") != self.version:
            raise SystemExit(f"{how}: adbuddy version gave {done.returncode}: {done.stdout}{done.stderr}")
        print(f"{how}: ok")

    def locked_project(self):
        """A lockfile made for another system must install the right program here."""
        folder = self.project("locked", {"adbuddy": self.package})
        self.run_npm(folder, "install", "--package-lock-only", *OTHER, *INSTALL)
        lock = json.loads((folder / "package-lock.json").read_text())["packages"]
        for system in ("darwin", "linux"):
            for arch in ("arm64", "x64"):
                entry = lock[f"node_modules/@androperator/adbuddy-{system}-{arch}"]
                if not entry.get("integrity") or not entry["resolved"].startswith(self.url):
                    raise SystemExit(f"The lockfile does not pin {system}-{arch}: {entry}")
        self.run_npm(folder, "ci", *INSTALL)
        self.expect_only_this_system(folder)
        self.expect_version("npm ci with another system's lockfile", folder / "node_modules/.bin/adbuddy")
        program = subprocess.run(["node", "--input-type=module", "--eval",
                                  'import { binaryPath } from "adbuddy"; process.stdout.write(binaryPath())'],
                                 cwd=folder, check=True, capture_output=True, text=True).stdout
        self.expect_version("binaryPath()", program)

    def expect_only_this_system(self, folder):
        installed = [path.name for path in (folder / "node_modules/@androperator").iterdir()]
        if installed != [f"adbuddy-{SYSTEM}-{ARCH}"]:
            raise SystemExit(f"Expected only the {SYSTEM}-{ARCH} program, found {installed}")

    def dependency_of_a_package(self):
        library = self.project("library", {"adbuddy": self.package})
        self.run_npm(library, "pack", "--silent")
        folder = self.project("application", {"library": f"file:{library}/library-1.0.0.tgz"})
        self.run_npm(folder, "install", *INSTALL)
        self.expect_version("dependency of a dependency", folder / "node_modules/adbuddy/cli.js")

    def global_install(self):
        prefix = self.work / "global"
        self.run_npm(self.work, "install", "--global", "--prefix", prefix, self.package, *INSTALL)
        self.expect_version("global install", prefix / "bin/adbuddy")

    def missing_program(self):
        """npm reports success when an optional package cannot be downloaded."""
        Files.missing = f"androperator-adbuddy-{SYSTEM}-{ARCH}-{self.version}.tgz"
        try:
            folder = self.project("missing", {"adbuddy": self.package})
            self.run_npm(folder, "install", *INSTALL, cache="empty-cache")
        finally:
            Files.missing = None
        done = subprocess.run([folder / "node_modules/.bin/adbuddy", "version"], capture_output=True, text=True)
        if done.returncode != 1 or json.loads(done.stdout)["error"]["code"] != "BINARY_NOT_INSTALLED":
            raise SystemExit(f"missing program: got {done.returncode}: {done.stdout}{done.stderr}")
        print("missing program is reported: ok")

    def plain_archive(self):
        name = f"adbuddy-{self.version}-{TARGET}"
        sums = urllib.request.urlopen(f"{self.url}/SHA256SUMS").read().decode()
        data = urllib.request.urlopen(f"{self.url}/{name}.tar.gz").read()
        if f"{hashlib.sha256(data).hexdigest()}  {name}.tar.gz\n" not in sums:
            raise SystemExit(f"{name}.tar.gz does not match SHA256SUMS")
        (self.work / "plain.tar.gz").write_bytes(data)
        subprocess.run(["tar", "-xzf", "plain.tar.gz"], cwd=self.work, check=True)
        self.expect_version("plain archive", self.work / name / "adbuddy")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source")
    parser.add_argument("--npm", metavar="VERSION", help="use this npm instead of the installed one")
    options = parser.parse_args()
    version = re.search(r'^version = "(.+)"$', (ROOT / "Cargo.toml").read_text(), re.MULTILINE)[1]
    published = options.source.startswith("https://")
    with tempfile.TemporaryDirectory() as temporary, \
            contextlib.nullcontext(options.source.rstrip("/")) if published \
            else served(Path(options.source), version) as url:
        check = Check(Path(temporary).resolve(), url, version, options.npm)
        check.locked_project()
        check.dependency_of_a_package()
        check.global_install()
        check.plain_archive()
        if not published:
            check.missing_program()


if __name__ == "__main__":
    main()
