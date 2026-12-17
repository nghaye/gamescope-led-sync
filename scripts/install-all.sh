#!/usr/bin/env bash
# Build this checkout and install it into the running Decky Loader, which then
# installs the daemon. With --uninstall, remove both; the config file is kept.
# Needs cargo, npm, python3 and node 22 or later.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

plugin="Gamescope LED Sync"
case "${1:-}" in
  "")
    scripts/package-plugin.sh
    node plugin/decky-api.mjs install \
      "$PWD/dist/gamescope-led-sync-decky-$(scripts/version.sh).zip" "$plugin"
    ;;
  --uninstall) node plugin/decky-api.mjs uninstall "$plugin" ;;
  *)
    echo "usage: scripts/install-all.sh [--uninstall]" >&2
    exit 2
    ;;
esac
