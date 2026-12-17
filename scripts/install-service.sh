#!/usr/bin/env bash
# Install the daemon alone, without Decky: binary and systemd user unit, then
# start it. With --uninstall, remove them; the config file is kept.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

name=gamescope-led-sync
binary="$HOME/.local/bin/$name"
unit="$HOME/.config/systemd/user/$name.service"

case "${1:-}" in
  "")
    cargo build --release --locked
    # install(1) replaces the file, so a running daemon is no problem.
    install -Dm755 "target/release/$name" "$binary"
    install -Dm644 "deploy/$name.service" "$unit"
    systemctl --user daemon-reload
    systemctl --user enable "$name"
    systemctl --user restart "$name"
    echo "configuration page: http://$(uname -n):8787"
    ;;
  --uninstall)
    systemctl --user disable --now "$name" || true
    rm -f "$binary" "$unit"
    systemctl --user daemon-reload
    ;;
  *)
    echo "usage: scripts/install-service.sh [--uninstall]" >&2
    exit 2
    ;;
esac
