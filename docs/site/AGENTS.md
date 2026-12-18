Rules for `docs/site/`, the website and the user documentation. They add to the root `AGENTS.md`.

The launcher symbols the website draws and the demo it carries follow the
Design and the Demo of `apps/desktop/src/AGENTS.md`. The docs for plugin authors
(`game-mode-plugins.md`) list each `GAME_MODE_EXIT_*` code and forbid a
plugin that runs as root, as `apps/desktop/src-tauri/src/game_mode/AGENTS.md`
says, and a test keeps the platforms page (`platforms.md`) at the macOS
version of the Mac in `apps/desktop/src-tauri/AGENTS.md`.

## Website

- **The website** (`docs/site`) uses the app's fonts, graphite tokens and
  class names and is lit by Velvet Static, the made-up game of its
  screenshots, whose cover gives its accent by the app's rule. A guide
  takes the color of its picture the same way.
- The header stays at the top of every page with the name and the links in
  one place, so its width and height (`--header`) are the same on each, and
  what stops at the top, like a section or a sidebar, stays clear of it.
- Pictures that explain the app, like the bar of the three kinds of time,
  are built once by `scripts/build-site.py` for the landing page and the
  docs alike. Its line icons come from `docs/site/icons.json`, which
  `scripts/site-icons.mjs` writes from the app's icon set.

## User docs

- The user documentation is one Markdown file per page in `docs/site/docs`
  (sidebar `DOCS_NAV` in `scripts/build-site.py`), the launcher guides the
  same in `docs/site/guides` (`GUIDES_NAV`).
- The docs of backups (`backups.md`) say plainly how long a phone trusts
  a server at home: a server's own certificate, which never runs out,
  until the phone signs out, an authority's certificate or one kept alone
  until it runs out, and an authority until its own certificate does. A
  server key that leaks works as long as its certificate is trusted, so
  short lifetimes are advised for an authority's certificates, and
  renewing often keeps no certificate short-lived by itself.
