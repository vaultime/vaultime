---
paths:
  - "apps/desktop/src-tauri/src/tracking/**"
  - "apps/desktop/src-tauri/src/platform/**"
  - "apps/desktop/src-tauri/src/discovery/**"
  - "apps/desktop/src-tauri/src/desktop.rs"
  - "packaging/macos/**"
---

# Tracking

## Activity and macOS

- Activity: Windows reads the foreground window and idle time through Win32,
  Linux through x11rb (XWayland included) or GNOME's idle monitor over D-Bus
  on Wayland, with a CPU heuristic as the fallback, and macOS through AppKit
  and Quartz, which ask for no permission. Controllers count as activity:
  XInput and Raw Input HID reports on Windows (with the layouts Steam
  switches its, PlayStation and Switch controllers to, only Generic Desktop's
  controller usages, so Steam controllers open by device path), evdev on
  Linux, and GameController's extended gamepads on macOS 11.3 and later, read
  on the main queue only. Never open keyboards or mice directly.
- A Mac holds an `NSProcessInfo` activity while Vaultime runs, so App Nap
  never slows the tracker's ticks. An observer of AppKit's activation reports
  keeps the front app for the tracker. A start from the login item launches as
  a background app, which macOS never activates, and turns into a regular app
  first thing in `setup`, before anything shows. Settings reads the login
  item's state through `SMAppService`. Vaultime takes macOS 13.3 or later
  (`minimumSystemVersion`), the first whose WebKit draws Tailwind 4, and a
  test keeps the platforms page the same. The menu bar of a Mac is Tauri's own
  with Settings added to the app menu (`app_menu` in `desktop.rs`), which
  sends the page `OPEN_SETTINGS_EVENT`.
- Apple signs only the apps of its paid program, so the release signs the
  Mac app and its disk image with a certificate of Vaultime's own, made once
  by `packaging/macos/make-certificate.sh` and kept in the secrets
  `MACOS_CERTIFICATE_BASE64` and `MACOS_CERTIFICATE_PASSWORD`, which a tag
  needs. `packaging/macos/signing-keychain.sh` puts it in a keychain of the
  runner, as Tauri's own import takes only certificates Apple issued, and
  the bundler signs with the identity `APPLE_SIGNING_IDENTITY` names, while
  a local build stays ad hoc. The app's designated requirement names the
  certificate, and `packaging/macos/check-signer.sh` refuses a Mac app
  signed by any other than the one pinned in
  `packaging/macos/release-certificate-sha256.txt`, as macOS would take it
  for another app, so the certificate never changes. A manual run without
  the secrets signs with a throwaway certificate made the same way, which
  only that run's check takes.

## Clock and timeline

- Count durations by the monotonic clock and place them by the wall clock.
  Each tick measures the wall clock against the clock that counts through
  sleep, or the monotonic clock where that does not read. A step past
  `CLOCK_STEP_RECORD_MS` and `CLOCK_DRIFT_PPM` of the tick, or small ones
  that add up past that for the session's time so far, goes into the
  session as a `clock_step`, in one write with the checkpoint before it,
  and one past that for a pause into its `tracking_gap`. The session
  stays Local while its noted steps move its clock by
  `CLOCK_OFFSET_MAX_MS` or less in all, a limit its start names,
  and a monotonic clock that runs ahead of the clock that counts through
  sleep flags it. A session ends by that clock, so no step no event notes
  reaches its end. The chain check repeats that judgement from the events
  of a session whose start names the limit (`integrity/clock_steps.rs`).
  A flag of an older clock check stays, and the core works out from the
  checkpoints how far the clock moved there (`EarlierClockCheck`).
- A PC session pins where it began on the PC's own timeline in its start
  (`timeline::Place`): the start of the PC, the machine it ran on and the
  time since by the clock that counts through sleep. The start is a keyed
  hash of the name its system gives it with the ids of the PC and of the
  machine (`timeline::boot_key`), so that name never leaves the PC, not
  even one that only counts the starts, and the machine a keyed hash of
  those ids (`timeline::machine_key`). Its checkpoints, `clock_step` and
  `tracking_gap` events carry the reading too, each as of its tick, and
  where the clock or the id of the machine does not read, there is none.
