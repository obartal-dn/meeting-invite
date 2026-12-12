# meetings-manager

## Releasing

Colleagues install through brew (`vitalybe/tap/meetings-manager`), which builds from a tagged tarball. Code on `main` is not visible to them until a release is cut.

Every time a commit or merge lands on `main` that changes `src/`, `Cargo.toml` or `Cargo.lock`, release it automatically, without asking:

1. Pick the next version: patch for fixes and small changes, minor for new commands or features.
2. Run `./release.sh X.Y.Z` from a clean `main`. It bumps `Cargo.toml`, tags `vX.Y.Z`, pushes, and updates the formula (url and sha256) in `vitalybe/homebrew-tap`.
3. Report the new version.

Docs-only changes (README, CLAUDE.md) do not need a release.
