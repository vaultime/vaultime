Rules for `.github/`, CI, the release and their actions. They add to the root `AGENTS.md`.

## CI

- A pull request's run is the gate a change lands through. It runs the jobs
  of the areas its files touch, which `scripts/ci-changes.mjs` works out by
  its rules, with a test for each: a path no rule knows runs every area,
  and a file the core compiles in runs the core. A new job names its area
  there. Main's push run, a manual run and the release's checks run every
  job, and `CI result` passes once each job passed or was not needed.
  Layout (Windows) runs on main and in releases only, as WebKit caught each
  of its findings too.
- A pull request's run is keyed by its number, never by its ref. Work lands
  by a local fast-forward once its run passed, so a run that starts later,
  as for a push to its branch, may start once its merge ref is gone, on
  main's ref, where it would cancel main's own run. Its jobs skip there,
  through the Changes job, as main's push run checks the commit.
- Caches save from main's own runs only, never from a pull request's run,
  also one on main's ref, and every branch and tag restores them. Rust is
  set up by `.github/actions/rust`, which installs the pinned toolchain,
  and the pages' packages by `.github/actions/npm`.
- Every job and long step has a timeout of about three times its longest
  run with main's caches, noted beside it. Network steps retry with bounds:
  apt, the emulator's install, and the Android build after a failed
  download only (`.github/actions/android-build`). A test never runs again.
- Windows runs the core's tests with its temp folder on the drive of the
  checkout, as the system drive made them take eight times as long.
- The Mac runners are pinned to `macos-15`, raised on purpose as
  `rust-toolchain.toml` is.
- CI clippy-checks the core for `aarch64-linux-android`, also with the
  feature `google-play`, and runs the APK in the emulator, including a
  cloud backup against a server with a certificate of its own, and a
  release runs its own APKs there before it publishes them
  (`.github/actions/android-emulator`). The emulator boots while the APK
  builds (`.github/actions/android-emulator-boot`) and reaches the server
  at 10.0.2.2, never through a port adb carries back, which adb drops when
  it loses the device for a moment. Gradle is set up by
  `.github/actions/gradle`, which puts Google's mirror of Maven Central
  first for CI alone.
- ShellCheck and actionlint come in the versions of
  `.github/linters/requirements.txt`. ShellCheck reads the bash steps of
  the actions too, which `scripts/action-shells.mjs` writes out, as
  actionlint reads those of the workflows only.

## Release

- A tag has to name a commit main holds. When main's push run passed for
  it, the release does not run the checks again, else it runs all of them
  but CI's Android app, whose checks the release runs on its own APKs. It
  publishes only once every build passed.
- `server-image.yml` publishes the server image to GHCR for x86 and ARM
  when the release runs it for a tag, once the checks and the app builds
  passed, or as `edge` by hand.
- The secrets `MACOS_CERTIFICATE_BASE64` and `MACOS_CERTIFICATE_PASSWORD`
  keep the Mac signing certificate and a tag needs them. A manual run
  without the secrets signs with a throwaway certificate, which only that
  run's check takes.
- A release signs Android builds with the key at
  `VAULTIME_ANDROID_KEYSTORE`, which the release workflow takes from its
  secrets and needs for a tag, and checks their signer against the pinned
  digest of `packaging/AGENTS.md` before it publishes them.
- A release builds the app bundle for Google Play beside the APKs, signed
  with the same key, which Play App Signing keeps, so installs from Play
  and the website update each other. It keeps it as the run's artifact
  `google-play-bundle`, never on the website, and starts the APK Play would
  make of it (`packaging/android/bundle-apk.sh`) in the emulator.
