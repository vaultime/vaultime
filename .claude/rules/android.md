---
paths:
  - "apps/desktop/src-tauri/gen/android/**"
  - "apps/desktop/src-tauri/src/phone/**"
  - "apps/desktop/src-tauri/src/logs/**"
  - "apps/desktop/src-tauri/tauri.android.conf.json"
  - "apps/desktop/src/lib/page-environment.ts"
  - "packaging/android/**"
  - "scripts/android-build.sh"
  - ".github/actions/{android-emulator,gradle}/**"
  - ".github/workflows/{release,ci}.yml"
---

# Android

The Android shell, its build and its release. The docs of `phone/`,
`PageEnvironment.kt`, `scripts/android-build.sh` and the actions in
`.github/actions` hold how each step works.

## The Android window

- The window draws edge to edge. `PageEnvironment.kt` keeps the page clear
  of the bars, the cutout and the keyboard and tells it the rest as CSS
  variables before its scripts run (`lib/page-environment.ts`), with
  `--window-*` for the size without the keyboard, which picks the shell, so
  typing never changes it. The bars take the page's window tone through
  `set_window_look`. `configChanges` keeps turning and text or display size
  from starting the page anew.

## Work in the background

- Work in the background runs in the app's process: `PhoneSyncWorker` and
  the daily `UsageJournalWorker` copy through `JournalCopy`, and the pass
  takes the core the window opens through `phone/shared.rs`, whose
  `core.lock` refuses a second process. None of it uses expedited work or
  a foreground service, so the manifest keeps removing FOREGROUND_SERVICE.
  Only the window sets ndk-context, once in a process, so a process the
  worker started has none, and nothing but the window's start reads it
  (a test in `phone/mod.rs` finds every reader): `phone::android::prepare`
  keeps the VM and the application's context, which the credential
  store's writes check their file through, and sets up again what failed.
  Each run of the worker hands the pass a stop flag of its own. The release
  build reads only its own keep rules and the generated ones, so a class
  that JNI reaches needs a rule in `proguard-rules.pro`.
- The window and the pass log through one logger of the process, which
  whichever starts first sets (`logs::attach`), into the files the log
  plugin names and to logcat, and the plugin is built without a logger.
  Game Mode takes the same logger with the desktop's lines, so a change
  to `logs/` is checked for both.

## Build and release

- The project is `src-tauri/gen/android`, which `tauri android init` wrote
  once and git keeps, and `tauri.android.conf.json` holds what a phone
  build changes. The phone app is `org.vaultime.app`, which never changes
  once published. The desktop keeps `com.vaultime.app`, the name of its
  data folders and keyring entries.
- `scripts/android-build.sh [target ...]` builds the APK in Docker into
  `dist-android/` (aarch64 by default, x86_64 for the emulator), as the
  Tauri CLI on Windows needs Developer Mode. The core's library goes in
  compressed, which keeps the APK under the 30 MB some stores take. The
  build runs the Kotlin tests in `app/src/test`, so Kotlin logic that needs
  no phone sits in plain functions they reach.
  `packaging/android/smoke-test.sh` starts an APK with adb.
- A build for an app store never offers updates from the website, which
  stores forbid. The feature `google-play` names the store
  (`updates::STORE`), so the app leaves its updates to it, and CI
  clippy-checks the core with it too. `build.sh --play` builds the app
  bundle Google Play takes with it. A release builds that bundle beside the
  APKs, signed with the same key, which Play App Signing keeps, so installs
  from Play and the website update each other. It keeps it as the run's
  artifact `google-play-bundle`, never on the website, and starts the APK
  Play would make of it (`packaging/android/bundle-apk.sh`) in the emulator.
- CI clippy-checks the core for `aarch64-linux-android` and runs the APK in
  the emulator, including a cloud backup against a server with a
  certificate of its own, and a release runs its own APKs there before it
  publishes them (`.github/actions/android-emulator`). Gradle is set up by
  `.github/actions/gradle`, which puts Google's mirror of Maven Central
  first for CI alone.
- A check that ends Vaultime's process kills it through su, as Android
  ends a cached process. `am kill` notes an end the user asked for, which
  WorkManager takes for a force stop: the next process cancels every job
  and schedules it anew, a job forced to start it included.
- A release signs with the key at `VAULTIME_ANDROID_KEYSTORE`, which the
  release workflow takes from its secrets and needs for a tag, and a build
  without it with the debug key. A new key makes players uninstall, so the
  release key never changes. Its certificate's SHA-256 digest is pinned in
  `packaging/android/release-certificate-sha256.txt`, and
  `packaging/android/check-signer.sh` refuses an APK or bundle signed by
  any other before a release publishes it.
