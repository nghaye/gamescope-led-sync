# Steam Ambient Sync, Decky plugin

Everyday controls for [steam-ambient-sync](../README.md): status, capture,
brightness, saturation, gamma, smoothness, diffusion, and the address of the configuration
page. It also installs, updates and removes the service.

The plugin holds no setting. `main.py` relays the interface's requests to the
API of the service on `127.0.0.1` and watches for a calibration color or
a game screenshot, which `src/index.tsx` shows full screen.

Build and install commands are in the [main README](../README.md#development).
A plugin built without `scripts/package-plugin.sh` has no payload and leaves the
installed service alone.
