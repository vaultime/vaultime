Rules for `.github/`, CI, the release and their actions. They add to the root `AGENTS.md`.

## Release

- `server-image.yml` publishes the server image to GHCR for x86 and ARM
  when the release runs it for a tag, once the checks and the app builds
  passed, or as `edge` by hand.
