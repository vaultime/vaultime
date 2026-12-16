# Your data and privacy

Everything Vaultime records stays on your device, in its data folder and its log folder, with its keys in the system's credential store. It has no analytics and no telemetry, and it only reaches out to look for updates and, if you use them, for cloud backup and the devices you paired at home.

## Where your data lives

| | Windows | macOS | Linux |
|---|---|---|---|
| Library and history | `%APPDATA%\com.vaultime.app` | `~/Library/Application Support/com.vaultime.app` | `~/.local/share/com.vaultime.app` |
| Log files | `%LOCALAPPDATA%\com.vaultime.app\logs` | `~/Library/Logs/com.vaultime.app` | `~/.local/share/com.vaultime.app/logs` |

On Android both live in the app's own storage, which other apps cannot read and which uninstalling Vaultime removes. The log files name no address in your network at home and no paired device, only a short name for each device that changes every time Vaultime starts, and they write your home folder as `~`, so a path in them names no account of the PC. The AppImage on Linux also keeps a copy of itself to run from in the data folder, in `appimage`, which holds the program and none of your data, see [Platforms and Linux](platforms.md#the-appimage).

Inside the data folder:

`vaultime.db`
: The database with your games, sessions, their logs, the ledger and your settings.

`asset-cache`
: Copies of your cover art and other images, with a small copy of each cover for the library and its colors. Backups take the images, the small copies and colors are made again.

`backups`
: Automatic backups, unless you picked another folder. Wherever those go, the backups before a merge and before a restore, for paired devices and after play stay here, and so does the backup of a data folder copied from another machine, see [The ledger](ledger.md#a-copied-data-folder). The backup made on quit waits here until the next daily check carries it to where the automatic backups go.

`automatic-backups.json`
: The place in line of the newest automatic backup, which tells which backup is newer whatever the clock says. No backup carries it.

`appearance`
: The background picture, if you set one.

`usage-journal`
: On a phone, a file for each day Vaultime copied Android's usage history of your games, each event with Android's count of the phone's starts and when the phone started by its clock as it copied it, `packages`, the games you picked by their package names, which the copy reads, and `copied-until`, when the last copy ended, with the same two numbers, so the copies and the reads of them can follow a clock you set, also across a restart. [What Vaultime reads](#what-vaultime-reads-on-your-devices) says which copies stay.

`clock-log`
: On a phone, a line each time the phone started, its clock was set, or Vaultime opened and found no line of the current start yet, the clock changed or that it had been force stopped, which shows when it was opened then, or a read of the usage history found the clock missing from it, with Android's count of the phone's starts, when the phone started by its clock and how long after that start, so Vaultime can follow a clock you set also across a restart. Once it grows past 2000 lines, the lines of the oldest starts go. It holds nothing about play and stays on the phone.

`app-icons`
: On a phone, the covers made from the icons of your games.

`device-id`, `device-keys`, `device-key-binding`
: This PC's random id, the list of keys it has signed its ledger with, and which key signs now and which ones restores replaced, with a mark of this machine made from its id that never leaves it. The keys themselves are in the system's credential store, and on a machine without one in `device-key` next to the binding. See [The ledger and integrity](ledger.md).

`core.lock`, `core.quit`
: Empty files that Vaultime keeps locked: `core.lock` while it runs, so a second one never starts beside it and counts your games twice, and on a computer `core.quit` from the moment it begins to quit, so a start waits for it to finish instead. The system lets go of both once Vaultime ends. No backup carries them.

`launch.json`
: On Linux, the program and version of the Vaultime that started last in Desktop Mode, which a plugin of the Steam Deck starts in Game Mode, see [Steam Deck Game Mode](steam-deck.md). No backup carries it.

`update-failed.txt`
: On Windows, why the installer of an update did not start after Vaultime closed itself for it, which Vaultime says once as it starts again and then removes. No backup carries it.

`paired-devices.json`
: The devices this PC paired with at home: their id, name and system, the key each one proves itself with, the address of each PC among them, the networks where this device reached it, by their range and the hardware address of their router where the system tells it, and when they last synced. No backup carries it.

`paired-backups`
: The newest backup each paired device handed over, with its images, unencrypted like a local backup. Removing a pairing deletes that device's folder.

Leave these files alone while Vaultime runs. Editing the database by hand is exactly what the [trust labels](trust-labels.md) are there to notice.

## Export your sessions

Settings, Export saves every finished session:

- **Export as CSV** for a spreadsheet,
- **Export as JSON** for other tools. The file names its format, `vaultime-sessions`, and a version.

Times are in your time zone and durations in seconds. Each session has its record, `runtime_seconds`, `active_seconds` and `idle_seconds`, which keeps time that counts elsewhere too: time set aside for another game, time you added that recorded play covers, and time counted with another copy of the game, as two installs at once or two reads of the same play on a phone. What it adds to the stats is in `counted_runtime_seconds`, `counted_active_seconds` and `counted_idle_seconds`, and `counts_as_play` says whether it counts as a session. Add up the counted columns to match the stats, never the record. The JSON file names version 3. On a phone, Android's file picker asks where the file goes.

## What goes online

Updates
: On Windows, Linux and macOS, Vaultime asks the Vaultime website whether a new version is out when it starts and every few hours, unless a package manager brings its updates. Vaultime 0.7 and earlier ask at the website's old address, which the same server answers. Updates are signed, and Vaultime only installs ones that carry the right signature, made for the version the website names. A phone has no updater. Installed from the website, it asks the website for its newest version only when you open Settings, so Settings, About can say whether a newer one is out, which comes as a new download. Installed from Google Play, it never asks, as Google Play brings its updates.

Cloud backup
: Only when you turn it on, and only to the server you chose: a check of its address when you enter it, then backups once you sign in. Backups are encrypted on your PC before they are uploaded, see [Backups](backups.md#cloud-backup). For an encrypted sync folder the server also keeps its key, sealed with your account's key, so the account's PCs open the folder without a code.

Sync folder
: Vaultime only writes into the folder you chose, and your sync service takes it from there. Backups are sealed on your PC with a key your PCs share before they go in, so the service sees how many PCs share the folder, how many files each keeps, their sizes rounded up and when they change, which tells it the hours in which play on a PC ended or Vaultime started there, as a PC copies its play there at the start of the next hour, the folder's random id, when its key changed and when a PC joined with a code, and while plain backups of another PC remain, the device id of each PC that encrypted, see [Encryption](backups.md#encryption). A folder of plain backups from an earlier version holds them unencrypted, and so does a folder you choose on a system without a keyring, which stays plain.

Devices at home
: Only once you pair a phone or another PC, and only with that device over your local network: each side hands the other its newest backup, encrypted on the way. Before each sync the device looks for the PC with a few messages in a network at home where it reached it before, a phone only over Wi-Fi or Ethernet. A phone knows that network by its address range alone, so it also looks in another network that uses the same range. While a device is paired, the PC hears for them on all its addresses and answers only from its address in your network at home, and it takes connections only while a code shows and for up to 20 seconds after it answered, see [Devices at home](backups.md#devices-at-home). A device that dials without the code gets nothing from the PC.

Nothing else
: No analytics, no telemetry, no crash reports and no ads. Covers come from Steam's files on your PC and from your game folders, not from the internet.

The [privacy policy](../../legal/privacy-policy.md) has the full details.

## What Vaultime reads on your devices

To find games and tell active from idle time, Vaultime reads which programs run, which window is in front and when you last used the keyboard, mouse or a controller. It keeps only that input happened, never which key or button. Of a program from your game folders that runs in front without being in your library, it notes the path, a title made from its folder or file name and how long it ran in front, so Discover can offer it. It notes no program outside those folders, and these notes stay on this PC, out of backups. To find games it reads the install lists of your launchers, and for the Steam import it reads Steam's playtime file. For the journal it reads Steam's list of your screenshots and their small copies, and copies none of them. Each session on a PC notes how long after the PC started it began and each of its saved notes was made, counted through sleep, so two sessions of one start of the PC compare by when they ran whatever the clock showed. With the session's times, this also tells when the PC was turned on. It names that start by a keyed hash of what your system calls it with the ids of the PC and of its system's install, and that install by a keyed hash of both ids, which cannot be turned back into either.

On a phone, Vaultime reads the list of apps your launcher shows, so you can pick your games, and with the usage access you give it, Android's usage history. Of that history it keeps only when the games you picked came to the front and left it, and when the screen went off or the phone shut down or started. It copies those into `usage-journal` in its data folder in the background, about every hour while Vaultime is closed, the phone is online and its battery is not low, and once a day in any case, as Android keeps them only about ten days, with Android's count of the phone's starts and when the phone started by its clock. Each time it reads them into sessions, it removes the files of the copy whose events all lie more than an hour before where that read stopped, but never the newest one. A file that does not read whole stays until no read can need its day, ten days after it, and then goes with a line in the log. With where a read stopped, and in each session it reads, it notes Android's count of the phone's starts and when the phone started by its clock, so a later read can follow a clock you set. Android tells Vaultime when the phone starts and when its clock is set, also while Vaultime is closed, and Vaultime notes only the clock then in `clock-log`, without opening a window. The sessions carry those two numbers into your backups. The phone's device entry and each session it reads carry a keyed hash of the id Android gives Vaultime on that phone, which stays when you install Vaultime again until the phone is reset, so the play of one phone counts once. The hash cannot be turned back into Android's id and no other app can match it. While you scan a code to join your cloud account or to pair with a PC, it reads the camera's frames for the code on the phone and keeps none of them.

## Remove your data

Delete the data folder to remove your library and history from this PC, and the log folder, which lies apart from it on Windows and a Mac, to remove the logs. On Linux the data folder also holds the copy the AppImage runs from, in `appimage`, which goes with it. The keys and sign-ins stay in the system's credential store until you delete Vaultime's entries there. On a phone, uninstalling Vaultime removes all of it. Backups you saved elsewhere are not touched. A Vaultime server deletes your account when one of your signed-in devices asks for it with your password, and with it everything it kept of the account: its devices, sign-ins, keys, backups and artwork. Files that an upload held up at that moment go within the hour. Without a signed-in device, ask whoever runs your server to delete the account, as [Your own server](own-server.md#accounts-for-friends) shows them, and on a server of your own, do it yourself that way. The Vaultime project runs no server and keeps no accounts, so it holds nothing of yours to delete.
