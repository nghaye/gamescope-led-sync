#!/usr/bin/env bash
# Build dist/steam-ambient-sync-decky-<version>.zip and its .sha256: the Decky
# plugin with the daemon it installs (SPEC §9).
# Needs cargo, npm and python3.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

name=steam-ambient-sync
version="$(scripts/version.sh)"

cargo build --release --locked
(cd plugin && npm ci && npm run build)

rm -rf plugin/payload
install -Dm755 "target/release/$name" "plugin/payload/$name"
install -m644 "deploy/$name.service" LICENSE NOTICE plugin/payload/

mkdir -p dist
zip="$name-decky-$version.zip"
rm -f "dist/$zip" "dist/$zip.sha256"
python3 - "dist/$zip" "$name" <<'PY'
import sys, zipfile
from pathlib import Path

out, top = sys.argv[1:]
plugin = Path("plugin")
files = [plugin / f for f in ("plugin.json", "package.json", "main.py")]
files += [plugin / "dist/index.js", *sorted((plugin / "payload").iterdir())]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for f in files:
        z.write(f, f"{top}/{f.relative_to(plugin)}")
    print("\n".join(z.namelist()))
PY
(cd dist && sha256sum "$zip" | tee "$zip.sha256")
