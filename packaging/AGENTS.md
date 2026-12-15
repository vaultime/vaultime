Rules for `packaging/`, build images, smoke tests and store manifests. They add to the root `AGENTS.md`.

## macOS

- The release signs the Mac app and its disk image with a certificate of
  Vaultime's own (`packaging/macos/make-certificate.sh`). The app's
  designated requirement names the certificate, and macOS would take an
  app signed by another for another app, so the certificate never changes
  and `check-signer.sh` refuses a Mac app signed by any other than the one
  pinned in `release-certificate-sha256.txt`.
