<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/vaultime-lockup-light.svg">
    <img src="assets/vaultime-lockup-dark.svg" alt="Vaultime" width="420">
  </picture>
</p>

<p align="center">
  <strong>Your game library and a playtime tracker you can trust.</strong><br />
  Local-first. Windows, macOS, Linux and Android. Free.
</p>

<p align="center">
  <a href="https://github.com/vaultime/vaultime/actions/workflows/ci.yml"><img src="https://github.com/vaultime/vaultime/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/vaultime/vaultime/actions/workflows/release.yml"><img src="https://github.com/vaultime/vaultime/actions/workflows/release.yml/badge.svg" alt="Release"></a>
  <a href="https://github.com/vaultime/vaultime/releases"><img src="https://img.shields.io/github/downloads/vaultime/vaultime/total?label=downloads&color=17181a" alt="Downloads from GitHub releases"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-17181a" alt="GPL-3.0-or-later license"></a>
  <a href="https://api.reuse.software/info/github.com/vaultime/vaultime"><img src="https://api.reuse.software/badge/github.com/vaultime/vaultime" alt="REUSE compliance"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-555" alt="Windows, macOS, Linux and Android">
</p>

<p align="center">
  <img src="assets/screenshots/library.webp" alt="Vaultime's Home with the game playing now, the past week in numbers and the games to continue" width="880">
</p>

Vaultime notices when a game starts, from any launcher, and keeps the time it was open, the time you actually played and the time it sat idle apart. Your play reads like a journal, your library looks like a library, and everything stays on your devices.

<p align="center">
  <img src="assets/screenshots/stats.webp" alt="The stats page with a calendar of the year and the hours you play" width="880">
</p>

## Features

- **Automatic tracking.** Add a game once, then start it however you like. No launcher integration needed.
- **Real playtime.** Runtime, active and idle time counted apart. Sleep never counts.
- **Finds your games.** Steam, Xbox, Epic, GOG, EA, Ubisoft, Battle.net, Riot, HoYoPlay, Heroic, Lutris and more. Games you install later join your library by themselves, also while Vaultime runs, and any other game you add by hand. A game you own in two launchers can count as one.
- **A journal of your play.** Every session written as a sentence beside its cover, week by week, with the screenshots you took in Steam.
- **Stats for every month and year.** A calendar of every day, the hours you play and your games month by month, and a picture of your year or month to share.
- **Your artwork, your look.** Covers from your own game folders, framed the way you like, and any accent color.
- **Honest trust labels.** Clock jumps, crashes and most edits made outside Vaultime show up instead of hiding in a total.
- **Linux and the Steam Deck.** X11 and Wayland, with the window in front seen on KDE Plasma, Hyprland, Sway and niri. The Deck in Desktop Mode, and in Game Mode through a Decky Loader plugin once one is published.
- **On your phone too.** The Android app counts your phone games from Android's usage history, shows the same library, journal and stats, and syncs and backs up new play about every hour while it is closed.
- **Several devices, one history.** Pair a phone or another PC over your network at home, without any server, or let your devices meet through a sync folder or your own server. Each one shows the play of all of them, counted once.
- **Backups.** Daily local backups, an encrypted sync folder for your other PCs and optional cloud backup to a Vaultime server you run yourself, on a rented server or a NAS, encrypted on your device before upload.

## Download

Get the latest version from [vaultime.org](https://vaultime.org/#download) or from the [releases on GitHub](https://github.com/vaultime/vaultime/releases/latest). Vaultime updates itself with one click on Windows, macOS and Linux.

| System | Package |
|---|---|
| Windows 10 and 11 | `Vaultime-setup.exe`, no admin rights needed |
| macOS 13.3 and later, Apple silicon and Intel | `Vaultime.dmg`, opened the first time with Open Anyway in System Settings |
| Debian, Ubuntu, Linux Mint, Pop!_OS | `.deb` |
| Fedora | `.rpm` |
| Arch, openSUSE and any other | `.AppImage` |
| Android 10 and later | `Vaultime.apk` |

## Documentation

How playtime is counted, what the trust labels mean, how the ledger and merging several PCs work, backups, where your data lives and notes for Linux, macOS and the Steam Deck are all in the **[documentation](https://vaultime.org/docs/)**.

Vaultime has no analytics and no telemetry. See the [privacy policy](docs/legal/privacy-policy.md).

## License

Vaultime is free software. The app is licensed under the [GNU General Public License](LICENSE), version 3 or later. The cloud server and its setup files are licensed under the [GNU Affero General Public License](apps/api/LICENSE), version 3 or later, so a changed server that others use online has to share its source as well.

The interface components from shadcn/ui are under the [MIT license](LICENSES/MIT.txt), and the fonts Mona Sans, Newsreader, Geist and Geist Mono under the SIL Open Font License 1.1.

The name Vaultime and the logo are not covered by these licenses. A modified version needs its own name and logo.

Contributions come with a short agreement, see [CONTRIBUTING.md](CONTRIBUTING.md).
