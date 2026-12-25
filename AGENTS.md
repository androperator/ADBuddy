# ADBuddy Agent Guide

## Mission

ADBuddy gives people and coding agents one dependable way to work with Android
devices from a computer. The project is becoming a command-line tool and library,
`adbuddy`, that other tools build on. ADBuddy for Mac will be a native app on top of it.

People can use the Mac app and its bundled MCP server today. The command-line tool is
in development. The app includes it for its device list and screenshots, but it has not been
released on its own. Read
[docs/architecture.md](docs/architecture.md) for the layout, what is planned, and
which part owns what. Do not describe planned parts as available.

## Where to work

- **Command-line tool:** `crates`. Keep device work in `crates/core`, which never prints,
  and options, JSON and signals in `crates/cli`. [docs/cli.md](docs/cli.md) is the
  contract: update it with any change to a command, field or error code.
- **Frames and labels for images and videos:** `helpers/mac-media`, in Swift. Its program answers only
  `adbuddy`, never runs another program, and picks no file names.
- **Device leases:** `crates/lease`, for macOS. Other tools share its files, so read
  [docs/leases.md](docs/leases.md) before changing a record, the lock or an operation.
- **Its npm packages and downloads:** `packaging`. `Cargo.toml` holds the version.
- **Mac app, MCP server, app packaging:** `apps/mac`. Read
  [apps/mac/AGENTS.md](apps/mac/AGENTS.md) before changing anything there,
  including its documentation.
- **Release tooling:** `.agents/skills`. The release skills and `VERSION` cover the
  Mac app.
- **Root `scripts/`:** `check_cli.sh`, and short forwarders to the Mac app's scripts.
  Keep logic out of the forwarders.

## Language and platform

- Write portable device behavior in Rust. It must build on macOS and Linux.
- Start every program through `adbuddy_core::process` or a lease launch, never
  `Command` alone. Both take turns, so that one program cannot inherit another's pipes.
- Use Swift for the Mac app and for work that needs Apple's media frameworks.
- New device behavior belongs in the command-line tool once the part it depends on
  exists there. Until then, extend the Mac app's existing services.
- When the Mac app switches a feature to the command-line tool, delete the app's own
  version in the same pull request.

## Checking the command-line tool

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

On an Apple silicon Mac, run this once first. It gets the published tools that the lease
tests run beside:

```sh
npm ci --ignore-scripts --prefix crates/lease/tests/old-engines
```

Never run these tests with `--release`, and never run a release build's `lease` or `emulator`
commands to try something out: it uses this Mac's real leases, which other people and agents
depend on. To try them safely, set all three of these: `ADBUDDY_TEST_LEASE_ROOT` to a folder
with a file `made-for-tests` in it, `ANDROID_AVD_HOME` to another temporary folder, and
`ANDROID_ADB_SERVER_PORT` to the port of a stand-in server, as the tests do. A real adb server
finds this Mac's running emulators on any port, and only an AVD's name tells yours from someone
else's.

To run only some of the lease tests, run `cargo build --examples` first. They use a
program from there, and would otherwise use an old one. After changing what a lease
operation does, also compare it with the published tools in every situation, not just the
usual share. It takes the better part of an hour. A part of a situation's name instead of `1`
runs only those:

```sh
ADBUDDY_EVERY_SITUATION=1 cargo test -p adbuddy-lease --test agreement
```

Tests run the real program against a stand-in for `adb` and never touch a device. Lease
tests use temporary folders, never the account's own `~/.androperator/devices`. CI
also covers Intel Macs and both kinds of Linux, and installs the packages it builds.

After changing `packaging`, run `python3 packaging/tests/test_packaging.py`. It needs
Python 3.10 or later and Node 22.15 or later, but not 23.0 to 23.10.

## Publishing a development build

Only when the user asks. Raise the version in `Cargo.toml` (`0.1.0-dev.2`), run
`cargo check` to update `Cargo.lock`, and merge that. Then push the tag `cli-v` plus the
version on that `main` commit. The release workflow tests, packs, publishes and installs
it. If a job fails, rerun only the failed jobs: they use the same files again. Never replace
the files of a published version, or move or delete its tag; publish the next one.

## Publishing a release to npm

Only when the user asks. A version like `0.1.0`, without `-dev`, goes to npm and becomes a
GitHub release that is not "latest". Nothing has been released this way yet.

1. Raise the version as above and merge that.
2. Before the first release only, an owner of the packages runs `npm login` and then
   `packaging/setup_npm.py`. It publishes empty packages to claim their names and lets
   `cli-release.yml` publish them. Look at it with `--dry-run` first. npm forgets a workflow
   that has not published within 2 days, so do this just before the next step.
3. Push the tag. After the first release, change the install instructions in
   [docs/cli.md](docs/cli.md#installing) and the npm package's README.

Renaming `cli-release.yml` stops npm from accepting its packages.

## How a change is built

1. **Design.** Before writing code for a non-trivial change, have a separate read-only agent challenge the
   approach. Give it the goal, the relevant files and the alternatives considered.
2. **Build.** Write tests that fail for the right reason first, then the change, in
   small commits. A pure move needs proof that behavior is unchanged instead.
3. **Review.** A fresh read-only reviewer reads the complete change each round. Fix
   confirmed problems as a class: look for the same mistake everywhere.
4. **Finish.** Get a clean review of the exact final commit and passing checks.

Count every full review that finds a real problem as a round. Changing reviewer or
splitting the pull request does not reset the count.

- After five rounds, or when the same kind of problem appears twice, pause and ask a
  design agent whether the approach is at fault.
- After ten rounds without approval, stop patching. Write down what kept going wrong,
  agree a new design with a new design agent, and start a new branch. Carry over only
  the tests and code that still fit.
- If the second design also reaches ten rounds, bring it to the maintainer.

## Commits and publishing

- Keep commits narrow and use Conventional Commit messages. Inspect `git status`
  before staging. Preserve unrelated changes and never stage them.
- Do not push, tag, publish a release, notarize, or update a Homebrew tap unless the
  user explicitly asks.
- For documentation, compare claims with the source, check local links, and run
  `git diff --check`.
