# Getting started

Install Vaultime, let it find your games and play the way you always do. It notices when a game starts and records the session on its own.

## Install

Vaultime is free. Get it from the [download section](https://vaultime.org/#download) of this site or from the [releases on GitHub](https://github.com/vaultime/vaultime/releases/latest), which have the same installers.

### Windows

Windows 10 and 11 are supported. Download `Vaultime-setup.exe` and run it. It installs for your user account, so no admin rights are needed. The `.msi` package is there for managed installs.

### macOS

macOS 13.3 and later are supported, on Apple silicon and Intel Macs alike. Download `Vaultime.dmg`, open it and drag Vaultime to Applications, then open Vaultime from Applications. Apple signs only the apps of its paid program, so macOS refuses the first start. Open System Settings, Privacy & Security, pick **Open Anyway** where it names Vaultime and confirm with your password. macOS asks this only once. What works on a Mac, and what macOS asks, is on [Platforms and Linux](platforms.md#macos).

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

The AppImage runs from a copy of itself in `~/.local/share/com.vaultime.app/appimage`, beside your library, so a logout or a shutdown never takes its files away while it closes your sessions. The copy takes about 300 MB. The first start of each version, and the first after you move the AppImage, makes it, which takes a few seconds longer, and a later start removes the copy of an earlier version once no Vaultime runs from it. A copy damaged on the disk is made anew: a start after one that never got up, as after a crash, reads all of it first, and once a week Vaultime reads it in the background. Started with `APPIMAGE_EXTRACT_AND_RUN=1`, as where FUSE is missing, the AppImage runs from what it extracted, which stays until Vaultime ends, and makes no copy. Where no copy can be made, as when the disk would keep less than 500 MB free with it, or where another user than you and root could change a folder on the way to it, the AppImage runs without one and its log says why. So does every start after two starts in a row from a copy that reads whole crashed before they got up, until the PC starts again or the AppImage changes. The `.deb`, the `.rpm` and the AUR package run where they are installed and make no copy.

When a package manager installed Vaultime and its package says so, Vaultime leaves updates to that package manager. Every release is installed and started on Debian, Ubuntu, Fedora, Arch and openSUSE before it is published. What works where on Linux, X11 and Wayland is on [Platforms and Linux](platforms.md).

### Updates

On Windows, macOS and Linux, Vaultime looks for a new version when it starts and every few hours. When one is out, a banner offers **Update and restart**. You can also look by hand under Settings, About, with **Check now**. On a Mac, macOS asks again after each update before Vaultime reads its keys in the keychain, see [Platforms and Linux](platforms.md#macos). On Android a new version comes as a new download. Settings, About says when one is out and leads to the download page, and Vaultime asks the website only when you open Settings, never in the background. To get new versions without looking, an app like [Obtainium](https://github.com/ImranR98/Obtainium) can watch the releases of `https://github.com/vaultime/vaultime` on GitHub and install each new one. Pick the APK that ends in `android-arm64.apk` for a phone.

After an update, a line over the page offers **See what's new**, the changes of the new version under the covers of the games you played last. It comes once per version and never on a fresh install. **What's new** under Settings, About, or in the command palette shows them again.

## First start

Home starts empty and says so: **Start your library**, with two buttons, **Discover games** and **Add a game**. There is no account and no setup wizard. Vaultime starts watching as soon as a game is in your library.

## Discover your games

1. Pick **Discover games**.
2. Pick **Start the scan**. Vaultime reads what your launchers installed and looks through the usual install folders.
3. Check the games you want and pick **Add**, which names how many, like **Add 3 games**.

Games found through a launcher start checked. Games found in a plain folder start unchecked, because such folders also hold tools, setup programs and mod loaders. Games you already have are marked **In library**.

Launchers read directly
: Steam, the Xbox app, Epic, GOG, EA, Ubisoft Connect, Battle.net, Riot, Rockstar, Amazon Games, itch.io, HoYoPlay, the Wargaming Game Center, Legacy Games, Big Fish, Heroic and Lutris. Flatpak installs of Steam, Heroic, Lutris and itch.io are found too.

Folders scanned on Windows
: `Games`, `Epic Games`, `GOG Games`, `XboxGames` and the default game folders of Epic, GOG Galaxy, EA, Ubisoft and Battle.net, on every fixed drive.

Folders scanned on Linux
: `~/Games`, `~/games`, `/opt/games` and `/usr/games`.

On a Mac
: Discover reads Steam, the Epic Games Launcher, GOG Galaxy, Heroic and the itch.io app, and of the apps in `/Applications` and `~/Applications` it offers those whose own category says game.

Other launchers
: Games of smaller launchers that Vaultime does not read directly are found too when they are installed in one of the folders above, and once you play one from there, Discover lists it under **Seen running**, see [Games you ran from a game folder](#games-you-ran-from-a-game-folder). Any other game you add by hand with **Add a game**.

You can scan again at any time with **Discover** above the game grid, or from the command palette.

### New games find you

Each time Vaultime starts, it reads what Steam and your other launchers installed, a few seconds after it opens and without holding anything up. Plain game folders are left out of this look, because folder finds are guesses.

While this PC has no game of yours yet and could still continue as your old PC once you restore that PC's backup, as on a new install or a PC you set up again, Vaultime offers the games it found that are not in your library yet in the same dialog, titled **New games found**, or **A new game found** for one. All of them start checked but a Steam app that Steam names as software, a tool or a server, or whose type Vaultime cannot read. No game you did not pick records play there, so the restore can still take the old PC over. Until you add or play a game, each start offers what was installed since. A game you leave out there, or one you already saw in a full scan, stays out, and **Discover** still lists everything.

Once the PC has a game of yours, Vaultime adds the games your launchers newly installed to your library right away, so their play counts from then on, also while the window waits in the tray. It adds only games: a Steam app that Steam names as software, a tool or a server, or whose type Vaultime cannot read, is offered instead, unchecked. The next time you bring the window to the front, **Added to your library** lists them with the sessions they have so far, and until then the tray menu counts them, see [In the background](#in-the-background). It never opens while you use the window, and waits while another dialog is open. Each game stays a game of its own unless you pick **Remove**, which removes it with its sessions as deleting a game does and asks first when that takes sessions or other installs along, or **Counts as**, which links it to the game of your library it seems to be another install of, see [One game, two installs](game-pages.md#one-game-two-installs). **Done** does what you picked, and closing the dialog keeps them all. When Vaultime quits before you brought the window to the front, it asks the next time. A game you removed is not added again, also when its launcher names another program for it later, and neither is a program you said is not a game. Two launchers that name one install folder give one game. Lutris, Legacy Games and Big Fish name only the folder a game's program lies in, which other games may share, as distro games share `/usr/games`, so Vaultime tells their games apart by the id the launcher gives each, and a game whose program an update changed stays one game. Removing one of them keeps out that game alone, not the others in its folder. A game you removed in Vaultime 0.8 or earlier still keeps its whole folder out, as those versions noted only its program and folder, and **Discover** lists the other games there. Adding a game is no change of yours, so a PC with nothing else of yours still shares no backup by itself until you play.

While Vaultime runs, it looks through your launchers once more when a program that looks like a game and is not in your library runs from a Steam library, one of the usual game folders, a folder one of your launchers installs its games in or a folder made since Vaultime first read every launcher after it started, once for each program until Vaultime quits. Steam's own tools, like Proton and SteamVR, never ask for a look. So a game you install and start while Vaultime runs is added and counts from a few seconds after it starts, once that look is done. A look that could not read every launcher runs again a minute later, and turning the switch on or restoring a backup looks once more too. A game a list showed you and you left out is added once you start it, while a game you removed never is. Vaultime goes by the list of running programs, not by the window in front, so this works on Wayland too, and on Linux it also sees a Windows game that Wine or Proton runs from a Steam library or a game folder. A game a launcher puts straight into a folder that holds every program of the PC, as Battle.net does in Program Files, asks too, as its own folder is new. Programs from the system's temporary folder and Windows' own folder never ask.

The switch **Look for new games in your launchers** under Settings, In the background turns both looks off.

### Games you ran from a game folder

When a program from one of the usual game folders, the ones the folder scan reads, runs in front for at least ten minutes, over one run or several, **Discover games** lists it under **Seen running** with how long it ran, and a dot on the **+** next to Library says one is waiting. **Add** makes it a game of your library, and **Not a game** ignores it.

Vaultime notes no program outside those folders and nothing while a game of your library is in front, and the list stays on this PC. Steam libraries are left out, as Steam discovery finds their games. On Linux a Windows game that Wine runs is not noted, because the program in front is Wine.

### The same game from two launchers

When a scan finds a game from one launcher that is in your library from another, like Cyberpunk 2077 on GOG next to your Steam copy, the list says **Same game as Cyberpunk 2077 on Steam**. Adding it links it to that game, see [One game, two installs](game-pages.md#one-game-two-installs). Untick the line to add it as a game of its own. Titles are compared by their letters and digits alone, so case, spaces and punctuation do not matter. Vaultime only suggests this when the title matches exactly one game from another launcher, and not when a game from the same launcher has that title too.

## Add a game by hand

**Add a game** asks for three things:

Title
: How the game is called in your library. The only field you have to fill in.

Program
: The file that runs while you play. Vaultime counts time while this program runs. On Windows that is an `.exe`, on Linux any executable file or script.

Install folder
: The game's folder. Vaultime looks in it for cover art.

Without a program, Vaultime cannot notice the game running, but you can still add play to it by hand.

## Not a game? Ignore it

Discovery sometimes finds a benchmark, a launcher or a tool. Point at it in the discover list and pick **Not a game**, and Vaultime never suggests it again and never tracks it. Deleting a game offers the same with the box *It is not a game*.

Ignored programs are listed under Settings, Ignored programs, where **Allow again** takes one back.

## Hide a game

Hiding is for privacy, not for programs that are no games. A hidden game is left out of the library, the rail and search, but Vaultime still tracks it and counts its time. While it runs, the live bar, the tray menu and the foot of the rail call it a hidden game, without its title, cover or colors. Hide it on its page under Tracking. Its page, or Settings, Hidden games, brings it back with **Show in library**.

## Get around

- The rail on the left leads to Home, the journal, the stats and your library by launcher. See [Home and the library](library.md).
- ++Ctrl+K++, ++Cmd+K++ on a Mac, or the search at the top of every page, opens the command palette. It finds any game, note, launcher, page or setting and runs common actions like **Save a backup** or **Check for updates**.
- ++Ctrl+F++, ++Cmd+F++ on a Mac, finds a game in your library.
- ++Ctrl+1++ to ++Ctrl+4++ open Home, the journal, the stats and the library, and ++Ctrl+,++ opens Settings, with ++Cmd++ on a Mac. In a narrow window they lead to those four as the tabs do, back to where you left one, so back still leads Home.
- On a Mac, ++Cmd+[++ and ++Cmd+]++ go back and forward, as in Safari.
- ++[++ and ++]++, or the left and right arrow keys, step through the weeks of the journal and the years of the stats, one step each time you press them. The brackets work however your keyboard types them, with ++AltGr++ or with ++Option++ on a Mac.
- ++Ctrl+/++, ++Cmd+/++ on a Mac, or **Keyboard shortcuts** in the command palette lists every shortcut. The command palette shows a page's shortcut beside it. All but ++Ctrl+K++ and ++Ctrl+F++ wait while you type in a field or a menu or dialog is open. On a Mac, ++Cmd+,++ works from a field, a menu or the command palette too, and waits only for another dialog.
- The live bar at the bottom shows the running game with its timer and how much of it was active.

## In the background

Closing the window keeps Vaultime running in the tray, and it starts when you log in. Both are switches under Settings, In the background: **Keep tracking when the window is closed** and **Start with Windows**, called **Start when you log in** on Linux and a Mac. That switch follows the startup apps of your system, so it shows off when you turned Vaultime off there. The tray menu shows the game that runs, how long you played today and how long in the past seven days, as Home counts it. While the window waits in the tray, its page draws nothing, except once on Windows, for at most a minute, as Vaultime starts there or builds its window again there, so when it drew in that minute, the first open does not wait for its first frame. On Windows the window comes back once its page has drawn again, at most a second after you asked for it, and while Vaultime builds its window again after WebView2 failed, at most a second after that.

While games Vaultime found in your launchers wait for you, offered or added, the tray menu starts with a line that counts them, like **2 new games found**, and picking it brings the window with them. On Windows and a Mac the icon's tooltip says it too, like **Vaultime, 2 new games found**. The line goes once the window showed an offer and you closed **Added to your library**. Nothing shows by itself, and the icon keeps its look.

On Linux the tray needs `libayatana-appindicator3`, and GNOME shows tray icons only with an AppIndicator extension. Ubuntu ships one. Without the library, or on a desktop that shows no tray icons, closing the window hides Vaultime all the same, so it keeps counting, and starting Vaultime again shows it. To quit it there, turn off **Keep tracking when the window is closed** and close the window.

## Make it yours

Appearance
: Settings, Appearance picks dark, light or the system's mode, one of six ground tones, the accent and the background. By default both come from your game. The accent takes the strongest color of its art, or a light grey when the art has none. The art of the game you play or played last fills the window behind the panels, and a game page shows its own. Under **Your game** you can pick the game that lights the other pages instead. A hidden game lights only its own page. Art that would make text hard to read, light art in dark mode and dark art in light mode, is dimmed a little more. You can pick a fixed accent, a picture of your own or no background, and set how dim and how soft the background is. **Choose a picture** takes the same types as [a cover](game-pages.md#your-own-images), on a phone through Android's picker, and Vaultime keeps a copy of it.

Text size
: On a PC, Settings, Appearance, Text size makes the text of every page larger, at 115, 130 or 150 percent. Pictures and spacing keep their size, and a part of a page whose text no longer fits beside the rest moves it below, as on a phone with a larger text size. A phone follows the text size of its system.

More contrast
: Where your system asks apps for more contrast, faint text and lines move closer to the color of the text, the panels hide the art and the art dims further.

Logo and tray
: The logo takes the accent in its frame and hands, in the app and in the tray. With the accent from your game, the window and the tray match the page you look at, and show the game of Home while Vaultime waits in the tray. The window takes the ground tone of your look from the moment it opens, so it shows no white before its page has drawn. The taskbar, the shortcuts and the app menu keep the Vaultime logo as installed.

Window
: Settings, Window picks a fixed window size, from Compact at 1024 by 640 to Extra large at 1920 by 1200, or Free for a window you resize yourself. Under a tiling window manager like i3, Sway or Hyprland, which sizes every window itself, Vaultime starts with Free.

The look, the text size, the background picture and the window size belong to the PC you set them on. A restore keeps this PC's own, and the background picture never goes into a backup. Only a PC that never had its look changed takes the look of the backup it restores, and the text size never comes along.

## More than one device

Play on several PCs, or on a phone too? [Adding and replacing devices](devices.md) shows how they share one history, and how to set up a new device in place of an old one.
