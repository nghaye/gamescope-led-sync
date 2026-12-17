# 01: Remove Nix, just and the borrowed tooling; one standalone CI

**Status:** ready-for-agent

Spec: `SPEC.md`

- [ ] One `.github/workflows/ci.yml`: Rust, page, plugin, package
- [ ] A `vX.Y.Z` tag publishes the zip as a GitHub release
- [ ] No file depends on `larry0x/tools` any more
- [ ] `scripts/version.sh` checks and sets the shared version
