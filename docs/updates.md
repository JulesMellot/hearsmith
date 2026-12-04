# Automatic updates

## For users

- Hearsmith checks for a new version at startup, then at most once a day.
  It's a single timer set for the exact due time, not a polling loop.
- When a new version exists you get **one** notification. Nothing is
  downloaded until you click **Install the update**.
- You can choose **Later** or **Skip this version**, and turn automatic
  checks off from the tray menu (*Check for updates automatically*).
  *Check for updates* in the same menu checks right away.
- Installed copies update through the per-user installer (no permission
  prompt). Portable copies replace their own executables in place.

## How it works

1. `GET https://api.github.com/repos/JulesMellot/hearsmith/releases?per_page=20`
   over WinHTTP (system TLS and proxy settings). User agent:
   `Hearsmith/<version>`. No other data is sent.
2. `core::update::pick_update` keeps the newest version above the running
   one. Stable builds only consider stable releases; pre-release builds
   (`-alpha`, `-beta`, `-rc`) also consider pre-releases. Drafts are ignored.
3. On **Install**, the asset matching the install kind and architecture is
   chosen:
   - installer: `Hearsmith-Setup-<version>-x64.exe`
   - portable (a `portable` marker file sits next to `hearsmith.exe`):
     `Hearsmith-<version>-portable-x64.zip`
4. `SHA256SUMS.txt` from the same release is downloaded and the asset's
   hash must match before anything is written or run. Only HTTPS URLs on
   `github.com`, `api.github.com` and `*.githubusercontent.com` are accepted.
5. Apply:
   - installer: runs `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS`;
     Hearsmith quits and the installer starts the new version with
     `--after-update`.
   - portable: renames the running executables to `*.exe.old`, writes the
     new ones, starts the new `hearsmith.exe --after-update` and quits. The
     `.old` files are deleted on next start.

## For maintainers: cutting a release

1. Bump `version` in the root `Cargo.toml` (workspace version) and run
   `cargo build` so `Cargo.lock` follows.
2. Write `docs/release-notes/v<version>.md` (it becomes the GitHub release
   body and the *What's new* section of the update dialog) and add the entry
   to `CHANGELOG.md`.
3. Commit, then tag and push:
   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```
4. `.github/workflows/release.yml` checks that the tag matches the crate
   version and that the notes exist, runs the tests, builds, packages the
   installer and the portable zip, writes `SHA256SUMS.txt`, renders the
   winget manifests (artifact), and publishes the release. A tag containing
   `-` is published as a pre-release.
5. Optional: with a `WINGET_TOKEN` secret, stable releases are submitted to
   `microsoft/winget-pkgs` automatically.

## Future hardening

Checksums protect against corrupted or swapped downloads but share the
trust root (the GitHub account) with the binaries. Planned: sign
`SHA256SUMS.txt` with a minisign/ed25519 key whose public half is compiled
into the app, and Authenticode-sign the executables.
