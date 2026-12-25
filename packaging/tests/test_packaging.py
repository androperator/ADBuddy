#!/usr/bin/env python3
"""Checks the npm launcher and the packing, publishing and setup scripts, without a network."""
import io
import json
import os
from pathlib import Path
import platform
import pty
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
PACKAGING = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PACKAGING))
import check_install  # noqa: E402
import check_tag  # noqa: E402
import package_cli  # noqa: E402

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


def program_start(target):
    """As much of a program as check_program looks at."""
    _, _, magic, machine = package_cli.TARGETS[target]
    header = bytearray(magic.ljust(64, b"\0"))
    struct.pack_into(*(("<I", header, 4) if magic == package_cli.MACH_O else ("<H", header, 18)), machine)
    return bytes(header)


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
        for target in package_cli.TARGETS:
            (self.binaries / target).mkdir(parents=True)
            (self.binaries / target / "adbuddy").write_bytes(program_start(target))

    def pack(self, *arguments):
        return subprocess.run([PACKAGING / "package_cli.py", "--binaries", self.binaries, "--output", self.output,
                               *arguments], capture_output=True, text=True)

    def manifest(self, archive, name="package/package.json"):
        return json.load(archive.extractfile(name))

    def test_packs_every_system_with_its_license_files(self):
        done = self.pack()
        self.assertEqual(done.returncode, 0, done.stderr)
        with tarfile.open(self.output / f"adbuddy-{package_cli.cargo_version()}.tgz") as archive:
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

    def test_names_exact_versions_for_a_registry(self):
        done = self.pack("--registry")
        self.assertEqual(done.returncode, 0, done.stderr)
        version = package_cli.cargo_version()
        with tarfile.open(self.output / f"adbuddy-{version}.tgz") as archive:
            self.assertEqual(self.manifest(archive)["optionalDependencies"], {
                f"@androperator/adbuddy-{system}-{arch}": version
                for system in ("darwin", "linux") for arch in ("arm64", "x64")})
        # The GitHub release does not have the packages then.
        sums = (self.output / "SHA256SUMS").read_text()
        self.assertEqual((sums.count(".tar.gz\n"), sums.count("\n")), (4, 4))

    def test_refuses_a_registry_with_a_base_url(self):
        done = self.pack("--registry", "--base-url", "http://127.0.0.1:1")
        self.assertIn("not allowed with", done.stderr)
        self.assertFalse(self.output.exists())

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


class GitHubTests(Temporary):
    def publish(self, release, tag="cli-v0.1.0-dev.1"):
        """Runs the script with a stand-in for gh, and returns its exit code and gh's commands."""
        files, log = self.folder / "files", self.folder / "log"
        files.mkdir()
        for name in ("adbuddy-0.1.0-dev.1.tgz", "adbuddy-0.1.0.tgz", "adbuddy-x.tar.gz", "SHA256SUMS"):
            (files / name).touch()
        self.script(self.folder / "bin/gh", f'echo "$1 $2 $*" >> "{log}"\n[ "$2" != view ] || {{ {release}; }}\n')
        environment = {**os.environ, "PATH": f"{self.folder}/bin:{os.environ['PATH']}"}
        done = subprocess.run([PACKAGING / "publish_github.sh", tag, files], env=environment,
                              capture_output=True, text=True)
        commands = log.read_text().splitlines() if log.exists() else []
        return done.returncode, [line for line in commands if line.startswith("release ")]

    def verbs(self, commands):
        return [command.split()[1] for command in commands]

    def test_uploads_a_draft_before_publishing_it(self):
        code, commands = self.publish('echo "release not found" >&2; exit 1')
        self.assertEqual((code, self.verbs(commands)), (0, ["view", "create", "edit"]))
        for option in ("--draft ", "--prerelease=true", "--latest=false", "--verify-tag", "/SHA256SUMS", "/adbuddy-0.1.0-dev.1.tgz"):
            self.assertIn(option, commands[1])
        for option in ("--draft=false", "--prerelease=true", "--latest=false"):
            self.assertIn(option, commands[2])

    def test_a_release_has_only_the_archives_and_is_not_the_latest(self):
        code, commands = self.publish('echo "release not found" >&2; exit 1', tag="cli-v0.1.0")
        self.assertEqual((code, self.verbs(commands)), (0, ["view", "create", "edit"]))
        self.assertNotIn(".tgz", commands[1])
        for option in ("/adbuddy-x.tar.gz", "/SHA256SUMS", "--draft ", "--verify-tag"):
            self.assertIn(option, commands[1])
        for command in commands[1:]:
            self.assertIn("--prerelease=false --latest=false", command)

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


class TagTests(unittest.TestCase):
    def test_knows_the_two_kinds_of_release(self):
        for version, kind in (("0.1.0", "stable"), ("10.20.30", "stable"),
                              ("0.1.0-dev.0", "development"), ("1.2.3-dev.12", "development")):
            self.assertEqual(check_tag.release_kind(version), kind)

    def test_refuses_every_other_form(self):
        for version in ("", "0.0.0", "1", "1.2", "1.2.3.4", "v1.2.3", "01.2.3", "1.2.3-", "1.2.3-dev", "1.2.3-dev.",
                        "1.2.3-dev.01", "1.2.3-dev.1.2", "1.2.3-rc.1", "1.2.3-dev.1+a", "1.2.3+a", "1.2.3\n",
                        " 1.2.3", "1.2.\u0663"):
            with self.subTest(version=version), self.assertRaisesRegex(SystemExit, "cannot be released"):
                check_tag.release_kind(version)

    def test_refuses_the_tag_of_another_version(self):
        for tag in (package_cli.cargo_version(), "cli-v9.9.9", "cli-v"):
            done = subprocess.run([PACKAGING / "check_tag.py", tag], capture_output=True, text=True)
            self.assertEqual((done.returncode, done.stdout), (1, ""))
            self.assertIn("Cargo.toml has version", done.stderr)


class WaitingForNpmTests(unittest.TestCase):
    def wait(self, answers):
        with mock.patch.object(check_install, "on_npm", side_effect=answers) as asked, \
                mock.patch.object(check_install.time, "sleep"):
            check_install.wait_for_npm("0.1.0", tries=2)
        return [call.args[0] for call in asked.call_args_list]

    def test_waits_for_every_package(self):
        asked = self.wait([True, True, False, True, True, True])
        self.assertEqual((len(set(asked[:5])), asked[5:]), (5, asked[2:3]))

    def test_gives_up_and_names_what_is_missing(self):
        with self.assertRaisesRegex(SystemExit, "0.1.0 of adbuddy, @androperator/adbuddy-darwin-arm64.$"):
            self.wait([False, False, True, True, True, False, False])


# Stands in for npm. Keeps what is published, and who may publish it, in a file.
NPM = """#!%s
import base64, hashlib, json, os, pathlib, sys, tarfile
state = pathlib.Path(__file__).with_name("npm.json")
npm = json.loads(state.read_text())
words = sys.argv[1:]
if any(os.environ.get(f"npm_config_{of}registry") != "https://registry.npmjs.org/" for of in ("", "@androperator:")):
    sys.exit("npm error: another registry")
def fail(code):
    if "--json" in words:
        print(json.dumps({"error": {"code": code}}))
    sys.exit(f"npm error code {code}")
if words[0] not in ("view", "--version", "whoami"):
    npm["log"].append(words)
if words[0] == npm.get("fails") or npm.get("fails") in words[1:]:
    state.write_text(json.dumps(npm))
    fail("E500")
if words == ["--version"]:
    print(npm.get("version", "11.21.3"))
elif words == ["whoami"]:
    print("owner")
elif words[0] == "view":
    at = words[1].rfind("@")
    name, version = (words[1][:at], words[1][at + 1:]) if at > 0 else (words[1], None)
    versions = npm["packages"].get(name, {})
    if not versions or version and version not in versions:
        fail("E404")
    print(json.dumps(versions[version] if version else list(versions)[-1]))
elif words[0] == "publish":
    path = pathlib.Path(words[1])
    if path.is_dir():
        manifest, sum = json.loads((path / "package.json").read_text()), "placeholder"
    else:
        with tarfile.open(path) as archive:
            manifest = json.load(archive.extractfile("package/package.json"))
        sum = "sha512-" + base64.b64encode(hashlib.sha512(path.read_bytes()).digest()).decode()
    words[1] = manifest["name"]
    if "--dry-run" not in words:
        npm["packages"].setdefault(manifest["name"], {})[manifest["version"]] = sum
elif words[:2] == ["trust", "list"]:
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        fail("EOTP")
    print(npm["trust"].get(words[2]) or f"No trust configurations found for package ({words[2]})")
elif words[:2] == ["trust", "github"]:
    if words[2] not in npm["packages"] or words[2] in npm["trust"]:
        fail("E409")
    file, repository = words[words.index("--file") + 1], words[words.index("--repo") + 1]
    npm["trust"][words[2]] = f"\\ntype: github\\nid: 1\\nfile: {file}\\nrepository: {repository}\\npermissions: publish\\n"
else:
    sys.exit("npm error: not expected")
state.write_text(json.dumps(npm))
""" % sys.executable
PROGRAMS = [f"@androperator/adbuddy-{system}-{arch}" for system in ("darwin", "linux") for arch in ("arm64", "x64")]
PACKAGES = [*PROGRAMS, "adbuddy"]


class NpmTests(Temporary):
    """Runs the scripts for version 0.1.0 with a stand-in for npm."""

    def setUp(self):
        super().setUp()
        shutil.copytree(PACKAGING, self.folder / "packaging", ignore=shutil.ignore_patterns("tests", "__pycache__"))
        self.set_version("0.1.0")
        self.state = self.folder / "bin/npm.json"
        self.state.parent.mkdir()
        (self.folder / "bin/npm").write_text(NPM)
        (self.folder / "bin/npm").chmod(0o755)
        self.npm(packages={}, trust={}, log=[])

    def set_version(self, version):
        (self.folder / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')

    def npm(self, **changes):
        """Changes what npm has, and returns it."""
        npm = {**(json.loads(self.state.read_text()) if self.state.exists() else {}), **changes}
        self.state.write_text(json.dumps(npm))
        return npm

    def run_script(self, name, *arguments, **options):
        elsewhere = "http://127.0.0.1:9"  # A computer whose settings name another registry.
        environment = {**os.environ, "PATH": f"{self.folder}/bin:{os.environ['PATH']}",
                       "npm_config_registry": elsewhere, "npm_config_@androperator:registry": elsewhere}
        return subprocess.run([self.folder / "packaging" / name, *arguments], env=environment, cwd=self.folder,
                              capture_output=True, text=True, timeout=60, **options)

    def did(self, *words):
        return [entry for entry in self.npm()["log"] if entry[:len(words)] == list(words)]


class PublishingToNpmTests(NpmTests):
    def setUp(self):
        super().setUp()
        self.npm(packages={package: {"0.0.0": "placeholder"} for package in PACKAGES})
        for package in PACKAGES:
            self.pack(package)

    def pack(self, package, mode=0o755, program=None, **changes):
        """Writes a small package in place of the real one."""
        manifest = {"name": package, "version": "0.1.0"}
        path = "package/cli.js"
        if package == "adbuddy":
            manifest["optionalDependencies"] = dict.fromkeys(PROGRAMS, "0.1.0")
        else:
            path = "package/bin/adbuddy"
            program = program or program_start(package_cli.PROGRAMS[package])
        (self.folder / "packed").mkdir(exist_ok=True)
        file = self.folder / "packed" / f"{package.removeprefix('@').replace('/', '-')}-0.1.0.tgz"
        with tarfile.open(file, "w:gz") as archive:
            for name, data in (("package/package.json", json.dumps({**manifest, **changes}).encode()),
                               (path, program or b"#!/usr/bin/env node\n")):
                entry = tarfile.TarInfo(name)
                entry.size, entry.mode = len(data), mode
                archive.addfile(entry, io.BytesIO(data))
        return file

    def publish(self, *arguments):
        return self.run_script("publish_npm.py", "packed", *arguments)

    def published(self):
        return [entry[1] for entry in self.did("publish")]

    def test_publishes_the_command_last(self):
        done = self.publish()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.published(), PACKAGES)
        for entry in self.did("publish"):
            self.assertEqual(entry[2:], ["--access", "public"])

    def test_a_second_try_publishes_only_what_is_missing(self):
        self.npm(fails=str(self.folder / "packed" / "androperator-adbuddy-linux-arm64-0.1.0.tgz"))
        self.assertNotEqual(self.publish().returncode, 0)
        self.assertEqual(set(self.npm()["packages"][PACKAGES[1]]), {"0.0.0", "0.1.0"})
        self.assertEqual(set(self.npm()["packages"]["adbuddy"]), {"0.0.0"})
        self.npm(fails=None, log=[])
        self.assertEqual(self.publish().returncode, 0)
        self.assertEqual(self.published(), PACKAGES[2:])
        self.npm(log=[])
        self.assertEqual(self.publish().returncode, 0)
        self.assertEqual(self.published(), [])

    def test_stops_if_npm_has_another_file(self):
        self.npm(packages={**self.npm()["packages"], "adbuddy": {"0.1.0": "sha512-other"}})
        done = self.publish()
        self.assertIn("npm has another adbuddy@0.1.0", done.stderr)
        self.assertEqual((done.returncode, self.published()), (1, []))

    def test_stops_if_a_package_was_never_set_up(self):
        packages = self.npm()["packages"]
        del packages["adbuddy"]
        self.npm(packages=packages)
        done = self.publish()
        self.assertIn("setup_npm.py", done.stderr)
        self.assertEqual((done.returncode, self.published()), (1, []))

    def test_stops_if_npm_cannot_answer(self):
        self.npm(fails="view")
        done = self.publish()
        self.assertIn("did not say", done.stderr)
        self.assertEqual((done.returncode, self.published()), (1, []))

    def test_publishes_nothing_if_one_file_is_bad(self):
        first, other = PROGRAMS[:2]
        elsewhere = program_start(package_cli.PROGRAMS[other])
        for package, change, words in (
            ("adbuddy", lambda: self.pack("adbuddy", version="0.2.0"), "is not adbuddy 0.1.0"),
            ("adbuddy", lambda: self.pack("adbuddy", name="other"), "is not adbuddy 0.1.0"),
            ("adbuddy", lambda: self.pack("adbuddy", optionalDependencies={
                **dict.fromkeys(PROGRAMS, "0.1.0"), first: "https://example.com/a.tgz"}), "from npm"),
            ("adbuddy", lambda: self.pack("adbuddy", optionalDependencies={first: "0.1.0"}), "from npm"),
            ("adbuddy", lambda: self.pack("adbuddy").write_bytes(b"no archive"), "cannot be read"),
            ("adbuddy", lambda: self.pack("adbuddy").unlink(), "is missing"),
            (first, lambda: self.pack(first, program=elsewhere), "is not a program for"),
            (first, lambda: self.pack(first, mode=0o644), "no program that can run"),
        ):
            with self.subTest(words=words, package=package):
                change()
                done = self.publish()
                self.assertIn(words, done.stderr)
                self.assertEqual((done.returncode, self.published()), (1, []))
                self.pack(package)

    def test_refuses_a_development_version(self):
        self.set_version("0.1.0-dev.1")
        done = self.publish()
        self.assertIn("Only stable versions", done.stderr)
        self.assertEqual((done.returncode, self.published()), (1, []))

    def test_practice_does_not_depend_on_what_npm_has(self):
        self.npm(packages={"adbuddy": {"0.1.0": "sha512-other"}}, fails="view")
        self.assertEqual(self.publish("--dry-run").returncode, 0)
        self.assertEqual(self.published(), PACKAGES)
        for entry in self.did("publish"):
            self.assertEqual(entry[-2:], ["--dry-run", "--force"])
        self.pack("adbuddy", version="0.2.0")
        self.assertEqual(self.publish("--dry-run").returncode, 1)


class SetupTests(NpmTests):
    def set_up(self, answer="yes"):
        """Runs it in a terminal, where somebody types the answer."""
        ours, its = pty.openpty()
        self.addCleanup(os.close, ours)
        self.addCleanup(os.close, its)
        os.write(ours, f"{answer}\n".encode())
        return self.run_script("setup_npm.py", stdin=its)

    def changes(self):
        return [entry[1:3] if entry[0] == "trust" else entry[:2] for entry in [*self.did("publish"), *self.did("trust", "github")]]

    def test_claims_the_names_and_lets_the_workflow_publish_them(self):
        done = self.set_up()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.changes(), [["publish", package] for package in PACKAGES]
                         + [["github", package] for package in PACKAGES])
        self.assertEqual(set(self.npm()["packages"]["adbuddy"]), {"0.0.0"})
        self.assertEqual(self.did("trust", "github")[0][3:], [
            "--file", "cli-release.yml", "--repo", "androperator/ADBuddy", "--allow-publish", "--yes"])
        self.assertTrue((PACKAGING.parent / ".github/workflows/cli-release.yml").is_file())

        self.npm(log=[])
        again = self.set_up()
        self.assertEqual((again.returncode, self.changes()), (0, []))
        self.assertIn("Nothing to do", again.stdout)

    def test_a_second_try_does_the_rest(self):
        self.npm(fails="github")
        self.assertNotEqual(self.set_up().returncode, 0)
        trust = {PACKAGES[0]: "type: github\nid: 1\nfile: cli-release.yml\nrepository: androperator/ADBuddy\npermissions: publish"}
        packages = self.npm()["packages"]
        del packages["adbuddy"]
        self.npm(fails=None, log=[], trust=trust, packages=packages)
        self.assertEqual(self.set_up().returncode, 0)
        self.assertEqual(self.changes(), [["publish", "adbuddy"]] + [["github", package] for package in PACKAGES[1:]])

    def test_a_dry_run_only_shows_what_it_would_do(self):
        self.npm(packages={"adbuddy": {"0.0.0": "placeholder"}}, version="10.0.0")
        done = self.run_script("setup_npm.py", "--dry-run", stdin=subprocess.DEVNULL)
        self.assertEqual((done.returncode, self.npm()["log"]), (0, []), done.stderr)
        self.assertEqual(done.stdout.count("publish an empty"), 4)
        self.assertNotIn("empty adbuddy", done.stdout)
        self.assertIn("publish adbuddy, unless it already may", done.stdout)

    def test_changes_nothing_without_a_yes(self):
        for answer in ("", "y", "no"):
            done = self.set_up(answer)
            self.assertEqual((done.returncode, self.changes()), (1, []))
            self.assertIn("Nothing was changed", done.stderr)

    def test_stops_if_a_package_is_set_up_in_another_way(self):
        good = "type: github\nid: 1\nfile: cli-release.yml\nrepository: androperator/ADBuddy\npermissions: publish"
        self.npm(packages={"adbuddy": {"0.0.0": "placeholder"}})
        for found in (good.replace("cli-release", "other"), good.replace("ADBuddy", "adbuddy"),
                      good.replace(": publish", ": stage publish"), good + "\nenvironment: npm", good + "\n\n" + good,
                      "something new"):
            with self.subTest(found=found):
                self.npm(trust={"adbuddy": found})
                done = self.set_up()
                self.assertEqual((done.returncode, self.changes()), (1, []))
                self.assertIn("in another way", done.stderr)

    def test_stops_before_anything_if_npm_or_the_login_will_not_do(self):
        for change, words in (({"version": "11.14.9"}, "npm 11.15"), ({"fails": "whoami"}, "npm login"),
                              ({"fails": "view"}, "did not say")):
            self.npm(version="11.15.0", fails=None)
            self.npm(**change)
            done = self.set_up()
            self.assertEqual((done.returncode, self.changes()), (1, []))
            self.assertIn(words, done.stderr)
        self.npm(fails=None)
        self.assertIn("in a terminal", self.run_script("setup_npm.py", stdin=subprocess.DEVNULL).stderr)


if __name__ == "__main__":
    unittest.main()
