# Game Mode for plugin authors

How a plugin of the Steam Deck starts Vaultime in Game Mode, stops it and tells the player why it did not start. Vaultime ships no plugin and no code of one. A plugin uses only the command line on this page, so its author picks its license.

## Which Vaultime to start

Each start of Vaultime in Desktop Mode writes `~/.local/share/com.vaultime.app/launch.json`, whole, with the program to start and its version:

```json
{"path":"/home/deck/Vaultime.AppImage","version":"0.9.0"}
```

For the AppImage it names the AppImage itself. Start the program it names, so Game Mode runs the copy the player keeps up to date in Desktop Mode, never a second one with an older database or its own updates. Without the file, no Vaultime of 0.9 or later started in Desktop Mode yet, so ask the player to open Vaultime there once.

Its type for TypeScript is in [`apps/desktop/src/lib/bindings/GameModeLaunch.ts`](https://github.com/vaultime/vaultime/blob/main/apps/desktop/src/lib/bindings/GameModeLaunch.ts).

Any program of the player's account may change this file, so the plugin must never run with the `root` flag of `plugin.json`: a backend that runs as root would start whatever the file names as root.

## Starting

Start Vaultime as a transient unit of the player's own systemd user manager, tied to the graphical session, with `--game-mode`:

```sh
systemd-run --user --unit=vaultime-game-mode --collect --wait \
  -p PartOf=graphical-session.target -p KillMode=mixed \
  --setenv=DISPLAY=:0 \
  -- "$path_from_launch_json" --game-mode
```

- Run it as the player's account. A plugin backend of Decky Loader drops to it unless its `plugin.json` asks for root, and gets no `XDG_RUNTIME_DIR` or `DBUS_SESSION_BUS_ADDRESS`, so set both for `systemd-run`: `/run/user/<uid>` and `unix:path=/run/user/<uid>/bus`.
- `DISPLAY` is the display of gamescope's first Xwayland, the one Steam runs on, as `DISPLAY` in `$XDG_RUNTIME_DIR/gamescope-environment` names it. Vaultime refuses any display without gamescope's focus on its root.
- `PartOf=graphical-session.target` stops Vaultime when Game Mode ends, as at a switch to Desktop Mode.
- `KillMode=mixed` sends the stop's SIGTERM to Vaultime alone, and systemd ends what is left of the unit with SIGKILL once Vaultime ended. The AppImage runs from a copy of itself, which stays when its mount goes. Where no copy can be made, as on a full disk, it runs from the mount, which another process of the unit serves, and with `KillMode=mixed` the mount then stays while Vaultime quits, where it would go at once, and Vaultime might fail before it closed its sessions. Keep `APPIMAGE_EXTRACT_AND_RUN` out of the unit: with it the AppImage's runtime stays the unit's main process and starts Vaultime as its child, so the stop's SIGTERM would reach the runtime alone and systemd would kill Vaultime before it closed its sessions. The Steam Deck mounts the AppImage without it.
- Vaultime needs the session bus, as a start in Desktop Mode finds the Vaultime of Game Mode by its name there and waits for it to end.
- With `--wait`, `systemd-run` returns once Vaultime ended, with its exit code, so run it from a task of its own.

## Stopping

`systemctl --user stop vaultime-game-mode` sends SIGTERM to Vaultime, which then quits as **Quit Vaultime** in the tray does: it closes the running sessions and backs up the day's play, which may take a few seconds. The same signal a second time ends it at once without that. Before Vaultime runs, as while it waits for another Vaultime to end, the signal ends it at once, as nothing runs yet that it would close. Vaultime also ends by itself once gamescope's display stops answering. A start in Desktop Mode that finds it still running waits for it to end, from the login item as long as it takes and else up to 30 seconds.

## Status

While it runs, Vaultime answers on a Unix socket at `$XDG_RUNTIME_DIR/vaultime/game-mode.sock`. Send one JSON line and read one back:

```json
{"v": 1, "ask": "status"}
```

```json
{"v":1,"status":{"version":"0.9.0","running":[{"title":"Celeste","runtime_ms":3725000,"active_ms":3400000,"idle_ms":325000}],"played_today_ms":5400000,"played_recent_ms":61200000,"recent_days":7,"key_waits":false}}
```

- `running` lists the games running now, oldest first, with the runtime, active and idle time of their session as the journal counts them. A game the player hid has `null` as its title.
- `played_today_ms` is the clock time with a game running today and `played_recent_ms` the same over the last `recent_days` days, games side by side counted once, as the journal and the tray count it. Vaultime works out every number, so show them as they come.
- `key_waits` is true while the ledger's key waits for the keyring, play waits to be signed or the stand-ins for rows a restore left could not go in yet, so Vaultime shares nothing meanwhile. Desktop Mode settles a key that waits, and Vaultime tries the stand-ins again by itself.
- A request of another version or one Vaultime does not know gets `"status": null`, and the answer's `v` says which version it speaks. Send `"v": 1` until a newer version is listed here.
- The line takes at most 35 bytes with its line end, as Python's `json.dumps` writes the request above with the largest version, `"v": 4294967295`, and Vaultime closes a connection that sends more, or that has not sent its whole line within 2 seconds, without an answer. It answers one connection after the other.
- The status changes nothing, so the socket takes no other requests. A connection that gets no answer, as while the database is busy, may ask again.

The socket's folder is the account's alone, as is the socket, and Vaultime closes every connection whose peer the kernel names as another user. The types of the answer for TypeScript are in [`apps/desktop/src/lib/bindings/GameModeAnswer.ts`](https://github.com/vaultime/vaultime/blob/main/apps/desktop/src/lib/bindings/GameModeAnswer.ts) and the files it imports.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Vaultime ended as asked, by a signal or with gamescope. |
| 1 | It could not start or run for a reason its log names. |
| 10 | No data folder yet: Vaultime never ran in Desktop Mode. |
| 11 | Its database does not open, and only a start in Desktop Mode offers a restore. |
| 12 | No session bus answered. |
| 13 | Another Vaultime runs for the account. Vaultime ends at once beside one that runs and waits up to 120 seconds for one that quits, as after a switch from Desktop Mode. |
| 14 | `DISPLAY` is not gamescope's first Xwayland. |
| 15 | Another Vaultime still finishes its quit after those 120 seconds, as one that backs up a large library. Start Vaultime again in a moment. |

Each refused start writes its reason to the standard error, which the journal keeps: `journalctl --user -u vaultime-game-mode`. While it runs, Vaultime writes its log there too and into the same files as in Desktop Mode: `Vaultime.log` in `~/.local/share/com.vaultime.app/logs`, rotated at about 2 MB with the last three kept.
