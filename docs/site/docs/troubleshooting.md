# Troubleshooting

Answers to the questions that come up most, and where to look when tracking does not do what you expect.

## Where to look first

Settings, Detection
: Shows whether tracking runs and how Vaultime tells which window is in front, whether you are there and whether it sees controllers.

The game's page
: Under Tracking it shows the program Vaultime watches and how the game is recognized. The event log lists the newest events recorded for its sessions, such as flags and corrections.

The log files
: Vaultime writes what it does to log files, which Settings, About, **Open the log folder** shows. On Windows they are in `%LOCALAPPDATA%\com.vaultime.app\logs`, on Linux in `~/.local/share/com.vaultime.app/logs`, where the Steam Deck's Game Mode writes the same files, and on a Mac in `~/Library/Logs/com.vaultime.app`. A file is rotated at about 2 MB and the last three are kept. On Android they stay inside the app, and **Save the log** under Settings, About saves them into one text file where you pick.

## Tracking

### A game does not show up in Discover

Add it by hand with **Add a game** and pick its program. Discovery reads the common launchers and a few usual folders, so games installed elsewhere are not found. See [Home and the library](library.md#add-a-game-by-hand).

### Android denies Vaultime usage access

Android 15 and later hold usage access back for an app installed from a file, like `Vaultime.apk` from the website, and say they denied the access or keep its switch grey. Once you tapped **Give usage access** in the setup of Vaultime or **Allow usage access** on Home, either one offers **Open App info**, which opens App info for Vaultime. There, tap the menu in its corner, choose **Allow restricted settings** and confirm, then turn usage access on again. The menu shows this choice only after Android refused once.

### Home says play may show twice

On a phone, Home says "This device's clock may have been set while Vaultime could not follow it, so play from 3 to 5 December may show twice." Android tells Vaultime each time the phone starts and each time its clock is set, also while Vaultime is closed, but not while it is force stopped, in App info or by a phone that does so to save battery, until you open it again. Before Vaultime was set up or updated to a version that follows the clock, nothing told it either, and a phone whose storage ran full may have kept Vaultime from noting it. If the phone restarted or its clock was set meanwhile, Vaultime cannot tell how far Android moved the times of the play it read before. Play it then reads from those days keeps the times Android lists, and its lines in the journal say the times may be off. Play that Android lists at the time of play Vaultime read before counts as that play, so the same time is never written twice.

Check those days in the journal. A session that shows the same play as one before it, at another time, can lose its time on the phone with **Correct the time** and **Take out all its time** once it ended, see [Correct a session](journal-and-stats.md#correct-a-session). Then pick **Hide** on Home. To keep it from happening, leave Vaultime running in the background and turn off any setting that force stops apps.

### A game runs but no session starts

- Open the game's page and check the program under Tracking. Vaultime follows a game that its launcher moved or installed again elsewhere with its next look through your launchers, or once you open **Discover**, and one you added by hand when its updater puts each version in a folder named by it, like `version-` and a hash, `app-1.4.2` or `1.4.2`. After any other move or update the game may start from a new path, and **Edit** points it at the right one.
- Some games start through a small launcher program first. If the game came from a launcher Vaultime reads, other than Legacy Games, Big Fish and Lutris, any game program in its install folder counts. For a game of those three or one you added by hand, pick the program that runs while you play, not the launcher.
- Check that the program is not listed under Settings, Ignored programs.
- Games that came from another PC are never tracked here.
- Settings, Detection should say that tracking runs.

### Time counts as idle while I play

- With a controller on Windows, Settings, Detection shows how many controllers Vaultime sees. One that is not an Xbox controller shows up there once it has sent its first report, most at once and some only after the first press. A controller that a tool such as HidHide hides from other programs is not seen.
- On Linux, check that your user can read the controller's device under `/dev/input`. The log says when it cannot.
- In a game you play in a window next to other things, switch on **Count background games as active**.
- If you watch cutscenes or wait in queues without touching anything, raise **Count as idle after** under Settings, Tracking.

### Controller play counts as idle

See the first two points above. Vaultime also ignores small stick and trigger movement, so a controller resting on the table does not keep a game active.

### Idle time looks wrong on Wayland

Settings, Detection says where Vaultime reads the idle time from. GNOME's idle monitor and the Wayland idle reports of other desktops see input to every window. Where your desktop offers neither, Vaultime sees only input to XWayland windows. Input there counts, and without it the game's own activity decides whether you play, as input to native Wayland windows is not seen, see [Platforms and Linux](platforms.md#linux-on-wayland). Updating the desktop to a release that offers `ext-idle-notify` in version 2 brings the idle reports.

### A launcher counts as playtime

Open the launcher's game page and switch on **Count only when no other game runs**. Its time beside other games is set aside. If the launcher is not a game at all, delete it and check *It is not a game*.

### A game left running overnight counted as play

Most of that time should be idle already. To take it out, point at the session and pick **Correct the time**, then **Count it only until a time**. See [Correct a session](journal-and-stats.md#correct-a-session).

## Labels

### Why is a session Suspicious?

The reason is under the session in the journal and in the game's event log. The usual cause is a system clock far off that Windows or a time service set right while a game ran, as after a start with a wrong hardware clock, so let the clock settle before you play. Changes of up to two minutes in all keep a session Local. A session an older Vaultime flagged for a smaller change keeps its label, and its line says how far the clock moved. The label stays, even after a correction, so that a flag cannot be hidden. See [Trust labels](trust-labels.md#what-makes-a-session-suspicious).

### Why is a session Recovered?

Vaultime was not running when the session ended, for example after a crash, a power cut or when it was ended from the task manager. It closed the session on its next start with the time up to its last note. When the system asks Vaultime to quit, as at a logout or a shutdown, it closes its sessions first, as **Quit Vaultime** in the tray does. On GNOME, Budgie, Cinnamon, MATE, KDE Plasma and XFCE the desktop also tells Vaultime as you log out, and a shutdown on any Linux desktop waits a moment for it, so it closes them before the desktop goes, the AppImage's too. A logout on a desktop started without a session manager, as Sway, Hyprland or niri started from a console, tells nothing, so where the desktop goes before the system asks Vaultime to quit, Vaultime ends with it, which leaves a running session to close as Recovered, whatever package it came from. Where the system asks first, as when it ends the login session, Vaultime closes its sessions, the AppImage's too, as it runs from a copy of itself that stays when the system ends the AppImage's mount in that moment, see [Platforms and Linux](platforms.md#the-appimage). Where no copy can be made, as on a full disk, the AppImage runs from its mount, so a logout or a shutdown may then leave a session to close as Recovered, and its log says why. Once that is fixed, as by freeing some space, the next start makes the copy. After two starts in a row from its copy crashed before they got up, though the copy read whole, the AppImage runs from its mount until the PC starts again or the AppImage changes.

### Settings says sessions are missing

Sessions the ledger knows are gone from the history without a note that you removed them. That happens when the database was edited, replaced with an older copy outside Vaultime or damaged. A backup from before it happened still holds them.

## Cloud backup

### No Vaultime server answers at that address

Check the address for typing errors and that the server runs. Vaultime reaches servers over https only, so the address needs a certificate, as [Your own server](own-server.md) sets up. Plain http works only for a server on the same PC.

### The server's certificate has run out or names another server

Vaultime refuses a certificate that has run out, is not valid yet or names another server than the address you typed, and says which. Renew the certificate on the server, which Caddy and most authorities at home do by themselves, connect with the address the certificate names, and check the date and time of the device, as a clock that is off makes a valid certificate look out of date. A phone that joined through an authority your PC trusts says when the authority's own certificate has run out: renew the authority, then sign out on the phone and scan a new code from the PC. A certificate refused for any other reason, as one that was revoked, says that it does not pass the device's checks.

### This server runs an older Vaultime

This version needs a server of 0.8 or later to connect, sign in and back up, and one of 0.9 or later to create an account, set a new password or recovery key, use **Forgot your password?**, delete the account, move from 0.7 or let a phone join. Until then those steps say its owner needs to update it. Whoever runs the server updates it, see [Your own server](own-server.md#updates). Your local history and local backups are not affected.

### A paired computer does not answer

Under Settings, Devices at home, the device says why it did not reach the computer, a PC calling itself This PC:

- **This device is in no network at home now**: connect it to your network at home, a phone over Wi-Fi or Ethernet.
- **This device is in no network where it reached the computer before**: it looks only in a network where it paired or synced with the computer. Sync in that one, or remove the computer and pair again in this one.
- **This device sends what is meant for the network at home elsewhere**: a VPN takes the traffic of your network at home. Let it leave the local network alone, a setting often named local network access or split tunneling.
- **Vaultime did not find the computer in this network**: check that the computer is on, that Vaultime runs there and that no firewall keeps Vaultime out. Both clocks must show the right time, less than 15 minutes apart, as the ports change with the time. Right after Vaultime started on the computer, a device whose clock runs behind finds it once its clock passed that start. A computer that forgot the device answers it no more: remove the computer on the device, pick **Forget now** and pair again.
- **The computer answered in this network but did not take the connection**: its firewall lets Vaultime hear the device but keeps the connection out.

On a Windows computer, a firewall prompt answered with Cancel keeps Vaultime out. Open Windows Security, Firewall and network protection, Allow an app through firewall, and tick Private for Vaultime. A device that finds no way into a Windows computer says so.

On a Linux PC with a firewall, the computer or one paired with it, open the ports from 49152 to 65535 for TCP and UDP to your network at home alone, as a firewall lets in the answers to a message sent to the whole network only by such a rule. With firewalld, for a network at home of 192.168.1.0/24, the range `ip route` names:

```
sudo firewall-cmd --permanent --zone=home --add-source=192.168.1.0/24
sudo firewall-cmd --permanent --zone=home --add-port=49152-65535/tcp --add-port=49152-65535/udp
sudo firewall-cmd --reload
```

With ufw:

```
sudo ufw allow from 192.168.1.0/24 to any port 49152:65535 proto udp
sudo ufw allow from 192.168.1.0/24 to any port 49152:65535 proto tcp
```

A first sync with many images can take longer than one connection may last, and the next sync goes on with what is left. Each device's half of a sync gets its own time, so a long half of the computer's never leaves the device's play waiting. A computer busy with other syncs is tried again a few times within half a minute. On Android 17 and later, allow Nearby devices for Vaultime in Android's settings.

### The computer no longer has this device among its paired devices

The computer forgot this device under Devices at home. Remove the computer under Settings, Devices at home on this device too, pick **Forget now** if its row keeps saying Removing, and pair them again if they should sync.

### The computer removed this device

The computer removed this device under Devices at home, so the pairing ended here too, and this device let go of the backup the computer handed over. The play that came in stays. Pick **Forget** to take the row away, which Vaultime also does by itself after 30 days, and pair again if they should sync.

### A paired device says Removing

You removed it, and it has not heard yet. A PC tells a device it removed on the device's next sync, and a device tells its PC once it reaches it. Nothing passes between the two meanwhile. If the other device is gone for good or no longer runs Vaultime, pick **Forget now**, or let Vaultime let go of it by itself 30 days after you removed it. If it still lists this one, remove it there too.

### A paired device runs an older Vaultime

When one of two paired devices runs a newer Vaultime whose backups the other cannot read yet, a sync says so on both, and each still takes the play it can read. Update Vaultime on the older one, from the [website](https://vaultime.org/#download) or the store you installed it from, to get the newer one's play there too.

### Signing in or pairing fails on Linux

The sign-in, the certificate of a server you trusted, the key this PC pairs with and the key of its ledger are kept in the system keyring. If an error mentions secure storage, install and start a keyring service such as GNOME Keyring or KWallet. While the keyring cannot be read, Vaultime reaches no cloud server and says that the keyring could not be read, as it cannot tell whether you trusted a certificate of the server's own. While it takes no writes, Vaultime renews no sign-in, so the one the keyring holds keeps working once it takes them again. A sync or a cloud backup in the background never has the keyring ask to be unlocked. Vaultime reads the sign-in and the key the first time its window comes to the front after it started, which may ask, so while the keyring stays locked, the Cloud page and the device's row under Devices at home say so. Pick **Unlock** there, and Vaultime holds them until it closes.

### The ledger waits for this PC's key

Settings, This PC, or This Mac on a Mac, says the credential store is locked: the store that keeps the key of the ledger would have asked for its password at the start, which Vaultime leaves until you use it. This happens with a Linux keyring that does not unlock at sign-in, as with automatic login, and on a Mac after each update, as its keychain asks again for every new build. Tracking goes on, and the play waits to be signed. Pick **Unlock** there and enter the store's password. Until then nothing is shared with your other devices, the sync folder or the cloud. When the store no longer opens, as after its password was forgotten or the keyring was removed, **Sign with a new key** appears after a try. Your other devices then ask you once to confirm the new key.

### This device is no longer signed in

The server ends a sign-in that went 30 days without reaching it, after a new password, or when another device removed this one, and the Cloud page then says so. Sign in again there with your username and password. Your backups on the server and your local history stay as they are.

### I forgot my password

Pick **Forgot your password?** under Sign in on the Cloud page and set a new one with your recovery key. Without the password and the recovery key nobody can open your cloud backups, whoever runs the server included. A device that is still signed in keeps its history and can still restore your backups, so create a new account there and back up to it. Your local history and local backups depend on neither.

### The password or the recovery key changed meanwhile

Another device changed the account's password or recovery key while this one signed in, set a new password with the recovery key or made a change to the account. The server refuses what was begun before such a change. Try again, with the new password if there is one.

### The email of an account of 0.7 does not sign in

An account made with Vaultime 0.7 signs in with its email only once a PC still signed in to it with 0.7 moved it, see [Moving from 0.7](backups.md#moving-from-07). Until then the sign-in says the username or password is wrong. Install the newest Vaultime from the [website](https://vaultime.org/#download) on such a PC and pick **Move your account** there. If no PC is still signed in with 0.7, the account cannot move: create a new account.

### I forgot the password of 0.7

Moving an account of 0.7 asks for the password you signed in with on 0.7, which the server checks against what a server of 0.7 kept. Without it the account cannot move: pick **Sign out instead** and create a new account. Your local history and local backups stay as they are.

### I forgot the backup passphrase of 0.7

Moving an account of 0.7 asks for it only on a PC where it was never entered. Move the account from a PC of yours that had it entered instead. If none did, the backups made with 0.7 cannot be opened: pick **Sign out instead** and create a new account.

### The server's cleanup of this account has failed

Once an hour the server removes the old backups your account no longer keeps and the images no backup needs. While that fails for your account, the Cloud page says for how long. Nothing is lost, but no space is freed, so the account may fill up and new backups fail. Whoever runs the server finds the reason in its log, see [Your own server](own-server.md).

### A backup comes from a newer Vaultime

Vaultime reads backups of a newer version, from a file, a sync folder or the cloud, as long as that version changed nothing in what backups hold. When it did, Vaultime says so and leaves the backup alone. Update Vaultime on this PC from the [website](https://vaultime.org/#download) and try again.

### A game is called Game not in the backup

A backup held play of a game, or of a device, without the row that names it, which no Vaultime writes, so it was damaged or made by hand, or a restore with an earlier version took in such a backup. Vaultime keeps every session of that play under a stand-in with the game's id, called Game not in the backup, numbered when there are several, and a device it lacks becomes PC not in the backup, on a phone Device not in the backup, numbered the same way, whose sessions only the device it stands in for corrects. A session whose record is gone too comes back only where its events check against the ledger's pins of it, and is left out otherwise. One of this PC left running comes back closed as Recovered, as after a crash. A stand-in has no program, so Vaultime never tracks it. Link it to the game it is under **Counts as** on its page, so its sessions count for that game, or remove it with its sessions. A later merge of a backup that holds the real game or device, as one of the PC that played it, puts it in place of its stand-in where that merge brings play, or else where the key that wrote the backup's newest ledger entry counts here for that PC, unless you renamed the stand-in or gave it a program. Should the stand-ins of a library not go in, as on a failing drive, it makes no backup, merges nothing and shares nothing until they do, and its backup history says why. Vaultime tries again by itself and at every start, and restoring an earlier backup is a way out too.

## Starting

### macOS refuses to open Vaultime

Apple signs only the apps of its paid program, so the first time you open Vaultime, macOS says it could not check it and does not open it. Pick **Open Anyway** once, as [Getting started](getting-started.md#macos) shows.

### Vaultime says it runs already

Vaultime runs once on your desktop, as two would count every game twice, and the one that runs holds a lock on its data folder. Its window opens from its icon in the tray, or the menu bar on a Mac. A start from the login item that finds Vaultime running ends without a word.

### Vaultime says it is still finishing its quit

A Vaultime that quits, as after you quit it, at a logout or for an update, closes its sessions and backs up first, and a start meanwhile waits up to 120 seconds for it. When that takes longer, as for a large backup on a slow drive, the start says so and ends, from the login item without a word. Start Vaultime again in a moment. Nothing was changed.

### A phone says another run of Vaultime still holds its data folder

Android started Vaultime anew while it still ended the last run, which holds the data folder, and the new run waited up to 10 seconds for it. Close Vaultime in the list of recent apps, so this run ends too, wait a moment and open it again. If it still says so, restart the phone. Nothing was changed.

### Vaultime says another program is using its database

A program such as a sync tool or a virus scanner holds the database file. Close it, or wait a moment, and start Vaultime again. Nothing was changed.

### Vaultime says it could not read the id of this PC

Each PC keeps its id in the file `device-id` in its data folder, and its sessions and ledger go by it. When a program such as a sync tool or a virus scanner holds that file as Vaultime starts, Vaultime stops instead of going on under another id. Close that program, or wait a moment, and start Vaultime again. When the file is gone or damaged, Vaultime takes the id its ledger names and writes the file again. When the file names another PC than the ledger does, as one copied from another PC would, Vaultime stops and names both. Delete the file then and start Vaultime again, so it takes the id the ledger names. A restore that took over another PC and went down before it wrote the file is the exception: the ledger's signed note of the takeover names the PC this one continues as, and the start writes the file itself. Only when the ledger cannot say either, as when the key files next to it are gone too, it asks you to put the file back from a copy of the data folder.

### This PC became a new PC after I copied its data folder

A data folder copied to another machine starts as a new PC, as the key that signs the old PC's ledger stays in the old machine's credential store. The old PC's play comes in as that PC's and counts, and Settings, This PC names the PC it started from. To go on as the old PC, as when you moved to this computer, pick **Continue as** there before you play or change anything on this one. See [The ledger](ledger.md#a-copied-data-folder).

### Vaultime says it could not bring in the play of a copied data folder

The restore of the backup it saved of the copied data folder failed, and nothing records before it went through. Start Vaultime again. When it keeps failing, move the backup the message names out of its folder: Vaultime then starts as a new PC without that play, and Settings, Other PCs can merge the backup later.

### Vaultime says it could not open its database

The database file is damaged, an update of Vaultime could not bring it to the new version, as on a full disk, or a program keeps Vaultime from reading it. When another program holds the whole file, as a virus scanner may for a moment, Vaultime waits up to 5 seconds, then says so and quits without this question, so start it again a little later. When a program may be using it, choose **Quit** and start Vaultime again later. Otherwise choose **Restore the backup**: Vaultime renames the database to `vaultime.db.damaged-` followed by the time, keeps it next to the new one and starts from the newest automatic backup whose database checks out, so one that a power cut or a failing disk damaged gives way to the one before. It then takes in the play this PC recorded after that backup from the renamed file, as far as it still reads, after it brought a copy of that file to the new version where the update could not: each session whose events form an unbroken chain that this PC's ledger in that file pinned with its own keys, like a merge checks a session. Sessions this PC's ledger there notes you removed since, with a game you deleted, stay removed. What you wrote since the backup comes along as a merge brings it, each the newest by the order you made it: your notes, the statuses of your games, the links between games and their removals, and choices like a title, a favorite or a hidden game. Where part of the file does not read, like the notes, the rest still comes in. The note after the start says how many sessions came in, how many stay only in the renamed file and whether part of the file did not read. The sessions of your other PCs, which the next merge brings again, and games you added since without play stay only in the renamed file too. Settings that stay with this PC, like the folder for automatic backups and the look, come back with it. Nothing is deleted, and when the restore fails, everything stays as it was. When it is cut short, as by a power cut, the next start puts the old database back and asks again.

### Vaultime says it is older than the one that last used its data

A newer version of Vaultime changed the database, and an older one would not keep what it added. Install the newest version from the [website](https://vaultime.org/#download).

## Window

### The window is too large or too small

Settings, Window picks a fixed size from Compact at 1024 by 640 to Extra large at 1920 by 1200. A size that does not fit the screen steps down to the next one. **Free** lets you resize and maximize the window yourself.

### The window opened by itself

Vaultime opens its window when you ask for it: from the tray, from the menu bar or the Dock on a Mac, by starting Vaultime again, or as it starts, unless the login item started it. On Windows it also brings the window back by itself, as it stood, when it builds it again after WebView2's main process failed, see [The window shows a blank page](#the-window-shows-a-blank-page). Each time the log notes what asked for it, like a click on the tray icon, a second start of Vaultime or the window built again, so when the window opens by itself, the log of that moment tells what opened it, see [Where to look first](#where-to-look-first).

### The window does not answer for a while

When the window and the tray answer nothing for several seconds, the log notes from when, while it lasts, and for how long once it ended, see [Where to look first](#where-to-look-first).

When the window answers but a change takes a while to come, the change waits for your library, as while a backup or a merge holds it, and what you ask of Vaultime after it starts once it is stored, in the order you asked. The log names each change that held up those after it for more than half a second, by its name and how long, never with what it carried.

### The window shows a blank page

Vaultime's pages run in a process of the system's web view, WebView2 on Windows and WebKit on macOS and Linux. When that process crashes, runs out of memory or is ended, and on Windows also when it stopped answering and still has not answered half a minute later, Vaultime loads the page again by itself. After three reloads within ten minutes, a page that fails again waits until you next open the window. When WebView2's main process fails, it takes the page along, and Vaultime builds its window again where it stood, at its size and maximized if it was. It comes back without taking the focus, unless you opened it meanwhile or it was just opening, then it comes to the front. These rebuilds count with the reloads. A window in the tray stays there while it does, and the log notes which process ended and why, see [Where to look first](#where-to-look-first).

### No tray icon on Linux

Install `libayatana-appindicator3` for a tray. On GNOME you also need an AppIndicator extension for the icon. [Tray and keyring](platforms.md#tray-and-keyring) says how Vaultime runs without either and how to quit it then.

## Report a problem

Settings, About has what a report needs.

1. Choose **Copy details**. It copies the version of Vaultime, your system, how Vaultime tells which window is in front, whether you are there and whether it sees controllers, how many controllers it sees, the size of the window and your text size. On a phone it says that play comes from the usage history. It names no games, folders or accounts.
2. Choose **Open the form**. It opens the bug report form on [GitHub](https://github.com/vaultime/vaultime/issues) with nothing filled in, as Vaultime puts nothing about you into the address. Paste the details under **Details from Vaultime**, then say what you expected and what happened.
3. On a PC, **Open the log folder** shows the log files, and on a phone **Save the log** saves them into one file. Add the part around the problem. Logs name your games and their folders, so remove anything you do not want to share publicly.

Please report security issues privately as described in the [security policy](https://github.com/vaultime/vaultime/security/policy).
