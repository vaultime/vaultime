Rules for `packaging/`, build images, smoke tests and store manifests. They add to the root `AGENTS.md`.

## macOS

- The release signs the Mac app and its disk image with a certificate of
  Vaultime's own (`packaging/macos/make-certificate.sh`). The app's
  designated requirement names the certificate, and macOS would take an
  app signed by another for another app, so the certificate never changes
  and `check-signer.sh` refuses a Mac app signed by any other than the one
  pinned in `release-certificate-sha256.txt`.

## Android

- A check that ends Vaultime's process kills it through su, as Android
  ends a cached process. `am kill` notes an end the user asked for, which
  WorkManager takes for a force stop: the next process cancels every job
  and schedules it anew, a job forced to start it included.
- A new key makes players uninstall, so the release key never changes. Its
  certificate's SHA-256 digest is pinned in
  `packaging/android/release-certificate-sha256.txt`, and
  `packaging/android/check-signer.sh` refuses an APK or bundle signed by
  any other before a release publishes it.

## winget

- `scripts/winget-manifest.sh <version>` points `packaging/winget` at a
  published release, and `winget validate --manifest packaging/winget`
  checks it.
