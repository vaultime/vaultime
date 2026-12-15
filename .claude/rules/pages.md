---
paths:
  - "apps/desktop/src/**"
  - "apps/desktop/layout/**"
  - "apps/desktop/public/**"
  - "apps/desktop/index.html"
  - "docs/site/**"
  - "scripts/{build-site.py,ui-screenshots.sh,layout-check.sh}"
  - "apps/desktop/*.{ts,js,json}"
  - "scripts/build-brand.py"
  - "assets/**"
  - "apps/desktop/src-tauri/src/{main_thread,tray,webview_process,window_look,window_paint,window_rebuild}.rs"
---

# Pages

The pages, their design system, their tests and the website.

## Platforms on pages

- Pages tell builds apart by `PHONE` and `MAC` in `lib/platform.ts` and ask
  `CAN` what a build can do: a phone picks no folders or programs
  (`CAN.useFiles`) but saves and opens single files through Android's
  picker (`CAN.saveFiles`, `saveFile` and `openFile` in `lib/platform.ts`),
  so a backup also travels as one zip file that every device restores
  (`backup/packed.rs`).
- Pages read and save settings only through `SETTINGS` in
  `lib/settings.ts`, which reads each stored text as the core does, and a
  test keeps its keys the same as those the page may change.
- Pages take system calls from `lib/platform.ts` and core calls from
  `lib/tauri.ts`, never from `@tauri-apps` directly (ESLint checks it).
  jsx-a11y checks accessibility, and a deliberate exception gets an inline
  `eslint-disable-next-line` with its reason after `--`. A group of
  choices drawn as `role="radio"` buttons uses `RadioGroup`, which gives
  them the arrow keys, while native radio inputs bring their own.
- On Android, Back closes an open dialog, menu or search first
  (`useBackCloses`), and on the first page it is Android's own.

## The window

- The window and its webview take the window tone of the page from the
  first frame: `backgroundColor` in the config holds the default look's,
  which a test keeps, and `window_look` paints the look the page tells the
  core, so no window shows white before its page drew.
- While the window waits in the tray its webview is hidden too, so the page
  draws and polls nothing. Every show the player asks for goes through
  `tray::show_main_window` with its `ShowCause`, which the log names, so a
  window that opened by itself says what opened it. It wakes the webview
  first and, on Windows, shows the window once the page said it painted
  (`usePaintReport`, `window_paint`), at most `WINDOW_PAINT_WAIT_MS`. A page
  that paints later still answers, and the log keeps how long it took, as a
  warning after the run's first show, which loads the page. WebKit draws
  nothing in a hidden window, so macOS and Linux show it at once.
- A window that starts out of sight on Windows, at a start in the tray or
  built again there, keeps its webview awake at the normal memory target
  until the page said it painted its first frame, at most
  `START_PAINT_WAIT_SECS`, and only then rests
  (`tray::rest_after_first_paint`, `Way::Away`), so a show after a page that
  drew in that time never waits for the first frame of a run, which a busy
  login holds up. One that did not rests without it, and the next show waits
  for that frame as ever. The core's answer says the page paints out of
  sight (`WindowWait`), so `usePageVisible` holds it out of sight, on
  Windows (`PAINTS_HIDDEN`) also until the core answered, and nothing runs
  as if the window showed. A show meanwhile is a show of its own, which asks
  the page again (`WINDOW_WAIT_EVENT`). The page asks once more once it
  listens, as the event may come before that, and takes only the answer to
  its newest question. The log says how long the first frame took or that
  the wait ran out.
- A page whose process ended loads again (`webview_process`), on a Mac
  through Tauri's `on_web_content_process_terminate`, without showing a
  window that was in the tray. On Windows one that stopped answering does
  when it has not run a script `PAGE_UNRESPONSIVE_RELOAD_SECS` after
  `WebView2`'s report, which may come only once. After `PAGE_RELOADS_MAX`
  reloads in `PAGE_RELOAD_SPAN_SECS` it waits for the next show.
- A WebView2 whose main process failed gets the window built again
  (`window_rebuild`, Windows only) as it stood, at its place and size: in
  the tray, minimized, or shown once painted behind the window in use
  without the focus (`show_in_place`), in front only when the player opened
  it meanwhile or it was opening. A maximized one comes back maximized:
  shown minimized without the focus first, it takes its maximized place
  again without the focus too, where Tauri's later maximize finds it. Behind
  a window of an app that runs as administrator, one that stays on top or
  the desktop it goes to `HWND_TOP`, which Windows keeps behind the window
  in use. The look is painted on the build thread, as `window_look::redraw`
  never runs on the main thread once the page runs: a redraw the page asked
  for holds the look while drawing the tray icon waits for that thread. One
  build runs at a time, rebuilds count with the reloads (`may_rebuild`), a
  failure of the old window that goes counts nothing, a new window is
  watched as soon as it is built and goes again when it fails before it came
  back, a show or a put-away of the player meanwhile wins, and a close that
  quits is never held up (`note_quit`).
- On a desktop the window's thread runs the window, the tray and every
  command that is not async, so `main_thread` watches it there, as Android
  runs such commands on the webview's thread: a probe every
  `MAIN_THREAD_PROBE_SECS` that ran past `MAIN_THREAD_STALL_WARN_MS` goes
  into the log with how long and from when, and while it lasts, and a
  command that held it past `MAIN_THREAD_COMMAND_WARN_MS` by its name and
  time, never its arguments or answer. Both leave out time the PC slept.

## Play time on pages

- The core works out every time a page shows (`apps/desktop/src-tauri/src/playtime/AGENTS.md`). Every count
  of sessions, in the journal, the stats and the library, takes those that
  are play (`countsAsPlay` reads the flag), and pages sum, pick, count and
  size by counted time. No page sums `record_*`. A line shows its counted
  time with a note for each part that counts elsewhere, and the correction
  dialog shows the record.
- Pages put a game's part beside a bar and in every share or "most of it",
  through `lib/shares.ts`, quote the game played most by the part it ranks
  by (`rankedPart`), show a game's own time only where they say how long it
  ran, and name no hidden top game where hidden games stay out.

## Lines and notes

- A copy of a phone's play that counts nothing has no line of its own, so
  every place that shows a line's note shows the notes of the copies of
  its game folded into it after it, read only (`foldedNotes`), as copies
  fold by the phone's app, which can stand for two games. Only a line's
  own note can be changed.
- A page sends the player to a session's line by `/journal?session=<id>`,
  which opens the line's week, and a folded copy goes to its line.
- A search over text the pages hold folds it through `lib/search.ts`, once
  per opening and never per key, so its marks land on the letters shown.
  The palette leaves out the notes of hidden games and of copies no line
  of their game shows, and dates and sorts a note by the line that shows
  it.
- Home's row comes from `lib/pick-up.ts`: games in progress first, each by
  the later of its last play and its launcher's last played day from an
  import, and never a Finished or Dropped game.
- Under a cover on Home, the game's last session that ended shows its
  note, or else reads as its line in the journal (`describeSession` with
  the core's `before`), with its time through `partAmount`, which never
  breaks a time across lines.

## Design

Premium and image-rich while open. Never ship stock component styling.

- **Type.** Mona Sans wide and heavy for titles (`font-display`, 125 %
  width, 760): page titles 28px, the hero titles of Home and game pages
  66px (52px under 1280px), section titles 18px. Newsreader for sentences
  about play (`font-prose`). Geist for interface text, with tabular figures
  for durations, counts and stats and smaller units in big numbers. Geist
  Mono only for running clocks, times of day, chart hours, codes and paths.
  Durations read "4h 05m", "142h", "40m". Labels are small and in sentence
  case (`label-small`), never spaced capitals.
- **Sizes** come from the named scale in `index.css` (like `text-ui` and
  `text-meta`) and Tailwind's `text-xs` to `text-2xl`, never pixel classes,
  and `TEXT_SIZES` in `lib/utils.ts` tells `cn` the names. Only sizes bound
  to one drawing stay in pixels. Text grows with the phone's text size and
  with the desktop's (`--app-text-scale`) as `--body-growth`, sentences
  about play and titles at half the rate (`--display-growth`). Spacing and
  boxes keep their size. Nothing on a phone is smaller than fine print
  (`text-fine`, 11px): chart ticks take its size on a touch screen, and the
  units of big numbers never go below it.
- **Surfaces.** Panels (`panel`) and cards with a faint 1px inner line and
  hairline rules, no glows. No live blurs, which a PC without a graphics
  chip works out again on every repaint: art is blurred once into a canvas
  (`StillBlur`), and controls over the page take a fuller see-through fill.
- **Controls** share one system: buttons 34px high with 8px corners and a
  faint fill, segmented choices (`segmented`, `segment`) and square step
  buttons. Under a coarse pointer every control takes a 48px touch through
  its `::after` (`--touch-target`) without changing its drawn size, so a
  control never clips its content and shortens its text in a span inside,
  and fields, slider tracks, list rows and controls that stand close are
  48px, so no touch box reaches over a neighbor. A dialog sits in the
  middle, one whose content grows takes `grows` and sits near the top, and
  its footer sticks to its foot.
- **Color** comes only from the tokens in `index.css`, which `lib/theme.ts`
  derives for the chosen look (like `--accent` and `text-accent`), never
  loose hex values. The default look is lit by the game in front, whose art
  fills the window behind see-through panels, and the accent, the color of
  active time, takes its strongest color. The ground is graphite, a step
  above black. More contrast, from Android or `prefers-contrast: more`,
  brings faint text and lines nearer the text, fills panels in front of art
  and dims the art.
- **Shell**, like a music player: the rail, the page and the live bar are
  panels on the darker window tone. The rail lists Home, Journal and Stats,
  the library, the games played last, and Cloud and Settings at its foot,
  and a bar over the page holds back, forward and the search that opens
  the Ctrl+K palette. A phone sees no game run, so its read status says up
  to when the usage history is counted, and its live bar only times play
  away (`CompactTimerBar`).
- **Window classes** follow the window, never the device, and a page keeps
  its place and state across them (`ScrollPlaces`). Compact, narrower than
  600 or lower than 480 CSS pixels (`useCompactWindow`), has tabs for Home,
  Journal, Stats and Library (`TABS` in `places.ts`, `useTabPlaces`,
  `useTabLink`) and an app bar. Medium, 600 to 839 pixels wide
  (`useWindowClass`), has the narrow rail. Pages are laid out down to the
  1024x640 preset and work in a free window down to 900x600. Side margins
  come from `--gutter`.
- **Narrow boxes** change a part's shape, decided by the box measured
  against its text (`em` or `useTextWidth`), so a larger text size changes
  it too. Rows keep a least height, never a fixed one, and pixel caps grow
  with `--body-growth`. Prose wraps only where its box holds 20 characters
  of its type at the default size, and stays on one line in a narrower
  one, as under Home's covers by container queries in `ch` and px.
- **Words.** Write about play in plain sentences ("A long evening in Elden
  Ring"), not tables, like a journal, with wording that varies from session
  to session but stays the same for each. Show integrity state clearly
  without exaggerated security claims.
- **Marks.** Each game gets a journal mark in its art's main color, grey
  for black, white or grey art, both colors for art with two strong ones. A
  game whose first color looks like another of the week or the accent takes
  its second, and a color shifts only when neither fits. Its title in
  entries takes its mark.
- **Logo**: clock hands at five past eleven forming a V inside a rounded
  vault frame, in the accent, with the pivot in the text color inside a
  ring cut from the hands, icons on a graphite tile. The wordmark is Mona
  Sans 700 at full width (`font-wordmark`), outlined by
  `scripts/build-brand.py`. The tray icon takes the window's accent, and the
  window's own icon stays the bundled logo.
- **The website** (`docs/site`) uses the app's fonts, graphite tokens and
  class names and is lit by Velvet Static, the made-up game of its
  screenshots, whose cover gives its accent by the app's rule. A guide
  takes the color of its picture the same way. Its landing page draws the
  launcher marks of `launcher-marks.json` like the rail. A launcher whose
  owner allows no such use of its logo gets a plain symbol in lines from
  `launcher-symbols.json` there and in the rail, never a likeness of the
  logo. Pictures that explain the app, like the bar of the three kinds of
  time, are built once by `scripts/build-site.py` for the landing page
  and the docs alike. Its line icons come from `docs/site/icons.json`,
  which `scripts/site-icons.mjs` writes from the app's icon set.

## Frontend checks

- Logic tests (`*.test.ts`) run in six time zones with a German locale
  (`vitest.config.ts`) so local and UTC mix-ups fail, except files whose
  code reads no clock (`ZONE_FREE`). Component tests (`*.test.tsx`) render
  with Testing Library in happy-dom in one time zone. Logic tests share one
  module cache: a test that mocks a module imports it and the code under
  test after `vi.resetModules()` and resets in `afterEach`, as
  `platform.test.ts` does, or the next file imports the mocked copies.
- A new page takes its route in `features/shell/pages.tsx`, its place in
  `features/shell/places.ts` and an entry in `dev/sample-pages.ts`.
  `App.test.tsx` opens every route on the sample data of `dev/mock-ipc.ts`
  and fails on a logged error or a route that list leaves out.
- `VITE_MOCK_IPC=1 npx vite build --outDir dist-mock` and
  `npx vite preview --outDir dist-mock` show the UI with sample data, and
  `bash ../../scripts/ui-screenshots.sh <folder> [page ...]` captures
  pages. The landing page's demo (`/demo`, `VITE_DEMO=1`, built by
  `scripts/build-site.py`) shows made-up games only and leaves no request
  outside its folder: a control that needs files, other PCs, the internet
  or the system shows only when `CAN` allows it, and only the demo's router
  reads `DEMO`.
- Addresses add cases to the sample data: `?copies=1` a phone that read
  play twice and corrected play a restore left open, and
  `?palette=1&search=<words>` the palette with those words typed in.
- `bash ../../scripts/layout-check.sh` measures every sample page and every
  popup of `layout/popups.ts` in Edge, WebKit and as the Android app in
  Chromium, across window presets, text sizes and device sizes, and fails
  for each rule of `layout/probe.ts` on the desktop and on Android alike. A
  deliberate case carries `data-layout-allow="<rule> -- <reason>"`, never
  for line length. A test fails for a file that draws more popups than the
  list opens. The Linux passes run in Playwright's image through Docker,
  whose tag a test keeps at the Playwright of `package-lock.json`.
