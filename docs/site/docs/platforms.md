# Platforms and Linux

Windows and Linux are both supported in full. Every feature works on both, and every release is tested on both before it goes out. The Mac app counts your games the same way on Apple silicon and Intel Macs, and every release is started on a Mac before it goes out. The Android app counts your phone games and joins your backups as one more device.

## Support at a glance

| Platform | Status |
|---|---|
| Windows 10 and 11 | Supported |
| macOS 13.3 and later | Supported, on Apple silicon and Intel Macs |
| Linux on X11 | Supported |
| Linux on Wayland | Works for games that run through XWayland, which most games do, Proton games included, and for native Wayland games where the desktop reports idle time. On KDE Plasma, Hyprland, Sway and niri it also sees which window is in front. |
| Steam Deck | Supported in Desktop Mode as on any Linux PC, and in Game Mode through a plugin for Decky Loader once one is published, see [Steam Deck Game Mode](steam-deck.md) |
| Android 10 and later | Supported, from Android's usage history |

Settings, Detection shows what Vaultime uses on your PC right now: how it tells which window is in front, how it tells whether you are there, whether it sees controllers and how often it checks.

## Windows

Vaultime asks Windows which window is in front and when you last used the keyboard or mouse. For a game from the Microsoft Store that runs as a UWP app, in a frame Windows draws around it, it looks at the game inside the frame. Controllers count through XInput for Xbox controllers and through the reports of the controller for the rest, PlayStation, Steam and Switch controllers included. It installs for your user account and updates without an admin prompt.

## Linux on X11

Vaultime asks the X server which window is in front and listens for raw input events to know when you last used the keyboard or mouse. There is nothing extra to install. Games that keep the screensaver off, as many do, still turn idle when you leave.

## Linux on Wayland

Wayland has no common way for an app to ask which window is in front. Some desktops tell it in their own way, and there Vaultime sees which window is in front, native Wayland games included, as on X11:

- **KDE Plasma** 5.27 and later runs a small script that Vaultime loads into it while Vaultime runs. The script tells Vaultime which program the window in front belongs to, nothing else. Vaultime writes it to your session's own folder, which no other user can open, removes the file once KDE read it, and unloads the script when it quits, or at its next start after a crash.
- **Hyprland** 0.40 and later, **Sway** and **niri** tell it over their own connections for apps.

Settings, Detection then names your desktop. Vaultime keeps only which program is in front, never a window's title. On other desktops, like GNOME and COSMIC, Vaultime sees which window is in front only for games that run through XWayland, which most games do, Proton games included, so there a native Wayland game counts while you use the PC, also while another window is in front. Input to XWayland windows counts as activity on every desktop.

For whether you are there:

- **GNOME** also reports how long you have been away from any window, so idle time is right even when you use native Wayland apps in between.
- **Other desktops** report the same through the Wayland protocol `ext-idle-notify`, from its version 2 on, which tells input apart from apps that only keep the screen on. Vaultime reads it where your desktop offers it, and Settings, Detection then shows Wayland idle reports.
- **Desktops without either** see input to XWayland windows only. Input there counts, and without it the game's own activity decides, as input to native Wayland windows is not seen there.

When Vaultime cannot tell which window is in front or whether you are there, it falls back to the game's own activity: a game counts as active while it uses the processor or while input came in recently. That keeps the totals close, but a game that keeps working in a menu while you are away can count as active.

## Locked screen on Linux

While the lock screen of KDE Plasma or GNOME is up, on X11 and on Wayland, no game counts as in front, whatever window the desktop still names. These lock screens tell the system that they are up. Those of Sway, Hyprland and niri do not, so there the game behind the lock screen stays in front for Vaultime, and only input decides.

## Controllers on Linux

Vaultime reads every device the system reports as a gamepad or joystick under `/dev/input`. It never opens keyboards or mice. Most desktops give the person at the PC access to game controllers. A controller that does not open at first, as before the desktop gave access to it, is tried again at every check. If yours never gives access, controller input is not seen and the log file says so.

## Flatpak, Proton and gamescope

Steam, Heroic, Lutris and itch.io installed through Flatpak are found by discovery, and Vaultime finds the real program of games that run inside a Flatpak sandbox. Games that run through Proton or Wine are recognized by the game's own program, not by Wine's. A game that gamescope runs in a window of its own on your desktop, as with `gamescope -- %command%` in Steam's launch options, counts as in front while gamescope's window is. When gamescope runs a launcher too, as with `gamescope -e -- steam -gamepadui`, or more than one game, gamescope tells Vaultime which of them it shows, so a game there counts only while gamescope shows it, not while you browse the launcher or Steam's menu is open over it. Where gamescope cannot tell, as for a native Wayland window inside it, a game there counts while you use the PC and gamescope's window is in front. Where gamescope runs the whole screen, as in the [Steam Deck's Game Mode](steam-deck.md), gamescope tells Vaultime which window is in front, and a game counts as in front while you play it, not while Steam's menu or the Quick Access menu is open over it. There Vaultime sees key presses, touches and mouse moves in gamescope's X11 windows and controllers, and goes by the game's own activity besides, as Vaultime may not see every input there.

## Tray and keyring

- The tray icon needs `libayatana-appindicator3`. GNOME shows tray icons only with an AppIndicator extension, which Ubuntu ships. Without either, closing the window hides Vaultime all the same, so it keeps counting, and starting Vaultime again shows it. To quit it then, turn off **Keep tracking when the window is closed** and close the window.
- AppIndicator shows no tooltip, so on Linux only the tray menu counts the new games found, in its first line.
- The app menu and the dock show the logo the package installed. Vaultime 0.7 put a copy in the accent into your own icon folder, `~/.local/share/icons/hicolor`, and later versions remove those `vaultime.png` files when they start.
- Cloud backup keeps your sign-in and your account's key in the system keyring, Devices at home the key this PC pairs with, and the ledger its key, so they need a keyring service such as GNOME Keyring or KWallet. Most desktops ship one. Without one, the ledger keeps its key in a file next to its data until a keyring answers. With automatic login the keyring stays locked until something unlocks it, and the ledger's key waits for it, see [Troubleshooting](troubleshooting.md#the-ledger-waits-for-this-pcs-key).

## Android

Download `Vaultime.apk` from the [download section](https://vaultime.org/#download) and open it. Android asks once whether your browser may install apps. Vaultime then asks for usage access, which lets it read how long each app was in front. Android 15 and later hold usage access back for an app installed from a file and say they denied it. Open App info for Vaultime, which Vaultime then offers, tap the menu in its corner, choose **Allow restricted settings** and turn usage access on again. Each time it comes to the front it reads that history and [writes your phone sessions after the fact](counting.md#on-a-phone). While it is closed, it copies the usage history of the games you picked once a day, as Android keeps it for about ten days. About every hour, while the phone has a network and its battery is not low, it also reads the play that came since, backs it up to your cloud server when one is due, syncs with a paired PC while the phone is in your network at home, takes in the newer backups of your other devices and makes its daily local backup. The hourly run does this only once new play came, and Vaultime does it once more 20 minutes after you leave it, so what you changed there goes along too. It shows nothing while it works and never asks for anything then, so whatever needs you, like a locked keychain or a sign-in that ended, waits until you open Vaultime. Android runs this work less often for an app you seldom open, down to once a day after a week unopened, and some phones' battery settings stop it, so play may still wait until you open Vaultime. Android 12 and later pause apps left unopened for a few months, which stops all of it, so Home asks you to turn pausing off for Vaultime while it is on. It runs on phones, tablets and Chromebooks with a 64-bit ARM or x86 chip. `Vaultime.apk` holds the app for both, and each release on [GitHub](https://github.com/vaultime/vaultime/releases/latest) also carries a smaller APK for one of them: `Vaultime_<version>_android-arm64.apk` for almost every phone and tablet, `Vaultime_<version>_android-x86_64.apk` for Chromebooks with an Intel or AMD chip. A newer version comes as a new download, which installs over the one you have. Settings, About says when one is out.

## macOS

One app runs on Apple silicon and Intel Macs with macOS 13.3 or later. Download `Vaultime.dmg` from the [download section](https://vaultime.org/#download), open it, drag Vaultime to Applications and open it from there.

- Apple signs only the apps of its paid program, so macOS refuses Vaultime the first time you open it. Open System Settings, Privacy & Security, pick **Open Anyway** where it names Vaultime and confirm with your password. macOS asks this only once, and updates open without it. Every version carries the same certificate of Vaultime's own, which each release checks before it goes out.
- Vaultime asks macOS which app is in front and how long ago you last used the keyboard, mouse or trackpad. Neither needs a permission.
- While it runs, Vaultime asks macOS to leave it out of App Nap, so a game counts in full while the window waits in the menu bar. Your Mac still sleeps when you leave it.
- Controllers count as activity, also while a game is in front: Xbox, PlayStation and the other controllers macOS supports, through Apple's Game Controller framework. Their buttons, sticks and triggers count, their motion sensors do not. macOS 15.4 kept controller input from apps in the background, which macOS 15.5 fixed.
- Discover reads the games of Steam, the Epic Games Launcher, GOG Galaxy, Heroic and the itch.io app, each as the program inside its app bundle, which is what runs. Your Applications folders hold every app, so there it offers only the apps whose own category says game, as the App Store sorts apps, and of each only that one program, none of the helpers inside it. **Seen running** takes only those games from there too. A scan of another folder you pick lists every app in it.
- With its window closed, Vaultime waits in the menu bar and the Dock. Its mark in the menu bar takes the color of the bar instead of your accent, and a click on it opens its menu. A click on Vaultime in the Dock brings the window back, also when the notch or your Menu Bar settings hide the mark.
- **Start when you log in** follows System Settings, General, Login Items. If you turn Vaultime off there, only System Settings can turn it on again, so Settings says so and **Open Login Items** takes you there. A copy that macOS opened from the disk image or from Downloads runs from a place macOS clears when the Mac restarts, so it cannot start when you log in. Settings says so until you move Vaultime to Applications and open it from there.
- ++Cmd+[++ and ++Cmd+]++ go back and forward, as in Safari, while no field, menu or dialog has the focus. **Settings…** in the Vaultime menu opens Settings, as ++Cmd+,++ does, also from a field or the command palette. Both wait while another dialog is open, so what you typed there stays.
- On macOS 15 and later, pairing with your devices at home and a Vaultime server on your network need your permission for the local network, which macOS asks for the first time Vaultime reaches one. You find it again in System Settings, Privacy & Security, Local Network. As Apple does not sign Vaultime, macOS may fail the connection without asking, or ask again after an update. With the macOS firewall on, macOS also asks whether Vaultime may take connections the first time it listens for your devices at home, and may ask again after an update. It hears for the devices that paired by a code of the Mac whenever Vaultime runs, and takes connections while a pairing code is open and for up to 20 seconds after it answered one of them.
- A [sync folder](backups.md#sync-folder) or a folder for [automatic backups](backups.md#local-backups) in Documents, Desktop, Downloads, iCloud Drive or on another drive, also through a link, needs your permission too, which macOS asks for the first time Vaultime copies a backup there. Vaultime waits with such a folder until you opened its window once, so macOS never asks while the window is still closed after a start at login. Meanwhile the daily backups go to the `backups` folder inside the data folder, a sync folder that macOS does not ask about gets them as before, and the first check after the window showed carries them into your folder. As Apple does not sign Vaultime, macOS may ask again after an update. Until you allow it, the backups of the Mac stay out of the folder, and a failed automatic backup in **History** offers **Open Privacy settings**, which opens System Settings, Privacy & Security, Files & Folders.
- It updates itself as on Windows and Linux. It looks for a new version when it starts and every few hours and installs it when you pick **Update and restart**. A copy that macOS opened from the disk image or from Downloads runs from a place no update may change, so Settings, About says to move Vaultime to Applications first.
- The keychain notes which build of Vaultime put a key there, also between versions of one certificate, so after each update macOS asks before Vaultime reads its keys again. Until you allow it, the key of the ledger waits: pick **Unlock** under Settings, This Mac, enter your password and choose **Always Allow**. macOS may ask once for each key Vaultime keeps there, and then not again until the next update.
