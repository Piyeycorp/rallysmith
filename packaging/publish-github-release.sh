#!/usr/bin/env bash
set -euo pipefail

version=$1
assets=$2
tag="v$version"
if [[ ! "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ||
      "${GITHUB_ACTIONS:-}" != true || "${GITHUB_EVENT_NAME:-}" != push ||
      "${GITHUB_REPOSITORY:-}" != Piyeycorp/rallysmith || "${GITHUB_REF:-}" != "refs/tags/$tag" ]]; then
  echo "GitHub publication is only allowed from a matching release tag in Piyeycorp/rallysmith." >&2
  exit 1
fi
repo=$GITHUB_REPOSITORY
sha=$(git rev-parse HEAD)
[[ "$(gh api "repos/$repo/commits/$tag" --jq .sha)" == "$sha" ]] || {
  echo "Tag does not point to the verified source commit." >&2
  exit 1
}
(cd "$assets" && sha256sum -c SHA256SUMS.txt)
files=("$assets"/*.tgz "$assets/SHA256SUMS.txt")

read_release() {
  gh api --paginate "repos/$repo/releases?per_page=100" |
    jq -sc --arg tag "$tag" '[.[][] | select(.tag_name == $tag)] | if length > 1 then error("Duplicate release tag") else .[0] end'
}

release=$(read_release)
if [[ "$release" == null ]]; then
  gh release create "$tag" --repo "$repo" --verify-tag --draft --generate-notes \
    --title "Rallysmith $version" \
    --notes "Source commit: $sha. npm targets: Windows x64 and Linux x64 (glibc 2.34+). See the checked-in host support matrix for qualifications and limitations."
  release=$(read_release)
fi
jq -e 'type == "object" and .prerelease == false' <<< "$release" > /dev/null

missing=()
for file in "${files[@]}"; do
  asset_name=${file##*/}
  digest=$(jq -r --arg name "$asset_name" '.assets[] | select(.name == $name) | .digest // "missing digest"' <<< "$release")
  if [[ -z "$digest" ]]; then
    missing+=("$file")
  else
    expected=$(sha256sum "$file" | cut -d ' ' -f 1)
    [[ "$digest" == "sha256:$expected" ]] || { echo "Conflicting release asset: $asset_name" >&2; exit 1; }
  fi
done
if [[ "$(jq -r .draft <<< "$release")" == false ]]; then
  [[ ${#missing[@]} == 0 ]] || { echo "Published release is missing expected assets." >&2; exit 1; }
  exit 0
fi
if (( ${#missing[@]} > 0 )); then
  gh release upload "$tag" "${missing[@]}" --repo "$repo"
fi
# Verify the server's bytes before making the draft public.
release=$(read_release)
for file in "${files[@]}"; do
  expected=$(sha256sum "$file" | cut -d ' ' -f 1)
  jq -e --arg name "${file##*/}" --arg digest "sha256:$expected" \
    'any(.assets[]; .name == $name and .digest == $digest)' <<< "$release" > /dev/null
done
gh release edit "$tag" --repo "$repo" --draft=false
