# Game Mode for plugin authors

How a plugin of the Steam Deck starts Vaultime in Game Mode, stops it and tells the player why it did not start. Vaultime ships no plugin and no code of one. A plugin uses only the command line on this page, so its author picks its license.

## Starting

Start Vaultime as a transient unit of the player's own systemd user manager, tied to the graphical session, with `--game-mode`:

```sh
systemd-run --user --unit=vaultime-game-mode --collect --wait \
  -p PartOf=graphical-session.target -p KillMode=mixed \
  --setenv=DISPLAY=:0 \
  -- /home/deck/Vaultime.AppImage --game-mode
```

- Run it as the player's account. A plugin backend of Decky Loader drops to it unless its `plugin.json` asks for root, and gets no `XDG_RUNTIME_DIR` or `DBUS_SESSION_BUS_ADDRESS`, so set both for `systemd-run`: `/run/user/<uid>` and `unix:path=/run/user/<uid>/bus`.
- `DISPLAY` is the display of gamescope's first Xwayland, the one Steam runs on, as `DISPLAY` in `$XDG_RUNTIME_DIR/gamescope-environment` names it. Vaultime refuses any display without gamescope's focus on its root.
- `PartOf=graphical-session.target` stops Vaultime when Game Mode ends, as at a switch to Desktop Mode.
- `KillMode=mixed` sends the stop's SIGTERM to Vaultime alone, so the mount of its AppImage, which another process of the unit serves, stays while Vaultime quits, and systemd ends what is left of the unit with SIGKILL once Vaultime ended. Without it the mount goes at once, and Vaultime may fail before it closed its sessions.
- Vaultime needs the session bus, as only its name there keeps a second Vaultime from counting every game twice.
- With `--wait`, `systemd-run` returns once Vaultime ended, with its exit code, so run it from a task of its own.

## Stopping

`systemctl --user stop vaultime-game-mode` sends SIGTERM to Vaultime, which then quits as **Quit Vaultime** in the tray does: it closes the running sessions and backs up the day's play, which may take a few seconds. The same signal a second time ends it at once without that. Vaultime also ends by itself once gamescope's display stops answering.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Vaultime ended as asked, by a signal or with gamescope. |
| 1 | It could not start or run for a reason its log names. |
| 10 | No data folder yet: Vaultime never ran in Desktop Mode. |
| 11 | Its database does not open, and only a start in Desktop Mode offers a restore. |
| 12 | No session bus answered. |
| 13 | Another Vaultime runs for the account, as one that still ends after a switch from Desktop Mode. Try again after a few seconds. |
| 14 | `DISPLAY` is not gamescope's first Xwayland. |

Each refused start writes its reason to the standard error, which the journal keeps: `journalctl --user -u vaultime-game-mode`. While it runs, Vaultime writes its log there too and to `game-mode.log` in `~/.local/share/com.vaultime.app/logs`.
