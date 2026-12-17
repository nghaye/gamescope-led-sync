#!/usr/bin/env bash
# Print the shared version, failing when the files disagree.
# With X.Y.Z as argument, write it everywhere first.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [ $# -gt 0 ]; then
  [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "usage: version.sh [X.Y.Z]" >&2; exit 2; }
  sed -i "0,/^version *= \".*\"/s//version = \"$1\"/" Cargo.toml
  sed -i "s/\"version\": \".*\"/\"version\": \"$1\"/" plugin/plugin.json
  (cd plugin && npm version --no-git-tag-version --allow-same-version "$1" >/dev/null)
  cargo update --quiet --workspace --offline
fi

python3 - <<'PY'
import json, sys, tomllib
found = {"Cargo.toml": tomllib.load(open("Cargo.toml", "rb"))["package"]["version"]}
for path in ("plugin/plugin.json", "plugin/package.json", "plugin/package-lock.json"):
    found[path] = json.load(open(path))["version"]
if len(set(found.values())) != 1:
    sys.exit(f"versions differ: {found}")
print(found["Cargo.toml"])
PY
