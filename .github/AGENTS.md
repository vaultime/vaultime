Rules for `.github/`, CI, the release and their actions. They add to the root `AGENTS.md`.

## Release

- `server-image.yml` publishes the server image to GHCR for x86 and ARM
  when the release runs it for a tag, once the checks and the app builds
  passed, or as `edge` by hand.
- The secrets `MACOS_CERTIFICATE_BASE64` and `MACOS_CERTIFICATE_PASSWORD`
  keep the Mac signing certificate and a tag needs them. A manual run
  without the secrets signs with a throwaway certificate, which only that
  run's check takes.
