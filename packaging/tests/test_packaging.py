#!/usr/bin/env python3
"""Checks the npm launcher, the packing script and the publishing script, without a network."""
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest

sys.dont_write_bytecode = True
PACKAGING = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("package_cli", PACKAGING / "package_cli.py")
package_cli = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package_cli)

SYSTEM = platform.system().lower()
ARCH = "arm64" if platform.machine() in ("arm64", "aarch64") else "x64"


class Temporary(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name).resolve()

    def script(self, path, body):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("#!/bin/sh\n" + body)
        path.chmod(0o755)
        return path


class LauncherTests(Temporary):
    def setUp(self):
        super().setUp()
        shutil.copytree(PACKAGING / "npm/adbuddy", self.folder / "node_modules/adbuddy")
        (self.folder / "node_modules/adbuddy/package.json").write_text('{"type":"module"}')
        self.launcher = self.folder / "node_modules/adbuddy/cli.js"

    def program(self, body, arch=ARCH):
        return self.script(self.folder / f"node_modules/@androperator/adbuddy-{SYSTEM}-{arch}/bin/adbuddy", body)

    def launch(self, *arguments, **options):
        return subprocess.run([self.launcher, *arguments], capture_output=True, text=True, timeout=30, **options)

    def test_passes_arguments_streams_environment_and_exit_code(self):
        self.program('printf "%s|" "$@"; cat; echo "$WORD" >&2; exit 7\n')
        done = self.launch("a b", "", "--c=*", input="typed", env={**os.environ, "WORD": "said"})
        self.assertEqual((done.returncode, done.stdout, done.stderr), (7, "a b||--c=*|typed", "said\n"))

    def test_becomes_the_program_so_signals_reach_it_once(self):
        self.program('trap "echo stopped; exit 3" TERM; echo $$; while :; do sleep 0.05; done\n')
        process = subprocess.Popen([self.launcher], stdout=subprocess.PIPE, text=True)
        self.addCleanup(process.stdout.close)
        self.addCleanup(process.kill)
        self.assertEqual(int(process.stdout.readline()), process.pid)
        process.terminate()
        self.assertEqual(process.stdout.read(), "stopped\n")
        self.assertEqual(process.wait(timeout=30), 3)

    def test_ends_by_the_same_signal_as_the_program(self):
        self.program("kill -KILL $$\n")
        self.assertEqual(self.launch().returncode, -signal.SIGKILL)

    def assert_not_installed(self):
        done = self.launch("devices")
        reply = json.loads(done.stdout)
        self.assertEqual((done.returncode, done.stderr), (1, ""))
        self.assertEqual((reply["protocolVersion"], reply["ok"]), (1, False))
        self.assertEqual(reply["error"]["code"], "BINARY_NOT_INSTALLED")
        self.assertEqual(reply["error"]["details"], {"platform": SYSTEM, "arch": ARCH})

    def test_reports_a_program_that_is_missing_or_cannot_run(self):
        self.assert_not_installed()
        self.program("exit 0\n").chmod(0o644)
        self.assert_not_installed()

    def test_says_when_reinstalling_cannot_help(self):
        # Takes the place of what Node says about itself.
        preload = self.folder / "other.mjs"
        for change, code, words in (
            ('Object.defineProperty(process, "platform", { value: "win32" });', "BINARY_NOT_INSTALLED", "only on macOS"),
            ('Object.defineProperty(process, "platform", { value: "win32" }); process.execve = undefined;',
             "BINARY_NOT_INSTALLED", "only on macOS"),
            ("process.execve = undefined;", "NODE_TOO_OLD", "Use Node 22.15"),
        ):
            preload.write_text(change)
            self.program("echo started\n")
            done = self.launch("devices", env={**os.environ, "NODE_OPTIONS": f"--import={preload.as_uri()}"})
            error = json.loads(done.stdout)["error"]
            self.assertEqual((done.returncode, error["code"]), (1, code))
            self.assertIn(words, error["hint"])
            self.assertNotIn("Install adbuddy again", error["hint"])

    def test_keeps_stdout_for_the_image(self):
        done = self.launch("screenshot", "--stdout")
        self.assertEqual((done.returncode, done.stdout), (1, ""))
        self.assertEqual(json.loads(done.stderr)["error"]["code"], "BINARY_NOT_INSTALLED")

    @unittest.skipUnless(SYSTEM == "darwin", "only a Mac runs both")
    def test_prefers_the_apple_silicon_program(self):
        self.program("echo x64\n", "x64")
        self.assertEqual(self.launch().stdout, "x64\n")
        self.program("echo arm64\n", "arm64")
        self.assertEqual(self.launch().stdout, "arm64\n")


class PackingTests(Temporary):
    def setUp(self):
        super().setUp()
        self.binaries, self.output = self.folder / "binaries", self.folder / "output"
        for target, (_, _, magic, machine) in package_cli.TARGETS.items():
            header = bytearray(magic.ljust(64, b"\0"))
            struct.pack_into(*(("<I", header, 4) if magic == package_cli.MACH_O else ("<H", header, 18)), machine)
            (self.binaries / target).mkdir(parents=True)
            (self.binaries / target / "adbuddy").write_bytes(header)

    def pack(self, *arguments):
        return subprocess.run([PACKAGING / "package_cli.py", "--binaries", self.binaries, "--output", self.output,
                               *arguments], capture_output=True, text=True)

    def manifest(self, archive, name="package/package.json"):
        return json.load(archive.extractfile(name))

    def test_packs_every_system_with_its_license_files(self):
        done = self.pack()
        self.assertEqual(done.returncode, 0, done.stderr)
        with tarfile.open(next(self.output.glob("adbuddy-*-dev.*[0-9].tgz"))) as archive:
            launcher = self.manifest(archive)
            self.assertEqual(archive.getmember("package/cli.js").mode & 0o777, 0o755)
        version = launcher["version"]
        files = {f"adbuddy-{version}.tgz", "SHA256SUMS"}
        downloads = {}
        for target, (system, arch, _, _) in package_cli.TARGETS.items():
            package = f"androperator-adbuddy-{system}-{arch}-{version}.tgz"
            plain = f"adbuddy-{version}-{target}"
            files |= {package, f"{plain}.tar.gz"}
            downloads[f"@androperator/adbuddy-{system}-{arch}"] = \
                f"https://github.com/androperator/ADBuddy/releases/download/cli-v{version}/{package}"
            for file, top, program in ((package, "package", "bin/adbuddy"), (f"{plain}.tar.gz", plain, "adbuddy")):
                with tarfile.open(self.output / file) as archive:
                    self.assertEqual(archive.getmember(f"{top}/{program}").mode & 0o777, 0o755)
                    self.assertEqual(archive.extractfile(f"{top}/{program}").read(),
                                     (self.binaries / target / "adbuddy").read_bytes())
                    notices = archive.extractfile(f"{top}/THIRD_PARTY_NOTICES").read().decode()
                    for name in ("clap ", "serde_json ", "libc ", "musl, ", "LLVM libunwind, ", "Unicode data, "):
                        self.assertIn("\n" + name, notices)
                    self.assertIn("UNICODE LICENSE V3", notices)
                    self.assertNotIn("\nserde_derive ", notices)  # Runs while building; nothing of it ships.
                    archive.getmember(f"{top}/THIRD_PARTY_NOTICES_RUST.html")
                    archive.getmember(f"{top}/LICENSE")
                    if top == "package":
                        manifest = self.manifest(archive)
                        self.assertEqual((manifest["os"], manifest["cpu"]), ([system], [arch]))
        self.assertEqual({file.name for file in self.output.iterdir()}, files)
        self.assertEqual(launcher["optionalDependencies"], downloads)
        self.assertEqual(launcher["engines"], {"node": "^22.15 || >=23.11"})  # They have process.execve.
        self.assertNotIn("scripts", launcher)
        subprocess.run(["shasum", "-a", "256", "-c", "SHA256SUMS"], cwd=self.output, check=True, capture_output=True)

    def test_refuses_a_missing_program(self):
        (self.binaries / "x86_64-unknown-linux-musl/adbuddy").unlink()
        self.assertIn("No program for x86_64-unknown-linux-musl", self.pack().stderr)
        self.assertFalse(self.output.exists())

    def test_refuses_programs_in_each_others_place(self):
        targets = list(package_cli.TARGETS)
        for target, other in zip(targets, targets[1:] + targets[:1]):
            with self.subTest(target=target), self.assertRaisesRegex(SystemExit, f"not a program for {target}"):
                package_cli.check_program(self.binaries / other / "adbuddy", target)

    def test_refuses_software_without_a_license_file(self):
        (self.folder / "README.md").write_text("none")
        with self.assertRaisesRegex(SystemExit, "thing 1.0 has no license file"):
            package_cli.license_texts("thing 1.0", self.folder)


class PublishingTests(Temporary):
    def publish(self, release, tag="cli-v0.1.0-dev.1"):
        """Runs the script with a stand-in for gh, and returns its exit code and gh's commands."""
        files, log = self.folder / "files", self.folder / "log"
        files.mkdir()
        for name in ("adbuddy-0.1.0-dev.1.tgz", "SHA256SUMS"):
            (files / name).touch()
        self.script(self.folder / "bin/gh", f'echo "$1 $2 $*" >> "{log}"\n[ "$2" != view ] || {{ {release}; }}\n')
        environment = {**os.environ, "PATH": f"{self.folder}/bin:{os.environ['PATH']}"}
        done = subprocess.run([PACKAGING / "publish_prerelease.sh", tag, files], env=environment,
                              capture_output=True, text=True)
        commands = log.read_text().splitlines() if log.exists() else []
        return done.returncode, [line for line in commands if line.startswith("release ")]

    def verbs(self, commands):
        return [command.split()[1] for command in commands]

    def test_uploads_a_draft_before_publishing_it(self):
        code, commands = self.publish('echo "release not found" >&2; exit 1')
        self.assertEqual((code, self.verbs(commands)), (0, ["view", "create", "edit"]))
        for option in ("--draft ", "--prerelease", "--latest=false", "--verify-tag", "/SHA256SUMS", "/adbuddy-0.1.0-dev.1.tgz"):
            self.assertIn(option, commands[1])
        for option in ("--draft=false", "--prerelease", "--latest=false"):
            self.assertIn(option, commands[2])

    def test_replaces_an_unfinished_draft(self):
        code, commands = self.publish("echo true")
        self.assertEqual((code, self.verbs(commands)), (0, ["view", "delete", "create", "edit"]))
        self.assertNotIn("--cleanup-tag", commands[1])

    def test_leaves_a_published_release_alone(self):
        code, commands = self.publish("echo false")
        self.assertEqual((code, self.verbs(commands)), (0, ["view"]))

    def test_stops_when_github_cannot_answer(self):
        code, commands = self.publish('echo "error connecting to api.github.com" >&2; exit 1')
        self.assertEqual((code, self.verbs(commands)), (1, ["view"]))

    def test_refuses_files_of_another_version(self):
        self.assertEqual(self.publish("echo true", tag="cli-v0.1.0-dev.2"), (1, []))


if __name__ == "__main__":
    unittest.main()
