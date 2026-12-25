#!/usr/bin/env bash
# Publishes packed files as the GitHub release of an existing tag: a prerelease for a
# development version, else a release with only the archives, because npm has the packages.
# Safe to run again: it replaces an unfinished draft and leaves a published release alone.
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 cli-vVERSION path/to/packed/files" >&2
  exit 2
fi
tag="$1" files="$2"
version="${tag#cli-v}"
if [[ ! -f "$files/adbuddy-$version.tgz" ]]; then
  echo "$files does not hold the files of $tag." >&2
  exit 1
fi

if draft="$(gh release view "$tag" --json isDraft --jq .isDraft 2>&1)"; then
  if [[ "$draft" == false ]]; then
    echo "$tag is already published; leaving it as it is."
    exit 0
  fi
  gh release delete "$tag" --yes
elif [[ "$draft" != *"release not found"* ]]; then
  echo "$draft" >&2
  exit 1
fi

if [[ "$version" == *-* ]]; then
  prerelease=true
  upload=("$files"/*)
  notes="A development build of the \`adbuddy\` command, for testing. It is not the ADBuddy app for Mac.

[How to install it](https://github.com/androperator/ADBuddy/blob/$tag/docs/cli.md#installing)"
else
  prerelease=false
  upload=("$files"/*.tar.gz "$files/SHA256SUMS")
  notes="The \`adbuddy\` command. It is not the ADBuddy app for Mac. To install it with npm:

\`\`\`sh
npm install --global adbuddy@$version
\`\`\`

[What it needs, and how to install it without npm](https://github.com/androperator/ADBuddy/blob/main/docs/cli.md#installing)"
fi

# People see nothing until every file is uploaded. The Mac app keeps "latest".
gh release create "$tag" "${upload[@]}" --verify-tag --draft --prerelease="$prerelease" --latest=false \
  --title "adbuddy command $version" --notes "$notes"
gh release edit "$tag" --draft=false --prerelease="$prerelease" --latest=false
