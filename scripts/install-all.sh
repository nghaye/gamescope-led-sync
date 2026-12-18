#!/usr/bin/env bash
# Build this checkout and install it into the running Decky Loader, which then
# installs the daemon. With --uninstall, remove both; the config file is kept.
# Needs cargo, npm, python3 and node 22 or later.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

plugin="Steam Ambient Sync"
case "${1:-}" in
  "")
    scripts/package-plugin.sh
    node plugin/decky-api.mjs install \
      "$PWD/dist/steam-ambient-sync-decky-$(scripts/version.sh).zip" "$plugin"
    # The plugin installs the daemon when it loads: wait for the real result.
    name=steam-ambient-sync
    for _ in {1..30}; do
      if cmp -s "target/release/$name" "$HOME/.local/bin/$name" &&
        systemctl --user is-active --quiet "$name"; then
        echo "installed, configuration page: http://$(uname -n):8787"
        exit
      fi
      sleep 1
    done
    echo "the daemon was not updated; see: journalctl -u plugin_loader" >&2
    exit 1
    ;;
  --uninstall) node plugin/decky-api.mjs uninstall "$plugin" ;;
  *)
    echo "usage: scripts/install-all.sh [--uninstall]" >&2
    exit 2
    ;;
esac
