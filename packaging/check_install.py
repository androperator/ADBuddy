#!/usr/bin/env python3
"""Installs packed adbuddy files the ways people and other projects will, and runs each.

Usage: packaging/check_install.py SOURCE [--npm VERSION]

SOURCE is one of these. Everything happens in a temporary folder.
- The folder that package_cli.py wrote for a base URL on 127.0.0.1, which is then served there.
- The folder that it wrote with --registry. A small npm registry then runs on this computer.
- The URL of a published GitHub prerelease.
- `npm`, for the version on npm and its GitHub release. Waits until npm shows all packages.
"""
import argparse
import base64
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

from package_cli import PROGRAMS, cargo_version, packed_manifest, tarball_name

RELEASES = "https://github.com/androperator/ADBuddy/releases/download"
REGISTRY = "https://registry.npmjs.org"
SYSTEM = {"Darwin": "darwin", "Linux": "linux"}[platform.system()]
ARCH = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64"}[platform.machine()]
TARGET = {"arm64": "aarch64", "x64": "x86_64"}[ARCH] + {"darwin": "-apple-darwin", "linux": "-unknown-linux-musl"}[SYSTEM]
OTHER = ("--os=linux", "--cpu=x64") if SYSTEM == "darwin" else ("--os=darwin", "--cpu=arm64")
INSTALL = ("--ignore-scripts", "--omit=dev", "--no-audit", "--no-fund")
# npm 12 blocks packages from URLs unless told otherwise. Older versions ignore the option.
FROM_URLS = ("--allow-remote=all",)


def from_registry(url):
    return f"--registry={url}", f"--@androperator:registry={url}"


class Files(http.server.BaseHTTPRequestHandler):
    """Serves the packed files through a redirect, as GitHub does, and what npm asks a registry."""
    folder = None
    version = None
    missing = None

    def do_GET(self):
        path = urllib.parse.unquote(urllib.parse.urlsplit(self.path).path)
        package = path[1:] if path[1:] in ("adbuddy", *PROGRAMS) else None
        name = tarball_name(package, self.version) if package else path.rsplit("/", 1)[-1]
        file = self.folder / name
        if name == self.missing or not file.is_file():
            self.send_error(404)
        elif package:
            self.reply(json.dumps(self.about(package, file)).encode())
        elif not self.path.startswith("/files/"):
            self.send_response(302)
            self.send_header("Location", f"/files/{name}?token=temporary")
            self.send_header("Content-Length", "0")
            self.end_headers()
        else:
            self.reply(file.read_bytes())

    def reply(self, data):
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def about(self, package, file):
        with tarfile.open(file) as archive:
            manifest = packed_manifest(archive)
        address = "http://%s:%s" % self.server.server_address
        manifest["dist"] = {"tarball": f"{address}/{file.name}", "integrity": integrity(file)}
        return {"name": package, "dist-tags": {"latest": self.version}, "versions": {self.version: manifest}}

    def log_message(self, *_):
        pass


def integrity(file):
    """What npm calls a file's contents."""
    return "sha512-" + base64.b64encode(hashlib.sha512(file.read_bytes()).digest()).decode()


@contextlib.contextmanager
def served(folder, version):
    """Serves the folder where its packages expect it. Gives the URL, and whether it is a registry."""
    with tarfile.open(folder / tarball_name("adbuddy", version)) as archive:
        source = next(iter(packed_manifest(archive)["optionalDependencies"].values()))
    registry = source == version
    address = urllib.parse.urlsplit("http://127.0.0.1:0" if registry else source)
    if address.hostname != "127.0.0.1":
        raise SystemExit(f"These packages download from {source}. Pass the release's URL to check it.")
    Files.folder, Files.version = folder, version
    server = http.server.ThreadingHTTPServer(("127.0.0.1", address.port), Files)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}" if registry else source.rsplit("/", 1)[0], registry
    finally:
        server.shutdown()
        server.server_close()


def wait_for_npm(version, tries=60, pause=10):
    """npm can take minutes to show a new version, and leaves out a program it does not see yet."""
    missing = ["adbuddy", *PROGRAMS]
    for attempt in range(tries):
        if attempt:
            time.sleep(pause)
        missing = [package for package in missing if not on_npm(package, version)]
        if not missing:
            return
    raise SystemExit(f"npm still does not show {version} of {', '.join(missing)}.")


def on_npm(package, version):
    # Asks as `npm install` does, because other forms of the answer can be newer or older.
    request = urllib.request.Request(f"{REGISTRY}/{package.replace('/', '%2f')}", headers={
        "Accept": "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*"})
    try:
        with urllib.request.urlopen(request, timeout=30) as reply:
            return version in json.load(reply)["versions"]
    except (OSError, ValueError):  # Not there yet, or a moment's trouble.
        return False


class Check:
    def __init__(self, work, url, version, npm, registry=False, archives=None):
        self.work, self.url, self.version = work, url, version
        self.archives = archives or url
        self.package = version if registry else f"{url}/{tarball_name('adbuddy', version)}"
        self.install = (*(from_registry(url) if registry else FROM_URLS), *INSTALL)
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
        self.run_npm(folder, "install", "--package-lock-only", *OTHER, *self.install)
        lock = json.loads((folder / "package-lock.json").read_text())["packages"]
        for package in PROGRAMS:
            entry = lock[f"node_modules/{package}"]
            if not entry.get("integrity") or not entry["resolved"].startswith(self.url):
                raise SystemExit(f"The lockfile does not pin {package}: {entry}")
        self.run_npm(folder, "ci", *self.install)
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
        self.run_npm(folder, "install", *self.install)
        self.expect_version("dependency of a dependency", folder / "node_modules/adbuddy/cli.js")

    def global_install(self):
        prefix = self.work / "global"
        self.run_npm(self.work, "install", "--global", "--prefix", prefix, f"adbuddy@{self.package}", *self.install)
        self.expect_version("global install", prefix / "bin/adbuddy")

    def missing_program(self):
        """npm reports success when it cannot get an optional package."""
        Files.missing = tarball_name(f"@androperator/adbuddy-{SYSTEM}-{ARCH}", self.version)
        try:
            folder = self.project("missing", {"adbuddy": self.package})
            self.run_npm(folder, "install", *self.install, cache="empty-cache")
        finally:
            Files.missing = None
        done = subprocess.run([folder / "node_modules/.bin/adbuddy", "version"], capture_output=True, text=True)
        if done.returncode != 1 or json.loads(done.stdout)["error"]["code"] != "BINARY_NOT_INSTALLED":
            raise SystemExit(f"missing program: got {done.returncode}: {done.stdout}{done.stderr}")
        print("missing program is reported: ok")

    def plain_archive(self):
        name = f"adbuddy-{self.version}-{TARGET}"
        sums = urllib.request.urlopen(f"{self.archives}/SHA256SUMS").read().decode()
        data = urllib.request.urlopen(f"{self.archives}/{name}.tar.gz").read()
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
    version = cargo_version()
    archives = None
    if options.source == "npm":
        wait_for_npm(version)
        source, archives = contextlib.nullcontext((REGISTRY, True)), f"{RELEASES}/cli-v{version}"
    elif options.source.startswith("https://"):
        source = contextlib.nullcontext((options.source.rstrip("/"), False))
    else:
        source = served(Path(options.source), version)
    with tempfile.TemporaryDirectory() as temporary, source as (url, registry):
        check = Check(Path(temporary).resolve(), url, version, options.npm, registry, archives)
        check.locked_project()
        check.dependency_of_a_package()
        check.global_install()
        check.plain_archive()
        if url.startswith("http://"):  # Served by us.
            check.missing_program()


if __name__ == "__main__":
    main()
