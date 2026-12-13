---
paths:
  - "apps/desktop/src/**"
  - "apps/desktop/layout/**"
  - "apps/desktop/public/**"
  - "apps/desktop/index.html"
  - "docs/site/**"
  - "scripts/{build-site.py,ui-screenshots.sh,layout-check.sh}"
---

# Pages

## Platforms on pages

- Pages tell builds apart by `PHONE` and `MAC` in `lib/platform.ts` and ask
  `CAN` what a build can do: a phone picks no folders or programs
  (`CAN.useFiles`) but saves and opens single files through Android's
  picker (`CAN.saveFiles`, `saveFile` and `openFile` in `lib/platform.ts`,
  copied through its cache by `phone/documents.rs`), so a backup also
  travels as one zip file that every device restores (`backup/packed.rs`).
- Pages call the device they run on `DEVICE`, the core's messages
  `device!()`: a PC, a Mac or a device on Android. Devices in general or the
  other ones are `ANY_DEVICE` and `any_device!()`: a PC on a desktop, a
  device on Android. A test fails for a page that says PC itself.
- Pages take system calls from `lib/platform.ts` and core calls from
  `lib/tauri.ts`, never from `@tauri-apps` directly (ESLint checks it).
  jsx-a11y checks accessibility, and a deliberate exception gets an inline
  `eslint-disable-next-line` with its reason after `--`. A group of
  choices drawn as `role="radio"` buttons uses `RadioGroup`, which gives
  them the arrow keys, while native radio inputs bring their own.
- On Android, Back closes an open dialog, menu or search first
  (`useBackCloses`), and on the first page it is Android's own.

## Play time on pages

- The core works out every time a page shows (`playtime.md`). Every count
  of sessions, in the journal, the stats and the library, takes those that
  are play (`countsAsPlay` reads the flag), and pages sum, pick, count and
  size by counted time. No page sums `record_*`. A line shows its counted
  time with a note for each part that counts elsewhere, and the correction
  dialog shows the record.
- Pages put a game's part beside a bar and in every share or "most of it",
  through `lib/shares.ts`, quote the game played most by the part it ranks
  by (`rankedPart`), show a game's own time only where they say how long it
  ran, and name no hidden top game where hidden games stay out.

## UX

- **Type.** Mona Sans wide and heavy for titles (`font-display`, 125 %
  width, 760): page titles 28px, the hero titles of Home and game pages 66px
  (52px under 1280px), section titles 18px. Newsreader for sentences about
  play (`font-prose`). Geist for interface text, with tabular figures for
  durations, counts and stats and smaller units in big numbers. Geist Mono
  only for running clocks, times of day, chart hours, codes and paths.
  Durations read "4h 05m", "142h", "40m". Labels are small and in sentence
  case (`label-small`), never spaced capitals.
- **Sizes** come from the named scale in `index.css` (like `text-ui` and
  `text-meta`) and Tailwind's `text-xs` to `text-2xl`, never pixel classes,
  and `TEXT_SIZES` in `lib/utils.ts` tells `cn` the names. Only sizes bound
  to one drawing stay in pixels. Text grows with the phone's text size and
  with the desktop's from Settings, Appearance (`--app-text-scale`, set
  before the first paint by `theme-boot.js`), as `--body-growth`, sentences
  about play and titles at half the rate (`--display-growth`). Spacing and
  boxes keep their size. Nothing on a phone is smaller than fine print
  (`text-fine`, 11px): chart ticks take its size on a touch screen, and the
  units of big numbers never go below it.
- **Surfaces.** Panels (`panel`) and cards with a faint 1px inner line and
  hairline rules, no glows. No live blurs, which a PC without a graphics chip
  works out again on every repaint: art is blurred once into a canvas
  (`StillBlur`), and controls over the page take a fuller see-through fill.
- **Controls** share one system: buttons 34px high with 8px corners and a
  faint fill, segmented choices (`segmented`, `segment`) and square step
  buttons. Under a coarse pointer every control takes a 48px touch through
  its `::after` (`--touch-target`) without changing its drawn size, so a
  control never clips its content and shortens its text in a span inside,
  and
  fields, slider tracks, list rows and controls that stand close are 48px,
  so no touch box reaches over a neighbor. A dialog sits in the middle, one
  whose content grows takes `grows` and sits near the top, and its footer
  sticks to its foot.
- **Color** comes only from the tokens in `index.css`, which `lib/theme.ts`
  derives for the chosen look (like `--accent` and `text-accent`), never
  loose hex values. The default look is lit by the game in front: the one a
  page is about, else the one picked for the other pages, else the one
  playing, else the one played last. Its art fills the window behind
  see-through panels, dimmed where it would hide text, and the accent, the
  color of active time, takes its strongest color, a light grey without one.
  The ground is graphite, a step above black. The window frame and the tray
  icon match the page while it is seen, and Home's game while the window
  waits in the tray. Game pages take a tint from their cover. Players can
  pick light mode, another ground tone, a fixed accent, a picture of their
  own or no background. More contrast, from Android or
  `prefers-contrast: more`, brings faint text and lines nearer the text,
  fills panels in front of art and dims the art.
- **Shell**, like a music player: the rail, the page and the live bar are
  panels on the darker window tone. The rail lists Home, Journal and Stats,
  the library, the games played last, and Cloud and Settings at its foot. A
  bar over the page holds back, forward and the search that opens the Ctrl+K
  palette, and on a phone's touch screen back and forward are Android's
  gesture and the shortcut shows only with a mouse. The live bar takes a wash
  of the running game's colors. A phone sees no game run, so its read status
  says up to when the usage history is counted, and its live bar only times
  play away (`CompactTimerBar` in the compact shell).
- **Window classes** follow the window, never the device, and a page keeps
  its place and state across them. Back and forward return to where a page
  was left (`ScrollPlaces`). Compact, narrower than 600 or lower than 480
  CSS pixels (`useCompactWindow`), has tabs for Home, Journal, Stats and
  Library (`TABS` in `places.ts`), which give way to the keyboard, and an app
  bar with Up on pages opened from a tab, the page title once it scrolled
  away, a search that fills the window, and the rail's foot with Cloud and
  Settings on the pages of the tabs. A tab returns to its page or takes
  another's place so back leads Home (`useTabPlaces`, `useTabLink`). Medium,
  600 to 839 pixels wide (`useWindowClass`), has the narrow rail. The window
  opens at a preset size unless the player picks Free, so pages are laid out
  down to 1024x640 and work in a free window down to 900x600. Side margins
  come from `--gutter`.
- **Narrow boxes** change a part's shape, decided by the box measured against
  its text (`em` or `useTextWidth`), so a larger text size changes it too:
  the year's days become month calendars, journal and session rows
  (`EntryRow`) put the time over the sentence, settings put a wide control
  under its label, a row of choices scrolls as a `strip`, and a title row
  wraps. Rows keep a least height, never a fixed one, and pixel caps grow
  with `--body-growth`.
- **Words.** Write about play in plain sentences ("A long evening in Elden
  Ring"), not tables, like a journal, with wording that varies from session
  to session but stays the same for each. Show integrity state clearly
  without exaggerated security claims.
- **Marks.** Each game gets a journal mark in its art's main color, grey for
  black, white or grey art, both colors for art with two strong ones. A game
  whose first color looks like another of the week or the accent takes its
  second, and a color shifts only when neither fits. Its title in entries
  takes its mark.
- **Logo**: clock hands at five past eleven forming a V inside a rounded
  vault frame, in the accent, with the pivot in the text color inside a ring
  cut from the hands, icons on a graphite tile. The logo files use the grey
  accent and the website its own. The wordmark is Mona Sans 700 at full width
  (`font-wordmark`), outlined by `scripts/build-brand.py`, and lockups keep
  the app's proportions. The tray icon takes the window's accent, and a Mac's
  menu bar the mark alone as a template image. The window's own icon stays
  the bundled logo. A Mac's icon puts its tile on Apple's 824 in 1024 grid
  (`vaultime-icon-macos.svg`).
- **The website** (`docs/site`) uses the app's fonts, graphite tokens and
  class names and is lit by Velvet Static, the made-up game of its
  screenshots, whose cover gives its accent by the app's rule. A guide takes
  the color of its picture the same way.

## Frontend checks

- Tests live next to the code, those of the release scripts as
  `scripts/*.test.mjs` for `node --test`. Logic tests (`*.test.ts`) run in
  six time zones with a German locale (`vitest.config.ts`) so local and UTC
  mix-ups fail, except files whose code reads no clock (`ZONE_FREE`), which
  run in one. Component tests (`*.test.tsx`) render with Testing Library in
  happy-dom and run in one time zone. Logic tests share one module cache: a
  test that mocks a module imports it and the code under test after
  `vi.resetModules()` and resets in `afterEach`, as `platform.test.ts` does,
  or the next file imports the mocked copies.
- A new page takes its route in `features/shell/pages.tsx`, its place in
  `features/shell/places.ts` and an entry in `dev/sample-pages.ts`.
  `App.test.tsx` opens every route on the sample data of `dev/mock-ipc.ts`
  and fails on a logged error or a route that list leaves out.
- `VITE_MOCK_IPC=1 npx vite build --outDir dist-mock` and
  `npx vite preview --outDir dist-mock` show the UI with sample data, and
  `bash ../../scripts/ui-screenshots.sh <folder> [page ...]` captures pages.
  The landing page's demo (`/demo`, `VITE_DEMO=1`, built by
  `scripts/build-site.py`) shows made-up games only, needs no files, other
  PCs, internet or system, and leaves no request outside its folder: a
  control that needs one shows only when `CAN` allows it, and only the
  demo's router reads `DEMO`.
- `bash ../../scripts/layout-check.sh` runs the layout checks of `layout/`.
  `layout/probe.ts` measures every sample page and every popup of
  `layout/popups.ts` in Edge, WebKit and as the Android app in Chromium,
  across the window presets, the text sizes, and phone, tablet, foldable and
  Chromebook sizes by touch or mouse, a menu also as it stays open while the
  window changes, and walks every page with Tab. It fails for overflow, also
  of a page a phone zooms out to fit, which it measures against the size it
  asked for, clipped or overlapping text, text shortened in a control or
  in text marked `data-layout-whole` (like a tab's label), edges a pixel
  apart, icons off center, sentences about play with room for over 75
  characters a line or, below display size, under 20 at the default text
  size, touch targets under 48 dp, hover-only controls, text below fine
  print, which an exception may keep smaller down to 9 pixels
  (`TINY_TEXT_FLOOR_PX`), stops without visible focus, and from 840 pixels
  wide, fields and
  buttons over 640 pixels. Android findings fail as the desktop's do
  (`PHONE_GATE` and `TABLET_GATE` in `layout/pages.ts`). A deliberate case
  carries `data-layout-allow="<rule> -- <reason>"`, never for line length. A
  test fails for a file that draws more popups than the list opens. Each
  engine runs where it draws text as the app does, so the Linux passes run
  in Playwright's image through Docker, whose tag a test keeps at the
  Playwright of `package-lock.json`.
