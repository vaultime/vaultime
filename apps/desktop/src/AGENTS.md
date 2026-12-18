Rules for `apps/desktop/src/`, the pages, their design system and the logo. They add to `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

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

How the window shows and when a page reports its paint (`usePaintReport`)
is in the Window, updates and bundle of `apps/desktop/src-tauri/AGENTS.md`.

- The core's answer says the page paints out of sight (`WindowWait`), so
  `usePageVisible` holds it out of sight, on Windows (`PAINTS_HIDDEN`) also
  until the core answered, and nothing runs as if the window showed. A
  show meanwhile is a show of its own, which asks the page again
  (`WINDOW_WAIT_EVENT`). The page asks once more once it listens, as the
  event may come before that, and takes only the answer to its newest
  question.

## Play time on pages

- The core works out every time a page shows
  (`apps/desktop/src-tauri/src/playtime/AGENTS.md`). Every count of
  sessions, in the journal, the stats and the library, takes those that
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
- The core finds every mark in a game's history and the day it fell on
  (`playtime::milestones`), and pages only pick and word them through
  `lib/marks.ts`, never from counted sums. Code and the core call them
  milestones, pages and their words call them marks, apart from a game's
  mark, its color in the journal. A mark beside its sentence takes
  `SealLine`, which puts the seal on the middle of the first line's
  capitals, and the layout check measures it there.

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
- **Nothing jumps.** A page keeps what it shows until the next read of it is
  there, its steps and buttons included, and never swaps it for an empty
  place. Controls that step or switch go into the `steps` of `PageHeader`,
  which keeps them under the pointer. What follows the pointer, like a
  chart's card, listens to its moves (`usePointedAt`), as a page that
  scrolls enters part after part under a pointer at rest.
- **Shell**, like a music player: the rail, the page and the live bar are
  panels on the darker window tone.
- **Window classes** follow the window, never the device, and a page keeps
  its place and state across them (`ScrollPlaces`). Pages are laid out down
  to the 1024x640 preset and work in a free window down to 900x600. Side
  margins come from `--gutter`. On Android the page takes `--window-*` for
  the size without the keyboard (`lib/page-environment.ts`), which picks
  the shell, so typing never changes it.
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
- **Game colors.** A game's title in entries takes its journal mark, its
  color, which `lib/game-tint.ts` works out.
- A launcher whose owner allows no use of its logo as a mark in
  `launcher-marks.json` gets a plain symbol in lines from
  `launcher-symbols.json` in the rail and on the website, never a likeness
  of the logo. Both lists live in `components/brand`.

## Logo

- **Logo**: clock hands at five past eleven forming a V inside a rounded
  vault frame, in the accent, with the pivot in the text color inside a
  ring cut from the hands, icons on a graphite tile. The wordmark is Mona
  Sans 700 at full width (`font-wordmark`), outlined by
  `scripts/build-brand.py`.

## New pages and popups

- A new page takes its route in `features/shell/pages.tsx`, its place in
  `features/shell/places.ts` and an entry in `dev/sample-pages.ts`.
- A deliberate case of the layout check carries
  `data-layout-allow="<rule> -- <reason>"`, never for line length. A test
  fails for a file that draws more popups than the list of
  `layout/popups.ts` opens, so a new popup takes its entry there.

## Demo

- The landing page's demo (`/demo`, `VITE_DEMO=1`, built by
  `scripts/build-site.py`) shows made-up games only and leaves no request
  outside its folder: a control that needs files, other PCs, the internet
  or the system shows only when `CAN` allows it, and only the demo's router
  reads `DEMO`.

## Cloud, pairing and sync folder

- The pages of the cloud and of pairing show what the core does, so they
  follow `apps/desktop/src-tauri/src/cloud/AGENTS.md` and
  `apps/desktop/src-tauri/src/pairing/AGENTS.md`, as for the guest's Cancel
  and the digits a PC checks before it lets a phone in.
- While a phone may not reach a server at home, as Android 17 lets
  connections into the network at home only time out until the player
  allows Nearby devices, the Cloud page asks for them.
- The pages run the check after play where they run (`AFTER_PLAY_EVENT`),
  merges first, as `apps/desktop/src-tauri/src/backup/AGENTS.md` says.
- The sync folder's section counts the core steps it waits for
  (`useStepCalls`) and asks the core for the rest (`step_runs`,
  `asking_account`), so it shows a step started before it was shown again
  and locks its buttons while one is in flight. The steps follow
  `apps/desktop/src-tauri/src/backup/AGENTS.md`.

## Bindings

- A type the pages narrow extends the generated one of `src/lib/bindings`
  in `lib/types.ts`, which re-exports them.
