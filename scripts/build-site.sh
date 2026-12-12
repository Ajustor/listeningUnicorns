#!/usr/bin/env bash
# Build the GitHub Pages download page into ./site for release TAG, with the
# same look as the other Unicorns apps (writingUnicorns, browsingUnicorns).
#
# Usage: build-site.sh <tag> <base-url> <artifacts-dir>
#
# Copies the release files found in <artifacts-dir> under site/download/<tag>/,
# writes site/latest.json (version and files with their SHA-256), generates the
# release notes from the commits between tags (feat/fix subjects, newest 8
# versions) and renders the page in English and French (scripts/build-pages.py).
# Needs the full git history and tags (actions/checkout with fetch-depth: 0).
set -euo pipefail

TAG="$1"
BASE_URL="${2%/}"
ARTIFACTS="$3"

dir="site/download/$TAG"
mkdir -p "$dir"
find "$ARTIFACTS" -type f -exec cp {} "$dir/" \;

# Release notes from the commit subjects (the app's history is in French).
changelog=$(mktemp)
mapfile -t tags < <(git tag --list 'v[0-9]*' --sort=-v:refname)
for i in "${!tags[@]}"; do
  [ "$i" -lt 8 ] || break
  tag="${tags[$i]}"
  prev="${tags[$((i + 1))]:-}"
  range="$tag"; [ -n "$prev" ] && range="$prev..$tag"
  date=$(git log -1 --format=%cs "$tag")
  {
    echo "## [${tag#v}] - $date"
    echo
    git log --no-merges --format='%s' "$range" \
      | sed -nE 's/^(feat|fix)(\([^)]*\))?!?: (.*)$/\1|\3/p' \
      | awk -F'|' '{ t = toupper(substr($2,1,1)) substr($2,2); if ($1 == "feat") f[++nf] = t; else x[++nx] = t }
          END { for (i = 1; i <= nf; i++) print "- " f[i]; for (i = 1; i <= nx; i++) print "- " x[i] }'
    echo
  } >> "$changelog"
done

assets='[]'
for f in "$dir"/*; do
  name=$(basename "$f")
  sha=$(sha256sum "$f" | cut -d' ' -f1)
  url="$BASE_URL/download/$TAG/$name"
  assets=$(jq --arg name "$name" --arg url "$url" --arg sha "$sha" \
    '. + [{name: $name, url: $url, sha256: $sha}]' <<<"$assets")
done
jq -n --arg version "${TAG#v}" --arg page "$BASE_URL/" --argjson assets "$assets" \
  '{version: $version, page_url: $page, assets: $assets}' > site/latest.json

cp assets/icon.png site/icon.png
python3 scripts/build-pages.py site/latest.json "$dir" site "$changelog"
rm -f "$changelog"
cat site/latest.json
