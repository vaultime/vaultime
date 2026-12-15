Rules for `apps/desktop/`, the app. They add to the root `AGENTS.md`.

## Running the app

- `npm run tauri dev` starts the app. A debug build keeps its cloud sign-in
  and its pairings apart from an installed Vaultime, while both read one
  data folder with its ledger key and sync folder key.
- A debug build shares the identifier, so the single instance plugin hands
  its start to an installed Vaultime that runs, and the other way round.

## Frontend checks

- Logic tests (`*.test.ts`) run in six time zones with a German locale
  (`vitest.config.ts`), except files whose code reads no clock
  (`ZONE_FREE`). Logic tests share one module cache: a test that mocks a
  module imports it and the code under test after `vi.resetModules()` and
  resets in `afterEach`, as `platform.test.ts` does, or the next file
  imports the mocked copies.

## Commands

- `VITE_MOCK_IPC=1 npx vite build --outDir dist-mock` and
  `npx vite preview --outDir dist-mock` show the UI with sample data, and
  `bash ../../scripts/ui-screenshots.sh <folder> [page ...]` captures
  pages. Addresses add cases to the sample data: `?copies=1` a phone that
  read play twice and corrected play a restore left open,
  `?palette=1&search=<words>` the palette with those words typed in,
  `?began=19` a history that begins on that day of last month, and
  `?clock=2026-12-03T20-30` the preview's clock at that local time.
- `bash ../../scripts/layout-check.sh` measures every sample page and every
  popup of `layout/popups.ts` and fails for each rule of `layout/probe.ts`
  on the desktop and on Android alike. A deliberate case follows New pages
  and popups in `apps/desktop/src/AGENTS.md`.
