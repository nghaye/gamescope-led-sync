# 01: Remove Nix, just and the borrowed tooling; one standalone CI

**Status:** done (commit 25d2cb6 on web-config)

Spec: `SPEC.md`

- [x] One `.github/workflows/ci.yml`: Rust, page, plugin, package
- [x] A `vX.Y.Z` tag publishes the zip as a GitHub release
- [x] No file depends on `larry0x/tools` any more
- [x] `scripts/version.sh` checks and sets the shared version
