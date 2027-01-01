# Releasing Rally

Rally releases are Linux-only and are cut from version tags (`v*`).

1. Update the version in `crates/rally-desktop/src-tauri/tauri.conf.json`,
   `crates/rally-desktop/src-tauri/Cargo.toml`,
   `crates/rally-desktop/package.json`, both lockfiles
   (`crates/rally-desktop/package-lock.json` and
   `crates/rally-desktop/src-tauri/Cargo.lock`), and `CHANGELOG.md`
   so they agree.
2. Run the test suite and verify the desktop GUI on native hardware.
3. Push a `vX.Y.Z` tag. The release workflow builds the CLI tarballs and
   desktop packages, generates `SHA256SUMS`, and publishes a GitHub Release.
4. Verify the published artifacts and checksums before announcing.

The workspace `Cargo.toml` version tracks the upstream compatibility
version Rally reports; it is not Rally's release version.
