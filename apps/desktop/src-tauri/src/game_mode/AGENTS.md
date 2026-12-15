Rules for `apps/desktop/src-tauri/src/game_mode/`, Vaultime in the Steam Deck's Game Mode. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

- `--game-mode` starts Vaultime on Linux for the Steam Deck's Game Mode
  (`game_mode/`): the core, the tracker, discovery, backups and pairing
  without Tauri (`game_mode/runner.rs`), so without the window, the tray,
  the updater, the login item, a dialog or a prompt of the credential
  store (`secure_storage::never_ask`). Tauri opens the display through
  GTK, and Xlib or GDK end the process once gamescope's display goes,
  before any quit, so Game Mode opens no window system at all, and the
  core's work that tells the pages takes `boot::Nobody` there.
- It checks the data folder and `DISPLAY` and owns the single instance
  plugin's name on the session bus itself, and each refusal ends with its
  `GAME_MODE_EXIT_*` code, which the docs for plugin authors list.
- Game Mode takes the lock on `core.lock` in `game_mode::run` before the
  bus name, so a desktop start that holds it finds no Vaultime of Game Mode
  there, and ends with `GAME_MODE_EXIT_ALREADY_RUNNING`, or
  `GAME_MODE_EXIT_STILL_QUITTING` once a quit outlasts the wait.
- It quits as the tray's Quit does, closing the sessions and backing up,
  at a signal and once gamescope's display stops answering
  (`gamescope::watch`), which an ignored test proves on Xvfb, and a
  shutdown waits for its sessions to close through logind's delay lock, as
  on the desktop. Game Mode's runner closes on its main thread before its
  backup too.
- Its logs follow the Logs of `apps/desktop/src-tauri/AGENTS.md`.
- Any program of the account may change `launch.json`
  (`game_mode/launch.rs`), so the docs for plugin authors forbid a plugin
  that runs as root.

## Status socket

- Game Mode serves its status read only at
  `$XDG_RUNTIME_DIR/vaultime/game-mode.sock` (`game_mode/socket.rs`): the
  folder 0700 and refused where another user holds it, the socket 0600,
  every connection whose `SO_PEERCRED` names another user closed
  unanswered, one JSON line each way, the request capped by
  `status::game_mode::request_max_bytes`, worked out from the largest
  request, and `GAME_MODE_STATUS_TIMEOUT`. The answer comes from
  `status::read`, as the tray's lines do.
