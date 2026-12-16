Rules for `apps/desktop/src-tauri/gen/android/`, the Android project. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

## Window

- The window draws edge to edge. `PageEnvironment.kt` keeps the page clear
  of the bars, the cutout and the keyboard and tells it the rest as CSS
  variables before its scripts run (`lib/page-environment.ts`), with
  `--window-*` for the size without the keyboard, which picks the shell,
  so typing never changes it. `configChanges` keeps turning and text or
  display size from starting the page anew.

## Manifest and work in the background

- None of the work in the background uses expedited work or a foreground
  service, so the manifest keeps removing FOREGROUND_SERVICE.
- Each run of the worker hands the pass a stop flag of its own.
- A copy of the usage journal that brought play, the daily one's too,
  leaves a note that the play waits (`WaitingPlay`), and the hourly worker
  runs the pass while it is there. A pass clears only the note of the copy
  it was handed, and only once it handed the play on (`PassGate.handedOn`),
  so play from the way reaches a PC at home once the phone is back.
- WorkManager runs a periodic work an interval after its last run by the
  wall clock, so the window's start and a set of the clock start a periodic
  work anew whose next run lies more than two intervals off (`Periodic`),
  which only a clock set back since leaves.

## Build

- The project is `src-tauri/gen/android`, which `tauri android init` wrote
  once and git keeps.
- The release build reads only its own keep rules and the generated ones,
  so a class that JNI reaches needs a rule in `proguard-rules.pro`.
- Gradle takes the Kotlin half of the certificate checks at the version
  `Cargo.lock` names.
- The core's library goes in compressed, which keeps the APK under the 30
  MB some stores take. The build runs the Kotlin tests in `app/src/test`,
  so Kotlin logic that needs no phone sits in plain functions they reach.
- `scripts/android-build.sh` runs that build in Docker, on Windows too,
  and its header names the targets it takes.
