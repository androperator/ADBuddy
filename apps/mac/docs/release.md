# Release strategy

## Distribution

ADBuddy is distributed through
[GitHub Releases](https://github.com/androperator/adbuddy/releases), with app ZIPs
for Apple Silicon (`arm64`), Intel (`x86_64`), and both architectures (universal).
Choose the ZIP for your Mac, extract it, then move `ADBuddy.app` to Applications.
The universal ZIP runs on either architecture but is a larger download.

The Homebrew cask is maintained in
[androperator/homebrew-tap](https://github.com/androperator/homebrew-tap), in
`Casks/adbuddy.rb`. Once the cask is published in the tap, install with:

```sh
brew install --cask androperator/tap/adbuddy
```

Use the bundle identifier `com.androperator.adbuddy`. The supported target is
macOS 14 or newer on Apple silicon and Intel Macs.

## Release artifact

The release build creates separate `arm64` and `x86_64` apps, plus a universal
app containing both slices. Each app includes the `adbuddy-mcp` stdio helper in
`Contents/MacOS` alongside the GUI executable, and the `adbuddy` command in
`Contents/Helpers`, which both use, beside `adbuddy-media`, which draws on images for it. The
command is built from this commit's Rust code,
with its license texts in `Contents/Resources/CommandLine`. Its version comes from
`Cargo.toml`, not `VERSION`. Package it in a versioned archive
such as:

```text
ADBuddy-macos-universal-1.0.3.zip
```

The smaller downloads use `ADBuddy-macos-arm64-<version>.zip` and
`ADBuddy-macos-x86_64-<version>.zip`. Each contains only its matching recorder
helper and Android server resources.

Every app also includes the emulator helper pinned in
[the dependency manifest](../bundled-dependencies.json). Packaging verifies
its checksum and includes the helper LICENSE/NOTICE and provenance. The same
package serves every architecture; its native lease helper runs only on Apple silicon.
Release packaging signs that helper in the app with the release identity, Hardened
Runtime and a timestamp. The vendored archive stays unchanged. Node.js 24+ must be
installed externally for creation, deletion and lease-checked starts and stops; no Node executable, download or Node-specific
signing entitlement is included. SDK tools, system images and Java stay external.
See [bundle provenance](../vendor/emulator/README.md).

Do not treat an ad-hoc signed developer build as a public release. Public
artifacts require a Developer ID Application identity, Hardened Runtime,
notarization, and stapling.

The package also includes architecture-specific scrcpy recording helpers and
matching Android server resources. The release script verifies pinned checksums,
signs the included helpers, and keeps third-party license texts and a source
download link inside the app. Matching sources and rebuild scripts go in the separate
`ADBuddy-recording-sources-<version>.zip`. Publish all three app ZIPs and the
source ZIP on the same release and keep them available. See [recording-backend.md](recording-backend.md).

## Packaging command

`VERSION` at the repository root is the source of truth for the Mac app's release version. Use the repository
release helper to synchronize the MCP version, document examples, and packaging
example, then commit the version change before packaging. The current version is
`1.0.3`.

`scripts/package_release.sh` creates all three application bundles and
versioned app ZIPs, plus one shared recording-source ZIP. It defaults to the
Action Launcher Developer ID identity and accepts an override through `AD_BUDDY_SIGNING_IDENTITY` when necessary.

Before using the command for a public artifact, configure a notarization
credential as a Keychain profile outside the repository. Do not place
credentials or App Store Connect keys in environment files, scripts, or shell
history. Then run:

```sh
ADBUDDY_NOTARY_PROFILE="Action Launcher Notarization" \
  scripts/package_release.sh
```

For local signing validation only, the command can omit notarization:

```sh
scripts/package_release.sh --skip-notarization
```

To measure or test all three builds without a Developer ID certificate:

```sh
scripts/package_release.sh --local
```

This ad-hoc signs the app and skips notarization. Neither `--local` nor
`--skip-notarization` produces a public release artifact.

## Release flow

The repository [release skill](../../../.agents/skills/release-adbuddy/SKILL.md)
handles a requested release from version preparation through verified publication.
On resume, it checks completed stages and continues from the first incomplete
one. Existing tags and uploaded assets are preserved; conflicts require explicit
repair direction. Version-only and packaging-only requests keep their narrower
scope.

1. Prepare and commit the synchronized target version using the release skill,
   or verify the already committed version with its helper's `--check`.
2. Author and commit the target version entry in `CHANGELOG.md` using the
   [release-notes-author skill](../../../.agents/skills/release-notes-author/SKILL.md).
   It gathers the previous release tag through the intended build commit,
   classifies app, MCP, and documentation changes, and lists landed pull requests.
   The GitHub Release body uses this entry from the exact release commit;
   missing or duplicate entries block publication.
3. Run `scripts/test.sh` on the host and build both release architectures.
   A universal build does not itself prove runtime behavior on both Mac types.
4. Package the `.app` with its `Info.plist`, icon, and resources.
5. Sign all bundled code with Developer ID and Hardened Runtime enabled.
6. Submit the ZIP to Apple's notarization service, wait for acceptance, and
   staple the notarization ticket to the app.
7. Verify the artifact with `codesign`, `spctl`, and `stapler`. Public packaging
   also rebuilds the native recorder from the source ZIP in a fresh directory
   and checks that it runs with a modified FFmpeg library. To rerun that check
   independently, pass the ZIP path to `apps/mac/scripts/verify_recording_sources.sh`.
8. With explicit publication authorization, tag the validated release commit
   and upload all three final app ZIPs and the matching recording-source ZIP with
   release notes to GitHub Releases. Follow the
   release skill for tag and upload recovery rules.
9. For an end-to-end release, update and validate the cask in
   `androperator/homebrew-tap` after verifying the published universal ZIP. Commit
   the version, URL, and downloaded SHA-256 on a tap branch and open or update its
   PR. Report cask publication as pending until merged; merging or enabling
   auto-merge requires an explicit request. Narrow version, packaging, tag, and
   upload requests retain their requested scope.
10. Validate the published ZIP on a clean test machine or user profile. Validate
   cask installation separately when that distribution channel is available.

Typical final checks include:

```sh
codesign --verify --deep --strict --verbose ADBuddy.app
spctl --assess --type execute --verbose ADBuddy.app
stapler validate ADBuddy.app
```

Use `ditto` when extracting release ZIPs during validation to avoid introducing
AppleDouble files that can invalidate a signed bundle.

## Homebrew cask

The cask points at the versioned universal GitHub Release ZIP and declares its
SHA-256 checksum, app bundle, macOS minimum version, and homepage. This example
uses a checksum placeholder; the tap must contain the downloaded ZIP's real hash:

```ruby
cask "adbuddy" do
  version "1.0.3"
  sha256 "<downloaded-release-sha256>"

  url "https://github.com/androperator/adbuddy/releases/download/v#{version}/ADBuddy-macos-universal-#{version}.zip"
  name "ADBuddy"
  desc "Android device and emulator developer tools"
  homepage "https://github.com/androperator/adbuddy"

  depends_on macos: :sonoma

  app "ADBuddy.app"

  zap trash: "~/Library/Preferences/com.clawperator.adbuddy.plist"
end
```

For each release, publish and verify the app ZIP first, then update the cask
version and SHA-256 in the tap. Validate the cask before publishing the tap change.
The tap's npm updater maintains only the CLI and emulator formulae; it does not
update the ADBuddy cask. Android SDK tools remain external. Emulator creation
and deletion, and starting or stopping emulators while shared leases are in use, require Node.js 24+; emulator appearance tweaks require Node.js 22+.
Node is optional for other app features, so the cask does not install it. Normal uninstall retains preferences and captures.
`brew uninstall --cask --zap androperator/tap/adbuddy` also removes the legacy
shared preferences file; captures remain untouched.

## Updates

Direct-download installations use manual replacement with a newer release.
Homebrew installations should use
`brew upgrade --cask androperator/tap/adbuddy`. There is no in-app updater. Do not add Sparkle yet:
it adds a dependency and a second update channel before the core product is
proven.

If an in-app updater is later added for direct downloads, it must be disabled
for Homebrew installations so users do not receive conflicting update paths.

## Credentials and secrets

Developer ID signing certificates, notarization credentials, and App Store
Connect API keys are release secrets. Keep them out of the repository, app
bundle, logs, shell history, and issue trackers. Do not add publishing
automation or change release credentials without an explicit request.

## Bundled emulator tweaks

The app also contains the published 1.0.4 tweaks archive pinned in
[the dependency manifest](../bundled-dependencies.json). Packaging checks its SHA-256
and includes its license/notice files inside the archive and
[provenance documentation](../vendor/emulator-tweaks/README.md). Apple inspects native binaries inside nested archives during notarization. Release
packaging signs the launcher and icon helper in a temporary copy, updates their
internal manifest hashes, and repacks the copy with a new archive checksum. The
bundled manifest records both the packaged checksum and the upstream archive
checksums. The vendored archive stays unchanged. The outer app signature seals
the derived archive and its manifest; runtime integrity checks remain enabled.
