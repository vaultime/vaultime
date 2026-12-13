---
paths:
  - "apps/desktop/src-tauri/gen/android/**"
  - "apps/desktop/src-tauri/src/phone/**"
  - "apps/desktop/src-tauri/tauri.android.conf.json"
  - "apps/desktop/src/lib/page-environment.ts"
  - "packaging/android/**"
  - "scripts/android-build.sh"
  - ".github/actions/{android-emulator,gradle}/**"
---

# Android

## The Android window

- The Android window draws edge to edge. `PageEnvironment.kt` keeps the page
  clear of the bars, the cutout and the keyboard and tells it the rest as CSS
  variables before its scripts run (`--gesture-*`, `--keyboard`,
  `--os-contrast`, `--os-text-scale`, see `lib/page-environment.ts`), and
  `--window-*` for the size without the keyboard, which picks the shell, so
  typing never changes it. The bars take the page's window tone through
  `set_window_look`. `configChanges` keeps turning and text or display size
  from starting the page anew. Back closes an open dialog, menu or search
  first (`useBackCloses`), and on the first page it is Android's own.

## Build and release

- The project is `src-tauri/gen/android`, which `tauri android init` wrote
  once and git keeps, and `tauri.android.conf.json` holds what a phone build
  changes. The phone app
  is `org.vaultime.app`, which never changes once published. The desktop
  keeps `com.vaultime.app`, the name of its data folders and keyring entries.
- `scripts/android-build.sh [target ...]` builds the APK in Docker into
  `dist-android/` (aarch64 by default, x86_64 for the emulator), as the Tauri
  CLI on Windows needs Developer Mode, one APK per target from the same
  build. The core's library goes in compressed, which
  keeps the phone APK under the 30 MB some stores take, and the build runs
  the Kotlin tests in `app/src/test`, so Kotlin logic that needs no phone
  sits in plain functions they reach. `packaging/android/smoke-test.sh`
  starts an APK with adb. CI clippy-checks the core for
  `aarch64-linux-android` and runs the APK in the emulator, including a
  cloud backup against a server with a certificate of its own, and a release
  runs its own APKs there the same way before it publishes them
  (`.github/actions/android-emulator`). Both build with Gradle set up by
  `.github/actions/gradle`, whose init script puts Google's mirror of Maven
  Central first, as Maven Central turns busy shared runners away, and keeps
  the build files as F-Droid and local builds read them. It restores the
  newest entry of what Gradle downloaded, which CI saves from main only
  after a build that passed, under a key that names the downloads.
- A release signs with the key at `VAULTIME_ANDROID_KEYSTORE`, which the
  release workflow takes from its secrets and needs for a tag, and a build
  without it with the debug key. A new key makes players uninstall, so the
  release key never changes. The SHA-256 digest of its certificate is
  pinned in `packaging/android/release-certificate-sha256.txt`, and
  `packaging/android/check-signer.sh` refuses an APK signed by any other
  before a release publishes it.
