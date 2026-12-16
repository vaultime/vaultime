# Getting started

Install Vaultime, let it find your games and play the way you always do. It notices when a game starts and records the session on its own.

## Install

Vaultime is free. Get it from the [download section](https://vaultime.org/#download) of this site or from the [releases on GitHub](https://github.com/vaultime/vaultime/releases/latest), which have the same installers.

### Windows

Windows 10 and 11 are supported. Download `Vaultime-setup.exe` and run it. It installs for your user account, so no admin rights are needed. The `.msi` package is there for managed installs.

### macOS

macOS 13.3 and later are supported, on Apple silicon and Intel Macs alike. Download `Vaultime.dmg`, open it and drag Vaultime to Applications, then open Vaultime from Applications. Apple signs only the apps of its paid program, so macOS refuses the first start. Open System Settings, Privacy & Security, pick **Open Anyway** where it names Vaultime and confirm with your password. macOS asks this only once, and the updates Vaultime installs open without it. What works on a Mac, and what macOS asks, is on [Platforms and Linux](platforms.md#macos).

### Linux

| Distribution | Package |
|---|---|
| Debian, Ubuntu, Linux Mint, Pop!_OS | `.deb` |
| Fedora | `.rpm` |
| Arch, openSUSE and any other | `.AppImage` |

The AppImage needs to be made executable once:

```
chmod +x Vaultime.AppImage
./Vaultime.AppImage
```

It runs from a copy of itself beside your library, see [The AppImage](platforms.md#the-appimage). When a package manager installed Vaultime and its package says so, Vaultime leaves updates to that package manager.

### Updates

On Windows, macOS and Linux, Vaultime looks for a new version when it starts and every few hours. When one is out, a banner offers **Update and restart**. You can also look by hand under Settings, About, with **Check now**.

After an update, a line over the page offers **See what's new**, the changes of the new version under the covers of the games you played last. It comes once per version and never on a fresh install. **What's new** under Settings, About, or in the command palette shows them again.

## First start

Home starts empty and says so: **Start your library**, with two buttons, **Discover games** and **Add a game**. There is no account and no setup wizard. Pick **Discover games**, then **Start the scan**, check the games you want and pick **Add**.

Vaultime starts watching as soon as a game is in your library, with nothing else to set up. Closing the window keeps it running in the tray, or the menu bar on a Mac, and it starts when you log in, so your first game of the day counts too. Games your launchers install later join your library by themselves, see [New games find you](library.md#new-games-find-you).

## Where to go next

- [Home and the library](library.md) shows how games come in, how to hide one, how to get around and how to change the look.
- [Adding and replacing devices](devices.md) shows how several PCs and a phone share one history, and how to set up a new device in place of an old one.
- [How playtime is counted](counting.md) explains runtime, active time and idle time.
- [Platforms and Linux](platforms.md) says what works where, on X11 and Wayland too, what Vaultime does [in the background](platforms.md#in-the-background) and how the [Android app](platforms.md#android) installs.
- [Troubleshooting](troubleshooting.md) answers the questions that come up most.
