Rules for `scripts/`, checks, packaging, the site, the release and screenshots. They add to the root `AGENTS.md`.

`build-site.py` builds the website of `docs/site/AGENTS.md`,
`ui-screenshots.sh` and `layout-check.sh` serve the pages of
`apps/desktop/AGENTS.md`, `build-brand.py` outlines the wordmark of the
Logo in `apps/desktop/src/AGENTS.md`, and `winget-manifest.sh` follows the
winget of `packaging/AGENTS.md`.

## Docker checks

The scripts run from Windows.

- `scripts/linux-check.sh`: the Linux CI checks of both crates.
- `scripts/linux-package.sh`: builds the Linux packages on Ubuntu 22.04 and
  starts them on Debian, Ubuntu, Fedora, Arch and openSUSE.
- `scripts/api-tests.sh`: every server test, also those against PostgreSQL
  (feature `db-tests`), which a plain `cargo test` leaves out.
- `scripts/cloud-e2e.sh`: a cloud round trip of the core against the server
  image. Run it after changes to the backup format or the backup API.
- `scripts/android-build.sh`: the Android APK, see
  `apps/desktop/src-tauri/gen/android/AGENTS.md`.
- `scripts/aur-check.sh`: builds the AUR package, writes its `.SRCINFO`,
  installs it and checks it.
- Build volumes, containers and networks carry a hash of the worktree's
  path (`scripts/docker-worktree.sh`), as cargo would take another
  worktree's build for current, and the scripts run the image they built by
  its id.

## Downloads

- A Mac updates itself as the other desktops do, from the updater's
  archive of the universal app, which `latest.json` names for both kinds
  of Mac (`scripts/publish-downloads.sh`).

## Releases

- In a release, the release commit with the version bump and the dated
  `CHANGELOG.md` entry comes last and is re-created when fixes come in. It
  lands on `main` through a pull request, and the tag waits for CI on `main`
  to pass. `python scripts/release-version.py <version>` writes the version
  everywhere and refuses one whose tag exists or that lacks its store notes
  (`fastlane/metadata/android/en-US/changelogs/<version code>.txt`), which
  the release workflow checks again.
