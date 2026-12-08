# Changelog

All notable changes to Vaultime will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Android

- **Vaultime on your phone.** An app for Android 10 and later counts how long your games were in front from Android's usage history, shows the same library, journal and stats as on a PC, and joins your backups as one more device, through a PC at home or your cloud server. The website's `Vaultime.apk` runs on phones as well as on Chromebooks with an Intel or AMD chip, and each release on GitHub also carries a smaller APK for each of the two, which an app like Obtainium can watch to install each new version.
- **Save your data as files on the phone.** Settings, Local backups saves a backup as one file and restores one through Android's file picker, Settings, Export saves your sessions as CSV or JSON, and the recovery key of a cloud account can be saved as a file, so a phone without a PC or a server keeps a copy where you pick.
- **The daily copy keeps going.** Android 12 and later pause apps left unopened for a few months, which stops the daily copy of the usage history. While Android may pause Vaultime, Home says so with a button to the switch that turns it off, and **Hide** takes the line away on a phone that never pauses apps.
- **Share your year on the phone.** Share your year and the share of Year in games now work on a phone too, and save the picture through Android's file picker.
- **Settings says when a newer version is out.** A phone has no updater, so Settings, About asks the website for its newest version while you look at it, and leads to the download page when one is out. It never asks in the background.
- **The privacy policy covers the phone.** It now says what the Android app reads with usage access and what it keeps of it, and that it keeps no picture of the camera when it scans a code.
- **Play reaches the journal at once.** A read of the usage history writes play that may still go on as an open session, up to the read, instead of holding it back for ten minutes. Coming back to the game within ten minutes continues that session, and the next read after that ends it with the same time it would have had in one go, also after the phone's clock was set. Crash recovery and the start of the app leave such a session open for the next read. A restore leaves it as the backup holds it, and play after it counts as a session of its own, so it never parts from a longer copy on another device. Your other devices learn from the phone's ledger, in its next backup or passed on in another device's, that a restore left the session open and say so in its line.
- **Phone play reaches your PCs right away.** A sync or backup right after you played on the phone takes the open session along, so your PCs count it up to where the phone read it, never as running now, and the phone's next sync brings its end. Its line in the journal says up to when it counts, like "Played on Pixel 9 up to 18:25", and the bar on the phone says the journal shows it already. Once the phone wrote the play after such a session as one of its own, as after a restore, a longer copy of the session on a PC counts only up to where that one starts, and a longer copy that comes later never grows over it.
- **A phone set up again counts its days once.** Every install of Vaultime on a phone notes the same id of that phone, a keyed hash of the id Android gives Vaultime, so play two installs read of the same days counts once, whatever the order you pick your games in and whatever the phone is called.
- **Photos from the camera as covers and backgrounds.** **Add image** on a game's page and **Choose a picture** in Settings, Appearance offer photos in HEIC, HEIF and AVIF too, which many phone cameras save, and Android turns them into PNG for Vaultime. AVIF needs Android 12 or later, and a phone that cannot read a photo says so.
- **One game across your phones.** A game you pick on a new phone that your old phone recorded already, as the same Android app, counts as one game with the old phone's, so the library shows it once, also after a restore. Your PCs show the games of one app from several phones as one game too. **Unlink** on the game's page keeps the two apart.

### macOS preview

- **Games count in full while the window is closed.** Vaultime asks macOS to leave it out of App Nap, which can hold its checks back while a game is in front and the window waits in the menu bar, so stretches of play could go uncounted. Your Mac still sleeps when you leave it.
- **Closing in full screen goes back to the desktop.** The window leaves full screen before it waits in the menu bar, instead of leaving an empty black Space behind, and stays if you bring it back meanwhile.
- **Open Vaultime works after Hide.** After Cmd+H, or Hide Others in another app, **Open Vaultime** in the menu bar brought nothing back.
- **No question about folders before the window showed.** A folder for automatic backups or a sync folder in Documents, Desktop, Downloads, iCloud Drive or on another drive, also one reached through a link, made macOS ask for permission at login, from a Vaultime without a window. Vaultime now waits with such a folder until you opened the window once and keeps the backup in the data folder meanwhile. When macOS refuses the folder, the failed backup in History offers **Open Privacy settings**.
- **A start at login leaves the app in front alone.** When your Mac starts Vaultime at login, it no longer takes the focus and the menu bar. Its icons in the Dock and the menu bar come up as before and open the window.
- **A start from the disk image keeps the login item.** Vaultime opened from the disk image or from Downloads runs from a copy that macOS removes when the Mac restarts. Such a start no longer points a working login item at that copy, and Start when you log in says to move Vaultime to Applications and open it from there.
- **macOS 13.3 or later.** The disk image opened on older Macs, whose WebKit cannot draw Vaultime's pages. It now asks for macOS 13.3, the first to bring a WebKit that can.
- **The window comes back after a display left.** Unplugging the display the window was on while it waited in the menu bar brought it back off screen. It now comes back in the middle of the main display.
- **Control keeps editing text.** The shortcuts took Control as well as Command, so Control+K or Control+F in a field opened the palette or the search instead of editing the text. They now take Command alone.
- **Back and forward with Command and a bracket.** Cmd+[ and Cmd+] go back and forward, as in Safari, while no field, menu or dialog has the focus. Before, only the buttons of the top bar did.
- **Settings in the Vaultime menu.** The menu bar has Settings under About. Its shortcut, Cmd and the comma key, works from a field too and opens the window at Settings.

### Cloud backup

- **Update the server first.** Cloud backup needs a Vaultime server of 0.8 or later. This version turns an older server away and says its owner needs to update it, so update the server before the apps.
- **One password, which never leaves your PC.** Cloud backup no longer asks for a separate backup passphrase. Your password, at least 15 characters, opens your backups on every PC that signs in with it, and Vaultime stretches it on your PC, so the server never sees it. Accounts take a username instead of an email address, and an account made before signs in with its email once a PC moved it.
- **A recovery key.** A new account gets a recovery key, shown once to copy or save as a file. It sets a new password when you forget yours. A signed-in PC can make a new one, and the old one stops working.
- **Moving from 0.7.** A PC still signed in with 0.7 moves the account with a new password, and backups made with 0.7 stay readable. Your other PCs then sign in with the new password.
- **Sign out the other PCs.** Changing the password signs your other PCs out unless you turn that off, and **Remove** under Your devices signs one out.
- **Add a phone by QR code.** **Add a phone** under Your devices shows a code that Vaultime on a phone scans to join your account without a password. The phone gets in once both screens show the same digits and you let it in on the PC.
- **A copy of a PC is noticed.** When another copy of Vaultime backs up as this PC, as after copying its data folder, the server turns this one away and the Cloud page asks which one you use. A restore gives this PC a new key that its old one hands over to, and a merge from the cloud refuses a backup older than one it merged before.
- **The daily backup waits for a change.** A day with nothing new uploads no backup.
- **No empty PC in your account.** A device backs up to the cloud or the sync folder by itself only once it holds something of yours of its own: play it recorded, or a change you made to its library, like a cover, a status, a note, a link or a title. So signing in only to restore a backup leaves no empty PC in your account.
- **PCs you know only through others.** From the cloud, a PC whose sessions came only through your other PCs so far is taken at its word for the keys it registered with the server, as on a first merge, instead of asking you to confirm its key.
- **A clock far ahead no longer renews the sign-in on every request.** On a PC whose clock ran far ahead, each cloud request renewed the sign-in until the server refused it.
- **No keyring prompt out of nowhere.** The daily backup and the merges that come in by themselves never have the system ask to unlock its keyring or keychain. Vaultime reads the sign-in the first time its window comes to the front, and while the store stays locked, the Cloud page says so and **Unlock** asks for it.
- **Merges download less.** Merging the cloud backup of another PC downloads only the covers of the games it brings in, not every image of that backup.

### Backups

- **A takeover cut short no longer stops the start.** When a new install that took over the PC whose backup it restored went down between writing that PC's id and putting the restored history in place, its next start stopped and asked you to delete the file `device-id`. The id and keys are now written only once the restored history is in place, and a start after a crash there finishes the takeover from the ledger's signed note of it.
- **Restore a backup file on a PC.** Settings, Local backups, **Restore from a file** opens a backup saved as one zip file, like one a phone saved, with the same preview as a backup folder.
- **Pair your phone or another PC at home.** Settings, Devices at home pairs a phone or another PC with this one over your network at home, by a QR code or a code to type, once you let it pair. Paired devices then hand each other their newest play directly, encrypted and without a server: a phone while Vaultime is in front, a PC every hour, and either one when you pick Sync now. Before each sync the device looks for the PC in a network at home where it reached it before, so a new address from the router needs no new pairing. While the system keeps its credential store locked, a sync says so, and **Unlock** reads the key.
- **Backups of a newer Vaultime.** A backup, a sync folder or a cloud backup from a PC with a newer Vaultime came in only once this PC had every update that one had, even an update that only made lookups faster. From this version on, such backups come in, and only a backup whose data this Vaultime cannot read waits for the update.
- **Cancel stops a pairing.** Cancel on the device, or closing the code on the PC, stops a pairing until the device accepted the PC, and your first answer on the PC stands. Each side keeps a pairing only once the other confirmed it, so a connection that drops in the middle leaves neither side paired.
- **Remove ends a pairing on both devices.** A PC tells a device it removed on that device's next sync, and a device tells its PC at once, or once it reaches it again. From the moment you remove it, nothing passes between the two, and each lets go of the backup the other handed over. Until the other device heard it, its row says so, with **Forget now** for a device that is gone for good, and a device the other one removed says so on its row. Vaultime lets go of either row by itself after 30 days.
- **A device has to prove who it is.** Each side signs a pairing with the key of its ledger. A device that names one Vaultime knows but cannot sign with a key known for it only says it is that device, which the PC shows before you let it in. It pairs, its play waits for you to confirm its key with Merge, and it never takes the place of a device paired with another key. A phone that joins your cloud account by QR code, and the computer it joins through, are weighed the same way, so the two accept and refuse the same devices.
- **The privacy policy covers pairing.** It now says what paired devices hand each other and keep, and what a server keeps for the few minutes a phone joins by QR code.
- **No restart after a restore.** Tracking goes on right after a restore, also one that makes a fresh install continue as the PC whose backup it restores, which tracked nothing until Vaultime restarted. Settings and the Cloud page no longer ask for a restart.
- **The games of a restored PC stay its own.** Restoring the backup of another PC without continuing as it keeps that PC's games out of this PC's tracking, as a merge does.
- **Merge a backup file.** Settings, Other PCs, **Pick a file** merges a backup saved as one zip file, as a phone saves one.
- **Devices you paired come in by themselves.** A device this PC trusts from a pairing or from the code a phone joined by needs no first merge by hand from the sync folder or the cloud. Its newer backups come in by themselves there too.
- **A clock that ran ahead no longer holds up merges.** Which backup of a device is newer goes by the backup itself and how far its ledger goes, never by the clock of the device that made it, in the sync folder, in the cloud and between paired devices. A backup that only changed notes or statuses comes in as well.
- **Old copies stay out.** A backup older than one of the same device merged here before no longer comes in, from the cloud, the sync folder, a paired device or a file, so play removed on that device cannot come back. The merge says what to do.
- **What a merge noted comes with its play.** How far each device's ledger went is noted in the same step that brings its play, so a merge that stops halfway leaves neither.
- **The note or status set last wins, whatever the clocks.** Notes and statuses from several devices were ordered by the clock of the device that set them, so one set on a PC whose clock ran behind could lose to an older one. A note or status you set after another device's came in now counts as later on every device.
- **A link shows on every device.** A link you made between games of two PCs reached a third PC only when the backup with the link came in before the other game, so the order of backups decided whether it showed one game or two. Links and links you removed now travel with every merge and show the same on every device, and a link removed on one device stays removed until you link the games again.
- **A move into place waits for the disk on Windows.** Windows could keep a key file or a backup's manifest that Vaultime had just moved into place in its cache, so a power cut right after could bring back the old ledger key or leave the backup without its manifest. Vaultime now waits until the move is on the disk, as it already did on Linux and macOS.
- **Key files survive a power cut.** The ledger's key files were written without waiting for the disk, and the list of keys was added to in place, so a power cut could leave an empty key file, which made a new key without a handover, or a list cut short. They are now written whole beside the old ones, waited for and moved in place.
- **Older keys of a PC count after a lost key list.** When the file `device-keys` next to the database was lost, sessions recorded under the PC's earlier keys turned Suspicious. Vaultime now also reads those keys from the ledger, where each new key names the one before it and a takeover names the keys it took over, and lists them in the file again.
- **A restore cut short keeps the handover.** A PC that went down after a restore wrote its new key and before it put the restored history in place began the new key without the old key's handover, so your other PCs asked you to confirm it. The new key's first entry now carries the handover in that case too, from the key that signed last when it went down more than once.
- **Play passed on by another device comes in at once.** Play of a PC that reached this one through another device, like your phone, counted only with that PC's own backup, so a merge that ran by itself left it out for up to two days and then asked you. A merge now takes in the ledgers of the devices whose play a backup passes on, as they wrote them, and such play comes in at once when its own PC's ledger vouches for it. Backups of older versions still wait as before.
- **A changed ledger no longer stops merges for good.** Once the ledger of a PC was changed outside Vaultime, every merge on it was refused from then on, and its backups were refused on your other PCs. The PC now goes on under a new key that the old one hands over to, in an entry that names the break. The sessions the changed ledger covered stay Suspicious, and Settings still says Changed.
- **A changed ledger keeps the trust it noted.** Once the ledger of a PC was changed outside Vaultime, the trust it had given your other PCs and the PC it took over no longer counted from it. Each such entry now counts by its own signature, as only that PC's key writes one, while the sessions the ledger covers stay Suspicious.
- **A first start cut short keeps your play.** When a PC went down on its first start after an update from a version without a ledger, after Vaultime made its key and before the ledger began, the next start took the ledger for emptied, so every session turned Suspicious. The new key is now noted as not begun until the ledger began, and the next start finishes what the first one left.
- **The ledger's key moves into the credential store.** The key that signs a PC's ledger leaves the file `device-key` for the system's credential store, kept on the PC alone on Windows, so copies of the data folder and backups made by other tools no longer carry it. The key files of earlier versions move in at the first start and go at a later one that still finds every key there. A machine without a credential store keeps the key in its file until one answers. Going back to an older version afterwards gives the PC a new key, which your other PCs ask you once to confirm, and this version goes on with that key once you update again.
- **A copied data folder becomes a PC of its own.** A data folder copied to another machine no longer runs as a second copy of the same PC, whose play never reached the other. It starts as a new PC that holds the old one's play as that PC's, names the PC it was copied from under Settings, This PC, and keeps the copied database as a backup. Until it holds play or changes of its own, **Continue as** there makes it continue as the old PC instead, for a move to a new computer.
- **Play waits for a locked credential store.** When the store would ask for its password at a start, as a Linux keyring with automatic login or a Mac after an update of the preview, tracking goes on and the ledger signs the play once the key reads, by itself or with **Unlock** under Settings, This PC. Nothing is shared or merged by itself meanwhile, and **Sign with a new key** goes on when the store no longer opens.
- **An emptied ledger vouches for nothing.** When the ledger of a PC was emptied outside Vaultime, the next start took in every session again as if the ledger began then, so sessions changed before counted as Local. They now turn Suspicious, and the ledger goes on under a new key that the old one hands over to.
- **A ledger that cannot begin stops the start.** Vaultime only noted it in its log and went on, so the play it recorded then had no pins and turned Suspicious later. It now says so and stops, and the next start begins the ledger with the sessions it finds.
- **Continuing as your old PC keeps a game's real end.** When the backup a new PC continued from was made while a game ran, the session was closed at its last saved time, and the longer end another PC took in later stayed out. It now stays open, counted up to that time, until a merge brings the end it had.
- **Recorded play counts before play added by hand.** Play you added by hand that overlaps active play of the same game another device recorded, as when you added a session for the laptop before the laptop's own record came in, shared its time with that record, so the record showed less than it played. The record now counts in full and the time added by hand only around it, on every device the same, and both sessions stay.
- **A merge note that does not read stops merges.** Should Vaultime's note of how far another device's ledger went not read, as after a change to the database outside Vaultime, it counted as empty, so an older copy of that device came in. Merges of that device now stop and say what to do.
- **Play counted once.** A phone that read its usage history again after it restored an older backup of its own could bring the same play twice under two ids. It now comes in once.
- **Restores stay in step with merges.** After a restore, what its backup had merged counts as merged, so play of your other devices that the restored history lacks comes in once with their next merge, and an older copy of a device stays out.
- **One game per Android app, every way.** The phone games of one app show as one game, whichever backup brought them and in what order: your phone's own game of the app, else the one added first on any phone, the same on every device without a game of its own for the app. The app keeps its title, cover, favorite and hidden state when another of its games takes over showing it.
- **Relayed play waits for its own device.** Play of a device this PC trusts that came through another device waits up to two days for its own device's backup, which brings it vouched, instead of making the whole merge wait for you. A clock of that device that runs ahead cannot stretch the wait.
- **A waiting backup tries again when that can help.** A backup with a new key comes in by itself once this PC trusts that key, as after you confirmed it or paired, and one with sessions that fail their check also after another merge took play in. When a backup with a new key brings nothing new, **Merge** still records that you trust the key.
- **A first merge that brings nothing still counts.** Merging a PC whose backup holds no finished play yet records that you trust it, so its newer backups come in by themselves.
- **Fewer downloads and copies.** A backup refused for what it holds, like one from a newer Vaultime, is downloaded or copied from the sync folder once until a newer one comes, while one cut short, still syncing or met by a busy PC is tried again at the next check. A paired device no longer hands over a backup this PC refused at every sync, and the sync folder finds each PC's newest backup without opening every one it keeps.
- **Undo a restore.** Before every restore, from a folder, a file, the sync folder or the cloud, Vaultime saves a backup of what it replaces, also while automatic backups are off. **History** lists it as Before a restore, and restoring it undoes the restore.
- **Play before a crash gets its backup.** When Vaultime ended without its backup on quit, as in a crash, a power cut or while a merge still ran, the next backup came only a day later. The next start now makes it, once something changed and the newest backup is an hour old.
- **A backup drive that is away holds up nothing.** The backups Vaultime saves before a merge and for paired devices stay in the data folder, so merges no longer fail or wait while the folder you picked is on a drive that is away or slow. A daily backup no longer makes that folder anew on the system disk while its drive is unplugged. It fails instead, and **History** shows it first with why until a backup gets through. A sync folder you pick meanwhile is kept and gets a backup once the drive is back. When the database does not open, Vaultime looks for a backup to start from in both folders.
- **A slow backup folder holds up nothing.** A daily backup into the folder you picked, like one on a NAS, held up merges, restores, uploads and paired devices for as long as it took to write. It now takes what it holds in a moment and writes it while they go on, and quitting never waits for it.
- **Daily backups read images less often.** An automatic backup read every unchanged image up to three times, now twice. It also no longer links an earlier copy whose bytes went bad into the next backup, and puts a sound copy back into the older backups that shared the bad one, so restoring them brings the image back.
- **Picking a sync folder keeps your restore points.** Each pick of a sync folder made a new daily backup, so trying a few folders pushed out the daily ones. Vaultime now copies the newest backup there when nothing changed.
- **Damaged backups in the sync folder are replaced.** Covers went into the sync folder unchecked, so a damaged one stayed there and your other PCs left it out for good, and a damaged database of the same size counted as whole. Each cover and database is now checked as it goes in, a new backup replaces a cover that got damaged there, and every copy replaces a database that did.
- **Backups survive a power cut.** A backup could count as whole while its files had not all reached the disk, so a power cut right after it could leave a backup that does not restore. Each file of a backup, and of its copy in the sync folder, now reaches the disk before the manifest that makes it whole. When the database does not open, Vaultime starts from the newest automatic backup whose database checks out.
- **A backup ahead of the clock no longer stops the daily one.** A backup whose time lay ahead of the clock, as after the clock was set back, counted as just made, so no daily backup came until the clock caught up. It now makes the next one due.
- **The newest backup stays when the clock goes back.** Automatic backups and those for paired devices went by the time in their names, so after the clock was set back each new one counted as the oldest and was deleted right away, and a paired phone's play no longer reached the PC. Automatic backups now go first by the history they hold, as this PC's ledger notes it, and each takes the next place in a line Vaultime keeps beside the database for backups of the same history, the one just written is never deleted, and how old a backup of this run is goes by a clock that counts through sleep and that no one sets, so a clock that jumps ahead makes no daily backup early either.
- **Quitting never waits on a backup folder.** The backup on quit now goes to the data folder, so a folder you picked on a drive that is away or a share that does not answer no longer holds up quitting. The next backup carries it into that folder once it is there.
- **A preview left behind no longer stops merges.** A copy that a merge or restore preview read and that could not be removed afterwards, or that a preview which failed left behind, counted as a preview still open, so the backups of that PC no longer came in by themselves until Vaultime started again. Only a preview you have open holds them back now, and closing one says when its copy could not be removed.
- **A damaged database keeps its newest play.** When the database did not open and Vaultime started from the newest automatic backup, the play recorded since stayed only in the database set aside. Vaultime now takes in from it each session of this PC that still reads and checks out against this PC's own ledger, and says how many came in.
- **Backups you turned off stay off.** When the settings of automatic backups did not read, Vaultime made them anyway, in the data folder, also while you had turned them off or picked another folder. It now makes none and **History** says why.
- **A failed backup leaves nothing behind.** A backup that could not be written, as on a full disk, left an unfinished folder behind, which a backup saved by hand never cleared. It now goes at once, and a backup never writes into a folder of the same name that is there already, like one of another PC that shares the folder.
- **A restore no longer trips over a cover being written.** On Windows a restore failed when it came while Vaultime wrote a cover or its thumbnail. Covers and thumbnails now come together beside the artwork folder and move in whole.
- **Links in the sync folder lead nowhere.** When this PC's folder in the sync folder, or the folder of its covers, was a link, Vaultime copied into the folder it led to and deleted what it took for old covers there. It now stops and says so, and replaces a link that stands in place of a backup or a cover.
- **Covers a sync service still brings.** A backup in the sync folder whose images had not all arrived merged without them, and its games kept no cover. A merge by itself now waits up to an hour for them, a merge or restore you start goes at once, and a later merge fills in the covers a merge went without.
- **The Sync folder section says what is wrong.** It says when the folder is not there or the system refuses it, and why a backup did not reach the folder, like a full disk, instead of saying the folder holds no backups yet. A newer backup that waits for you gets its **Merge** button while Settings is open, and quitting no longer waits on a share that does not answer.
- **Two copies of one PC.** When another copy of Vaultime ran as this PC, as after its data folder was copied to a new PC, the two deleted each other's backups in the sync folder. The section now says so and stops, and choosing the folder again with **Change** on the PC you use makes that copy the one that writes.

### Your own server

- **The health check names the version.** `/healthz` says which version of the server runs, so you see whether an update arrived.
- **The licenses of what the server is built from.** The server image carries the notices and license texts of the libraries it links in, in `/usr/share/doc/vaultime-server`.
- **A cap on accounts.** `VAULTIME_MAX_ACCOUNTS` sets how many accounts a server keeps. Once they exist, it takes no new ones, even from someone who has the sign-up code, and accounts that exist keep working.
- **Guessing stays slow after a restart.** After a hundred tries at an account within a day, each further try waits twice as long as the last, up to an hour. One address gets ten wrong passwords at an account in ten minutes and thirty in a day, so it alone never makes the owner wait. The server keeps that count in its database as a hash of the name, so restarting it no longer resets the wait, and a right password, the recovery key or a day after the first wrong one forgets it.
- **A place for every new PC.** An account keeps backups of up to 50 PCs, phones included, and deleting the backups of one it no longer uses frees its place. Before, every PC an account ever backed up counted, so a phone set up anew a few dozen times could no longer back up.
- **No way back to 0.7.** A server that ran 0.8 names accounts by username, so it no longer starts as 0.7.
- **An unfinished upload no longer holds up its own PC.** When Vaultime ends during an upload, as Android ends an app in the background, the next backup of that PC replaces the unfinished one at once instead of waiting an hour.
- **An address only for Caddy.** `compose.yaml` asks for `VAULTIME_DOMAIN` only with `--profile caddy`, the one setup that reads it, and stops there with a message when it is missing. Behind a reverse proxy of your own or at home, `.env` no longer needs it.
- **A server at home without an address of its own.** With `VAULTIME_OWN_CERTIFICATE` the server answers over https itself, with a certificate it makes once and whose fingerprint it shows in its log. Vaultime shows the same fingerprint when you connect and trusts that certificate once you compared them.
- **A phone no longer pushes out the history of your PCs.** An account that held its 30 backups lost its oldest ones first, so a phone that backs up as often as every 20 minutes pushed out those of the PCs. The server now removes the oldest backup of the device with the most backups, and still keeps the newest backup of each device. When the space is full, a large old backup goes before many small ones.
- **An upload that never started holds up nobody.** A backup whose upload never began, as when a device lost its connection right after it asked to back up, held up the account's other devices for an hour. The next upload now drops it after three minutes.

### Tracking

- **Steam, PlayStation and other controllers count on Windows.** Vaultime read only Xbox controllers there, so play on a Steam Controller, a DualSense or another controller counted as idle, above all while Steam Input ran it. It now also reads gamepads, joysticks and wheels as they describe themselves to Windows, and Steam, PlayStation and Switch controllers in the reports Steam switches them to. Their motion sensors do not count, so one lying on the desk stays idle.
- **A busy game stays active on Linux where no window can be watched.** Where Vaultime reads neither the window in front nor the input, it tells play from idle by the game's CPU use, which read almost nothing for a busy game, so play turned idle. It now measures the CPU time between two checks.
- **A late check counts and a clock jump is caught.** A check that came more than a minute late because Vaultime waited for its database during a long merge was left out like a sleep, and a system clock set ahead by more than a minute was never flagged. Vaultime now tells a sleep by the clock that keeps running through it, counts such a check in full, as active only up to the idle time after the last input it saw, and flags such a clock jump as Suspicious. A standby that came during such a wait is still left out.
- **A sleep counts toward the idle time.** On Linux and macOS a PC that woke with a game open counted the time until the next input as active, up to the idle time, as the system's time since the last input leaves out the sleep. Vaultime now adds the sleep to that time.
- **A failed look at your input no longer counts as play.** When the system did not say when your last input happened, that check counted as active. Vaultime now goes by the last answer while it still shows recent input, and by the game's own activity after that.
- **Native Wayland games on KDE, Sway and others.** Outside GNOME, Vaultime saw no input to native Wayland windows, so a native Wayland game counted as idle while you played. Where the desktop offers the idle reports of `ext-idle-notify` in version 2, Vaultime now reads the idle time from them. Elsewhere input to XWayland windows still counts, and without it the game's own activity decides, so such a game no longer turns idle while you play.
- **Very long sessions stay Local.** Each check dropped a sliver of a millisecond, so the clock check flagged an honest session as Suspicious after about 125 hours.
- **Helpers with long names on Linux.** Linux shortens program names to 15 characters, so a helper in a game's folder could pass as the game and keep its session running. Vaultime now tells them apart by their file names.
- **Discover takes the right program.** A game whose folder name starts like a neighbor's, as GTA beside GTAV, could take the neighbor's program.

### Interface

- **A first look at the journal and stats.** Before your first session they show the shape of a week and of the year, say what will fill them and offer Discover games, instead of an empty page. A year without play leaves out Year in games and Share your year.
- **Keyboard shortcuts.** Ctrl+1 to Ctrl+4 open Home, the journal, the stats and the library, Ctrl+, opens Settings, and the brackets or the arrow keys step through the weeks of the journal and the years of the stats. On a Mac they take Command. Ctrl+/ lists them all, and the command palette shows a page's shortcut beside it.
- **More room for the sentences of the journal.** The tools to note or correct a session now show under its trust badge when you point at it, so the sentence and your note no longer wrap every few words in a small window.
- **Back returns to where you were.** Back and forward bring a page back to where you left it, so back from a game no longer starts at the top of a long library or journal.
- **Dialogs keep their place.** Discover no longer jumps when a scan finds games: it opens near the top and grows down, and its scan button stays at its foot. The buttons of a dialog taller than the window stay in view, and every command in the command palette shows an icon, so the names line up.
- **Narrow windows read better.** In a narrow window the year's days show as twelve month calendars, and a setting puts a wide control or a long value under its label instead of squeezing the label beside it.
- **Made for touch screens too.** On a touch screen without a mouse, like a tablet without its keyboard, every control takes a whole fingertip, rows and fields grow to match, and the tools that showed only under the mouse, like a game's menu or removing a cover, show there as well.
- **Larger text on a PC.** Settings, Appearance, Text size makes the text of every page larger, at 115, 130 or 150 percent, as the text size of a phone does. Pictures and spacing keep their size.
- **More contrast when your system asks for it.** Where your system asks apps for more contrast, faint text and lines move closer to the color of the text, and the panels hide the art behind them.
- **The middle of the logo stands apart.** The pin of the clock hands now sits in a small ring cut out of them, so it shows even where the accent is a grey close to white, in the app, its icons and the tray.
- **Legacy Games has its mark.** Games from Legacy Games show its mark wherever Vaultime names their launcher, instead of a plain shop.
- **The taskbar and the shortcuts keep the Vaultime logo.** They no longer take your accent, as Windows and Linux desktops show them from the installed files and often kept an old color. Shortcuts and the Linux app menu that wore an accent get the installed logo back. The tray icon still takes the accent.
- **The journal and stats keep their week and year.** Back and forward return to the week or year you looked at.
- **Dates follow your region.** Ranges of days read in the order your region writes dates.
- **A scan that finds no image keeps the cover.** Scan folder on a game whose folder holds no image leaves its cover as it was.
- **Faster stats and tray.** A year of stats loads up to three times faster, and the tray answers a click at once even while Vaultime merges, restores or tidies its database.
- **Your year in the type of the journal.** The picture Share your year makes sets its line about the year in the serif the journal reads in, as the rest of the app does.
- **Your year in its own colors.** The picture of your year and the chapters of Year in games no longer glow in the accent. The picture shows more of the art of the game you played most, and where a game has no art, both take its colors as its page does, or the colors of your accent where no game is theirs.
- **The library loads faster on a long history.** Looking for copies of a game that ran side by side now reads only the quarter hours that hold more than one session, so Home and the library load sooner after every session.
- **The journal reads only its week.** To explain a flagged session, a week of the journal reads the events of its own sessions instead of those of its games' whole history.
- **Less memory in the tray on Windows.** While Vaultime waits in the tray, its window gives back the memory it can spare, and takes it again when it opens.
- **Report a problem from Settings.** Settings, About copies the details a report needs, the version, the system, how Vaultime detects play and the size of the window and its text, without any game, folder or account, opens the bug report form on GitHub and, on a PC, the folder of the log files.
- **Screen readers name more.** Repeated pickers and the buttons of a row say which row they belong to, the live bar's stop button says what it stops, each hour of the week clock has a name, and the focus moves on when the control that held it goes away.

### Website

- **A new address.** The website, its downloads and the update check moved to [vaultime.org](https://vaultime.org). Vaultime 0.7 and earlier look for updates at the old address, which is gone, so install this version once from the website.
- **Smaller Linux packages.** The program in the Linux packages leaves out its symbol table, which only a debugger needs.

### Fixes

- **Deleting a game keeps the play of your other PCs.** Deleting a game also deleted the games of other PCs linked to it, with their sessions. Only the game and its other installs on this PC go now, and the games of other PCs stay with their play as games of their own.
- **A correction has to show its end.** A correction whose end or earlier end did not read passed its check, and so did one that named a later earlier end than the session had, which let it move the end later. It now fails and shows the session Suspicious, as only the end the session really had shows that it took time out and moved the end no later.
- **Games that a script starts on Linux.** When Vaultime checked at the very moment a launcher script handed over to the game, it kept the script's name and an empty command line for the game, so a Wine game could go unseen for the whole session. It now looks at the game again on the next checks, also when Wine renames it in its first seconds.
- **A PC keeps its id.** When a program such as a virus scanner held the file with the id of a PC as Vaultime started, Vaultime took the PC's host name as its id from then on and recorded its play under it. It now stops with a message until the file reads, takes the id from the PC's ledger when the file is gone or damaged, stops when the file names another PC than the ledger, and writes the file so that a power cut cannot leave it empty.
- **Closing the window keeps tracking on Linux without a tray.** Without `libayatana-appindicator3`, closing the window quit Vaultime, so play went uncounted until it started again. It now hides the window as it does with a tray, also on a desktop that shows no tray icons, where tiling window managers left a minimized window in place, and starting Vaultime again shows it. Settings says how to quit.
- **Store games in front on Windows.** A game that runs as a UWP app shows in a frame that another Windows program draws, so Vaultime never saw it in front and counted its play as idle. It now looks at the game inside the frame.
- **The timer for play away keeps its length when the clock changes.** It went by the system clock, so setting the clock while it ran made the saved session longer or shorter. It now goes by the clock that counts through sleep, also across a restart of Vaultime. Where Windows cannot tell that clock apart from a restart, the dialog asks for the length instead.
- **Controllers on Linux that open late.** A controller whose device did not open when it appeared, as before the desktop gave access to it, stayed unread until Vaultime restarted, and one plugged in under the name of a device just removed could go unseen. Vaultime now tries again at every check and looks again once a device takes a name over.
- **Sessions you add with part of an hour.** Adding a session with hours like 1.5 was refused by the window before it reached Vaultime. Hours with a decimal point now save.
- **Back after deleting a game.** Back no longer leads to a page saying the game is not in the library. The library takes the game's place in the history.
- **Signing out of a cloud server.** An answer that arrived after you signed out could still show a PC or unlocked backups, and signing in after the server was out of reach at start registered this PC twice. Both are fixed.
- **A desktop shortcut you deleted stays deleted.** Every update of a Vaultime installed from the `.msi` package brought it back. Updates now bring it back only if it was still there.
- **Long error messages wrap.** A message with a long path or address in it ran past the edge of Home, the library, a merge, the command palette or a field. It now wraps.
- **Discover shows whole program paths.** A long path wraps instead of losing its end, the name of the program.
- **Sessions of a PC whose backup you restored.** After restoring another PC's backup without continuing as that PC, this PC could cut or remove that PC's sessions, and later merges of that PC then kept both copies apart. Only the PC that recorded them corrects them now, as after a merge.
- **The stats follow a change to the library at once.** Linking a game, letting it step aside, deleting it, merging another device's backup and restoring a backup worked out the stats they change after saving, and where that failed the stats stayed as before, or empty after a restore, until Vaultime started again. Each now saves together with its stats, or not at all with a message saying why. Where all stats have to be worked out again, as after an update that counts another way, a try that fails is made again after a minute, then after twice as long each further time up to an hour, instead of at the next start.
- **Adding a phone stays at Let it in once you picked it.** An answer the PC asked for before you picked **Let it in** could bring the question back, and picking it again let the phone in a second time.
- **Secrets stay hidden where screenshots could take them.** The codes that add a phone or a device and a new recovery key showed even where the window could not be kept out of screenshots and shared screens, as on Linux and a Mac or when that failed. They now stay hidden there with the reason and **Show anyway**. On a phone the recovery key keeps the window out of screenshots, recordings and the recent apps.
- **A launcher counts again where a merge ends a game beside it.** When a merge brought the end of a game another PC had left running, a launcher that had stepped aside for that game after its new end kept that time set aside. It now counts it again.
- **Play beside a game still open counts at once.** When a merge or a read of the phone's usage history brought play that was still open, a launcher that stepped aside on the same device, or play added by hand on another device at the same time, went on counting that time in the stats. They now set it aside up to where the open play counts.
- **Play added by hand counts once beside a game you link.** Linking a game of another device that stepped aside by its own switch to a game here left play you added by hand at the same time counting beside it, so the stats counted that time twice.
- **The stats count games side by side once everywhere.** The months, the years, the hours of the week, what a day of the calendar showed when you pointed at it and the share each game took counted two games running at once twice, while the hours played at the top counted them once. They now all count that time once, and a stretch you played one game while another sat idle counts as active.
- **Copies of a game count their minutes at once only once.** Two installs of one game, or one game on two PCs, that ran at the same time for a few minutes of a quarter hour could count those minutes twice, up to seven and a half minutes each time. The totals now take how long the copies ran at once from when each ran, and a stretch you played one copy while another sat idle counts as active.
- **Start when you log in shows what the system does.** On Linux and on a Mac, the switch read on while the desktop or System Settings had turned the login item off, so Vaultime never started. It now reads off then. On Linux the switch turns the item on again, and on a Mac, where only System Settings can let it start, Settings says so and opens Login Items there.

## [0.7.1] - 2026-11-18

### Backups

- **Sign-up codes.** A server can now ask new accounts for a sign-up code that whoever runs it picks and shares with friends, so sign-ups can stay open without strangers creating accounts. The Cloud page asks for the code when a server needs one. A server with open sign-ups and no code warns when it starts that anyone can create an account. Update the server with `docker compose pull` and `docker compose up -d`, and set the code in `.env`.

## [0.7.0] - 2026-11-18

### Backups

- **Cloud backup on a server of your own.** Cloud backup runs on a Vaultime server that you or a friend set up, on a rented server or a NAS at home, with Docker Compose as the docs describe. The Cloud page connects to it by its address and says whether it takes new accounts. The privacy policy now covers only the website and the software.
- **Goodbye to the beta server.** The cloud backup server Vaultime ran during the beta is shut down. The app forgets a sign-in to it and its backup key, and your library and history on this PC stay as they were. Cloud backup now goes to a server of your own, as above.
- **Your PCs by name on the server.** Registered PCs on the Cloud page show the names you gave them, not Vaultime Windows Desktop for each. A PC sends its name sealed with your backup passphrase, so the server keeps it without being able to read it.
- **Sync folder.** Keep backups in a folder that Dropbox, Google Drive, OneDrive, Syncthing or a NAS keeps the same on every PC. Each PC copies its automatic backups there with every image stored once, and the PCs that share the folder find each other: merge another PC once and its newer sessions come in by themselves within the hour. A new PC can restore from the folder.

### Library

- **A timer for play away from the PC.** Start a timer on a game's page before you play on a console or a handheld. The live bar shows its clock, and stopping it saves the play as a Manual session, with the length still yours to correct.
- **Seen running.** A program from your game folders that runs in front for ten minutes without being in your library shows in Discover, ready to add or to set aside as not a game, and a dot on the + next to Library says so. Vaultime notes no program outside those folders.

### Interface

- **Lit by your game.** The art of the game you play or played last, or of one you pick, fills the window behind see-through panels, and a game page shows its own. Art that would make text hard to read is dimmed a little more. The accent takes the color of that art too, and the ground is a neutral graphite. Settings, Appearance can show a picture of your own, no background or a fixed accent instead. A picture you chose before stays with its dim and blur. Without one, the background starts out at the new dim and blur.
- **The logo wears your accent.** Its frame, hands and name take the accent in the app and on the tray, the taskbar and the shortcuts, whether or not you are signed in to a cloud backup server. On Linux, installed from a package, the app menu and the dock show it too.
- **No terms of service.** Vaultime runs no service, so the website and Settings, About link only the privacy policy, and the licenses of the app and the server cover the rest.
- **New type and controls.** Titles are wider and bolder, labels are in sentence case and numbers have even figures, and the sentences about your play are set in Newsreader, a serif made for reading on screens. Buttons and choices share one size, and game pages show a bigger cover.
- **What's new.** After an update, a line over the page opens the changes of the new version under the covers of the games you played last. Settings, About and the command palette show them again.
- **Year in games.** Your year told in chapters, one card at a time, from the stats page or the command palette: the year in numbers, your game of the year, your top five, the longest session, the week you played most, when you play, where your hours came from and the games you finished. It counts every launcher and play while offline, and Vaultime works it out on your PC.
- **Steam screenshots in the journal.** Screenshots you take with Steam show under the session they were taken in. Vaultime reads them from Steam's folder and copies nothing, and a switch in Settings turns them off.
- **The week in pictures.** Each week of the journal opens with its games, their covers and hours and a bar in each game's color, and with its longest day. Every entry shows its game's cover, and the longest session of the week says so under its entry.
- **Hour marks.** The session that takes a game past ten, twenty-five, fifty or a hundred hours and on says so in the journal and on the game's page: Elden Ring passed a hundred hours. The game's page shows the next mark as a ring with the marks passed and when, and Home says when the next one is close. Dates of another year now name the year.
- **A calmer look.** The rail, the page and the live bar sit as panels on a darker window, so cover art carries the color. A ground you picked stays.
- **Home and All games.** Home leads with the game you play now or played last, your last days in numbers and the games you played lately. All games holds the grid. The rail lists Home, Journal and Stats, your library and the five games you played last, with Cloud and Settings at its foot.
- **Search at the top.** A bar over every page holds back, forward and the search, which opens the command palette as Ctrl+K does.
- **Launchers in the library.** The rail lists each launcher with its number of games, and a launcher's page shows its games, how long you played through it and the game with most of that time. A game with copies from two launchers counts on each with the time its copy recorded, and the time Steam counted before Vaultime is said apart. The command palette finds launchers too.
- **Favorites.** The heart on a game's page, in the menu of its cover or in the command palette makes it a favorite. Favorites have their own row in the rail and travel with your backups.
- **Groups and a new sort.** All games groups its games by launcher, last played, status or PC, and sorts by when games were added too. It remembers both.
- **Counts on the status filter.** Each status in All games shows how many games have it.
- **The live bar in the game's colors.** The bar at the bottom takes a wash of the running game's colors.
- **Leave a game off your year.** Share your year lists the games its card names, and each can be left off. The next one moves up, and the hours still count it.
- **Shorter times.** Durations read 4h 05m and 142h everywhere, the tray included.
- **The past week in the tray.** The tray menu shows how long you played in the past seven days, under today, counted as Home counts it.

### Fixes

- **No wait for the checks after a start.** The pages waited until Vaultime had checked the record of every session, which took seconds with a long history. They now show at once, the checks run several at a time, and a trust label says Checking until its session is checked.
- **The window at once after an update.** When an update changed how play counts, the window appeared only once Vaultime had worked out every quarter hour of play again, up to fifteen seconds with a long history. It now shows right away and fills in when that is done.
- **Lighter covers.** Every cover reached the window as text at full size, again on each reload, 12 MB with a large library. The window now loads covers as files, a small copy for tiles and lists, and keeps them between reloads. Their colors come with the library, so a start shows them at once.
- **Quicker to show.** Showing the window loaded the whole library again each time, and a running game drew every line of the journal again every five seconds. Now the library loads only when something changed, only the running session's line moves, and Stats reads the year every five minutes during play instead of every minute.
- **A lighter background.** On a PC without a graphics chip, the blurred art behind the pages was worked out again with every tick of the live clock, about two percent of a processor core with the window at rest, and scrolling a page kept a core busy. The art is now blurred once and drawn again only when the art, its blur or the window size changes. The top bar, dialogs and the buttons on covers take a fuller fill instead of a blur behind them.
- **A lighter tracker.** Looking for running games took about ten milliseconds every five seconds on Windows, most of it reading every process from scratch. Vaultime now opens only the processes that started since its last look and checks each one only against the games it could be, about half a millisecond.
- **Checks that keep up.** With the window open during play, Vaultime checked its whole ledger again about every five minutes, and each look at your sessions read every one of them on its own, about a second with 20,000 sessions. Both now go on from the last check and look again only at what changed since, and a merge no longer has every session checked again.
- **A changed ledger stays changed.** An entry written into a PC's ledger outside Vaultime showed the ledger as Changed only until Vaultime's next entry, which signed over it, so a made-up session could then pass as Local. Vaultime now never signs over an entry it did not sign, so such a ledger stays Changed and every session it covers stays Suspicious, later ones too.
- **No copies of an unchanged day.** The daily backup and the one when Vaultime quits copied the whole database also when nothing had changed since the last one, five seconds and 775 MB each with a long history. Vaultime now leaves one out while your history, library, settings and artwork are as the newest backup holds them.
- **Last played when you stopped.** The game list and the library now count a game as last played when you last stopped playing it, so a game you just quit reads "Just now" instead of the hour you started it, and the Last played order follows. While a game runs, the game list shows when you started it, "Since 20:15".
- **No lost window on GNOME.** On a desktop that shows no tray icons, like GNOME without an AppIndicator extension, closing the window now minimizes Vaultime instead of hiding it where no icon could bring it back, and starting with your computer opens it minimized. It keeps counting either way, and Settings says which your desktop does.
- **Games a script starts on Linux.** A game started by a launcher script that ends in `exec` kept the script's name and path for Vaultime, so no session began. Vaultime now sees the game the script turned into.
- **Updates through your package manager.** When a package manager installed Vaultime and its package says so, the app leaves updates to it and never replaces files it does not own. Settings says where its updates come from.
- **A backup that does not come in says so.** When another PC's newest cloud backup cannot be merged by itself, its row says so and offers Merge, which shows why, instead of promising it within the hour.
- **Daily backups stay a week.** The backup Vaultime saves before each merge is now kept apart, the newest three, so a week of merges no longer pushes out the seven daily backups.
- **Automatic backups of several PCs in one folder.** PCs whose automatic backups went to one synced folder deleted each other's backups, and a database that would not open could start over from another PC's backup. Each PC now keeps, deletes and restores only its own.
- **Publisher in Windows.** Apps and features and the program's properties now name the publisher Vaultime instead of vaultime.
- **Legacy Games and Big Fish by name.** Games found through these two launchers named no launcher and read as added by hand. They now name their launcher.
- **Wednesday fits in the journal.** In a window of 1280 pixels and wider, the journal's day names no longer run into the strip of play beside them.
- **A game quit right before sleep.** When the PC went to sleep within seconds of quitting a game, its session ended only when the PC woke, so the journal showed it running through the night. It now ends where Vaultime last saw the game.
- **A whole drive is no game folder.** A game whose install folder was set to a whole drive counted every program started from that drive as the game. The root of a drive or share, also of a drive mounted at a folder, now counts nothing, and the game is still found by its program, as its page says.
- **Games run as administrator.** On Windows, Vaultime missed games started with administrator rights, as it could not read which program they run, and games whose path is longer than 260 characters. It finds both now.
- **Notes and statuses from your other PCs.** A note added to a session or a status given to a game on another PC came over only with that PC's first merge or with new play of that game. Every merge now brings them and the newest change wins. A note cleared on one PC is now cleared on the others too, while one cleared before this version can come back once from a PC that still has it.
- **A first merge that brings nothing.** Merging a PC whose backup held no finished session yet let its later backups come in by themselves, with keys you never looked at. Its next backup now waits for you, as a first merge does.
- **Adding play beside a session left running elsewhere.** A session another PC left running in a backup blocked adding play by hand for its game from its start until now. It now blocks only up to its last moment, where every page shows it ending.
- **One number of sessions everywhere.** Home and the journal counted a session whose time a launcher set aside for another game, while Stats and the library left it out. All of them leave it out now.
- **Games named Steam something.** Discover took every Steam game whose name starts with Steam, like Steam Marines, for a tool of Steam and left it out. Only Steam's own tools stay out now.
- **A login item you turned off stays off on Linux.** On XFCE, Cinnamon and MATE, turning off Vaultime in the desktop's startup settings came undone at the next start, which wrote the login item anew. Vaultime now leaves an item the desktop switched off alone.
- **A steady live clock.** The running time in the live bar went back a few seconds now and then. It now counts on from the moment Vaultime last counted the session.
- **Settings after a restore.** Switches like closing to the tray, the idle time and automatic backups showed the values from before a restore until you opened Settings again. They show the restored ones right away.
- **Backups between Windows and Linux.** A backup made on Windows could not be restored or merged on Linux, nor one from Linux on Windows. Vaultime said it held database parts it never writes, as the two systems wrote the same tables with other line endings. Each now reads the other's backups.
- **Quick with years of play.** The journal, a game's page, the live bar and the tray read only the sessions they show instead of every session, and merging a PC no longer reads its whole history again for each session. With a long history they answer several times faster.

## [0.6.0] - 2026-10-20

### Backups

- **A new PC looks like your old one.** Restoring a backup on a PC where the look was never changed brings the backup's mode, ground tone and accent along, with the dim and blur for a background picture. The picture itself stays out of backups, and a PC that has a look of its own keeps it.
- **Your other PCs from the cloud.** Settings, Other PCs lists the newest cloud backup of each of your other PCs. Merge one once, and its newer backups come in by themselves within the hour. A backup with a new key or with sessions that fail their check waits for you, and a new game links to one of yours only with the same launcher id. A first merge from the cloud takes a PC's ledger at its word only for the keys that PC registered with the server, which keeps every key it was given. This needs the updated server.
- **Each PC keeps its own cloud backup.** Every PC now uploads its own daily backup, also when another PC uploaded one that day, and the server keeps the newest backup of each PC when it makes room. PC names travel encrypted with your passphrase.
- **Remove PCs from your account.** The Cloud page lists every PC registered with your account, and Remove frees the place of one you no longer use. Its backups stay. This needs the updated server.
- **Cloud backup only when you want it.** Cloud backup has its own switch under Settings, Cloud backup. Turned off, the Cloud page leaves the menu and the command palette, and Vaultime neither signs in nor uploads backups, nor reads a saved sign-in from the keyring. New installs start with it off, as accounts are invite-only. A PC that is signed in keeps it on until you sign out, and the switch stays with each PC when you restore a backup.

### Interface

- **Less motion when your system asks for it.** With animations turned off in Windows or reduced motion on your Linux desktop, dialogs, menus and scrolling no longer move.
- **All time on the stats page.** Next to the years, All time sums up everything since your first session: hours, days played, the longest streak across New Year, your games, when you play, session lengths and a bar for each year.
- **A free window on tiling desktops.** Under a tiling window manager like i3, Sway, Hyprland, bspwm or niri, Vaultime starts with a free window instead of a fixed size, as the window manager sizes every window itself. A size you picked stays.
- **The taskbar shows the tray's logo on Windows.** Windows shows Vaultime on the taskbar with the icon of its Start menu shortcut, so Vaultime now gives its own shortcuts, in the Start menu, on the desktop and pinned to the taskbar, the logo the tray shows: in your accent, and the signed-in logo while this PC is signed in to cloud backup. Other shortcuts stay as they are. The categories in the Windows 11 Start menu may keep the old color until you next sign in to Windows.
- **Third-party notices.** Settings, About lists every font and library Vaultime bundles with its license, and the installers carry that list.
- **Straight to the day.** Go to a day in the journal and a click on a day in a calendar on the stats or game page now scroll to that day and mark its name for a moment, instead of opening the top of its week.

### Discovery

- **Wargaming Game Center.** World of Tanks, World of Warships and the other games the Game Center installed are found, with their own program.
- **More from Battle.net and Ubisoft Connect.** Battle.net games without an uninstall entry are found through Battle.net's own list. Ubisoft Connect games take their name and the program they start from the launcher's cache, so Vaultime no longer guesses the program from the folder, also when it sits in a folder like `bin`.

### Fixes

- **Signed in through a dropped answer.** When the server renewed your sign-in but the answer never arrived, Vaultime asking again within 30 seconds now keeps you signed in, instead of the server taking it for a copied sign-in and signing you out. Two PCs registering at the same moment can no longer pass the limit of PCs per account. This needs the updated server.
- **Each game once on the month bars.** Pointing at a month on the stats page listed a game once for every day you played it, so a busy month showed one game many times. It now shows each game once with its time for the month.
- **A cloud restore asks before it takes over.** A fresh install that restores a cloud backup only continues as the backup's PC when the restore showed that choice. It used to take over even when the check behind the choice failed, or when the backup did not name its PC and the choice never showed. Restore waits until that check is done.
- **A quick restart stays one session.** A game has to be missing at two checks in a row, about ten seconds, before its session ends. A game that restarted itself after an update, or a single check that missed it, used to split the session in two.
- **Tracking keeps going after an error.** An unexpected error while Vaultime checks your games goes to the log, and the next check starts over. It used to stop tracking until Vaultime restarted, while Settings still said tracking was running. A session the database could not close is closed at the next check instead of staying open until the next start.
- **Cloud requests give up after 30 seconds.** A cloud server that stops answering no longer leaves the Cloud page waiting for good or holds up the daily backup.
- **An offline start says so.** When the cloud server cannot be reached as Vaultime starts, the Cloud page says that, instead of reporting that registering this PC failed. This PC registers once the server answers again.
- **Failures say why.** A status change that fails on a game's page or from the command palette now says why, and the palette stays open to show it. A correction whose preview cannot be worked out says so, instead of claiming that nothing changes. Smaller failures, like a setting saved as Vaultime closes, go to the log instead of vanishing.
- **A database that does not open is no dead end.** When Vaultime cannot open its database at start, it says why and offers to set it aside and start from the newest automatic backup, with this PC's own settings like the backup folder and the look. The file set aside stays next to the new one, and a restore that fails changes nothing. When another program holds the database, Vaultime waits a moment and then says so instead of offering a restore. Other problems at start show a message, where Vaultime used to close without a word.
- **An older Vaultime leaves newer data alone.** Started after a newer version changed the database, an older Vaultime asks for the newer version instead of working on data it does not fully know.
- **A library that does not load says so.** When Vaultime cannot read your games, the library says why and offers to try again, instead of greeting you as if you had no games yet.
- **Plainer messages.** Something removed in the meantime reads "The record it looked for is missing" instead of a database message. A cloud server out of reach during a backup or restore says to check the connection, and one that answers too slowly says so.
- **A game's habit goes by the clock.** "You mostly play it late at night" on a game's page now counts each session's time in the hours it fell in, as the week clock on the Stats page does. It used to put a whole session in the part of the day it started in.
- **The library is current after a cloud restore.** The library, journal and stats show the restored history right away, as after a local restore. They used to show the old history until a game started or stopped.

## [0.5.0] - 2026-10-17

### Library

- **One game, two launchers.** A game installed twice, like Cyberpunk 2077 through Steam and GOG or a game in the Xbox app and on Steam, can count as one game. On a game's page, Counts as links it to another game of your library. Both installs stay tracked, each with its own program, and the library, journal, stats, live bar and tray show one game with one history. Its page lists the installs that count for it, each with its program, a way to edit it and Unlink, which brings it back as its own game with its own sessions. Each session says which install recorded it. The game keeps the status you gave it, and an install keeps its own for when it is unlinked. Deleting the game, also from the library, says that its installs go along, and marking it as no game ignores the programs of all of them. Nothing in the record changes, so linking and unlinking can be undone at any time.
- **Discovery knows a second copy.** When a scan finds a game from another launcher with the title of a game in your library, the Discover dialog shows it as the same game and links it when you add it. Untick it to add it as a game of its own.
- **Counted once.** Two installs of one game running at the same time count once everywhere, in the library and its sorting, on the game's page, in the journal's week and in the stats, a session added by hand cannot overlap play of a linked install, and Steam's earlier playtime only leaves out time a Steam copy tracked before Steam was read, also play that comes in later from another PC. Exports name the game shown and the install that recorded each session.
- **Linked on every PC.** A merge brings another PC's linked installs along as one game, counting as whatever its main copy counts as here. A restore of this PC's backup keeps its links.
- **New games find you.** When Vaultime starts, it reads what Steam and your other launchers installed and offers the games that are not in your library yet. It offers each game only once, so games you leave out stay quiet, and Discover in the library still lists everything. When Vaultime starts in the tray, it waits until you open the window. Settings, In the background turns it off.

### Journal

- **Counted where it happened.** The journal now counts each session exactly where it happened on the clock, like the stats always did, so a day in the journal and the same day in the stats show the same time. A session that slept through midnight, or went idle for an hour, puts its time on the day and the hours it really fell in instead of spreading it evenly over its span. The library's last seven days, the live bar and the tray count today the same way, and days played and streaks count every day with play on it, also the day after midnight.
- **One session past midnight reads as one.** Play still counts on the day it happened, but a session that runs past midnight no longer looks like two. Its bar runs out at the right edge of the first day and in from the left edge of the next, and the next day shows a quiet line like "Still in Elden Ring from Saturday night" instead of a second entry. The entry reads "22:40 to Sun 02:15" with the whole session's time and how much of it counts after midnight, the line says how much of the whole falls on its day, and each leads to the other, also into the next or last week. Pointing at either marks every part of the session, and pointing at a bar shows each day's part and the whole. A week that opens with the end of a session from the week before says so.
- **Status changes count up to their moment.** "You finished Hades II after two hundred hours" now counts the game's time exactly up to the change, as the stats count it. A session that ran across the change counts only up to it, linked installs count and time a launcher set aside does not.

### Stats

- **The calendar matches the journal.** Each day of the year calendar is as bright as the time the journal shows for that day, games side by side counted once, instead of active time per game, and pointing at a day leads with that time. The calendar on a game's page counts that game's time played the same way.
- **Share your year.** Share your year, on the Stats page and in the command palette, makes a picture of the year to post: your hours of active play, the days you played, the calendar, your most played games with their covers and journal colors, the busiest month and a line about the year. It comes wide for X, Discord and Mastodon, square for feeds or tall for stories, dark or light in your ground and accent. Game titles and covers, the calendar and the name of your PC can stay off, and hidden games never show. It counts play exactly as the Stats page does. Vaultime draws the picture on your PC and uploads nothing. Save it as a PNG, or copy it to paste it straight into a post where your system allows it.

### Trust

- **Another PC's running session stays its own.** Restoring a backup that another PC made while a game ran there leaves that session open, exactly as that PC recorded it, instead of closing it here as Recovered. It counts up to its last saved time, says it was still running on that PC, and never shows in the live bar or the tray. Merging a later backup of that PC brings its real end. Closing it here added to a record only that PC may extend, so its real end clashed with it later and most of the session was lost. Only this PC's own sessions are closed after a crash or a restore, and only they keep a restore waiting.
- **Recovered time is pinned too.** While a game runs, the ledger now also holds on to the session's record once every five minutes while it runs, idle time included, about twelve times an hour. After a crash, a session still keeps its time up to Vaultime's last note, but only five minutes past the last note the ledger holds count. A session whose notes ran further, as when the last one was raised outside Vaultime before a restart or in a backup, is counted up to those five minutes and turns Suspicious, also when it comes from another PC. Notes in between used to be held by no ledger, so a raised one counted in full. Sessions recorded before this version keep their time as it was.
- **A new install carries on as your PC.** A fresh install with no history of its own that restores a backup of another PC, like your own PC's last backup after setting it up again, now continues as that PC. The restore asks first with a switch that is on by default, and a local restore names that PC. Turn it off to keep this PC as it is and take in the backup's history as another PC's, like when you only want to look at your desktop's history on a new laptop. That PC's sessions are this PC's own from then on, the keys its backup names for it count beside the new key, and the ledger notes the takeover. Sessions that PC played after its last backup and another PC took in come back as this PC's own with the next merge of that PC. They used to come in Suspicious, as only the old key could vouch for them. A PC with history of its own restores another PC's backup as before, and the key file still never goes into a backup.

### Fixes

- **Starts the version you installed.** Starting with the system now always opens the copy of Vaultime you last ran. A login item made by an older copy in another folder used to keep starting that copy after every restart.
- **A broken record stays small.** A session whose record spans more than a year on the clock, which only a damaged or edited record does, now counts in the quarter hour it ended in. Merging or restoring such a session used to fill every quarter hour of those years and could stall Vaultime.
- **A merged PC stays merged.** Restoring a backup of a PC whose sessions were merged here keeps those sessions correctable only on that PC. The restore used to forget the merge, so a correction here could split a session from its record there.
- **PC names stay short.** A PC name that comes along with a merged or restored backup is cleaned the way a rename cleans it: control characters go and it is cut to 40 characters. A backup used to bring any name along.
- **Impossible times are caught.** A session whose record holds a time below zero or longer than ten years, which only a damaged or made up record does, now turns Suspicious, and the stats count it as ten years at most. Such a record used to throw the sums off.

### Website

- **Documentation.** The website explains how Vaultime counts playtime, what the trust labels and the ledger mean, how several PCs and backups work, where your data lives and what to know on Linux, at [vaultime.org/docs](https://vaultime.org/docs/).

## [0.4.0] - 2026-10-03

### Tracking

- **Today means today.** The live bar and the tray count today's play the way the journal does: split at midnight, games side by side once, and a launcher only where it ran alone. The live bar used to add up every session that started today, counting games side by side twice.
- **Honest matching notes.** A game's page says when its launcher lets any game program in its folder count for it, instead of claiming it is matched by its full path alone. Clearing the install folder in Edit now clears it.
- **A lighter, sharper session record.** Vaultime still checks your games every five seconds, but it now notes a session's time whenever it switches between active and idle, and at least every 30 seconds, instead of every five seconds. The record grows about six times slower, so backups stay small for years, and each note now marks a real change. After a crash, a session keeps its time up to the last note, at most 30 seconds before the crash.
- **Launchers step aside.** A new switch on a game's page, Count only when no other game runs, is made for launchers and game clients like the League of Legends client. Its time beside another game is set aside: it stays in the session's record but counts nowhere, and switching it off brings it back. The journal draws such a game only where it ran alone and says how much was set aside, and a game's page suggests the switch when games often started while it was open and ran beside it.

### Corrections

- **Corrections take out exactly what happened.** Counting a session only until a time now removes exactly the active and idle time after it, read from the session's own record, instead of taking idle time first. The dialog shows the session's start, end and counted time, and what the correction would leave, worked out the same way as the correction itself.
- **Only ever less.** A correction can only take time out. Vaultime refuses one that would add time, move the end later or change nothing, and a recorded correction that added time marks the session Suspicious.
- **Your reason in quotes.** A corrected session reads "Cut short by you from 2 h 08 (“Fell asleep”)", so a short reason never runs into a time.

### Trust

- **A ledger for every PC.** Vaultime keeps a ledger of the sessions played on each PC, signed with a key that never leaves it, not even in a backup. It holds on to each session's record when the session starts, ends or is corrected, and notes the sessions you remove with their game and every restore. A session rewritten outside Vaultime, even with its own record rebuilt to match, or one no ledger knows, turns Suspicious. Settings, This PC tells whether sessions went missing. Sessions from before this version are taken in as they are. Like the labels, the ledger shows changes but cannot prevent them.
- **Name your PC.** Settings, This PC holds a name for the PC, its own name to begin with.
- **Several PCs, one history.** Settings, Other PCs merges the sessions of another PC from one of its backups. You see what comes in before anything changes, and each game that comes along can count as the same game here. Sessions come over exactly as recorded there, and this PC's ledger vouches only for those that pass their check with the keys it trusts for the PC that recorded them. A session that fails comes in Suspicious. A PC this one has never seen is taken at its word, as Vaultime cannot know it yet, and a PC it trusts vouches for the sessions it took in from PCs this one has no keys for. A backup that is damaged, holds database parts Vaultime never writes, or reads differently from one moment to the next, is refused. The merge names sessions you added by hand that overlap sessions coming in, as they may be the same play. Games from another PC are never tracked here, a launcher only steps aside for games on its own PC, and a session can only be corrected on the PC that recorded it. A backup is saved before each merge.
- **Only this PC's keys count.** A ledger that merely claims to be this PC vouches for nothing, also in a backup that says it comes from this PC. A new key for a PC this one has seen before, also one seen only through another PC, counts only once you confirm the backup comes from that PC. Then sessions that came in Suspicious because of that key pass too. A restore takes in only sessions that pass with the keys this PC trusts, or that this PC vouched for before in the same state. A session still running in a restored backup is closed as Recovered at its last saved times, which no ledger pins, and a backup of a PC this one has never seen is taken at its word like a first merge.
- **Nothing after the end.** Once a session ended, only corrections follow in its record. A session that goes on after its end turns Suspicious.
- **One game on two PCs.** A session added by hand cannot overlap play of the same game on another PC once the games are linked, and play of another PC's game is added on that PC.

### Backups

- **Old cloud backups make room.** When your cloud storage is full, a new backup replaces the oldest ones once it is safely stored, instead of being turned away. Only a backup larger than the whole storage is refused. This needs the updated server.
- **A restored history is checked right away.** After a restore, Vaultime checks the record of every restored session again before it shows it, instead of relying on the checks it made of the replaced history until the next start.

### Stats

- **See what you played on any day.** Point at a day in the year calendar or at a month to see each game you played and for how long, in its own color, with idle time below. Click a day, or move there with the arrow keys and press Enter, to read that week in the journal.
- **Time on the day it happened.** A session past midnight counts on both days, in the stats and in the journal. Stats now come from where each session's time actually fell, a quarter hour at a time, so active and idle time land in the right hours too.

### Game pages

- **A game's whole history.** The last two weeks became a history: the last 30 days, 12 months, every year, or every day of this year. Point at a bar or a day to see its time.

### Library

- **More from Ctrl+K.** The command palette saves a backup, exports your sessions, checks for updates and jumps straight to any part of Settings. On a game's page it also sets the game's status, hides it and switches whether it counts only when no other game runs.
- **Ignore what is no game.** A program that turns up in Discover but is no game, like a tool or a benchmark, can be ignored there or when you delete its game. Discover never offers it again and Vaultime never tracks it, also inside a game's folder. Settings lists ignored programs, each with Allow again. Hiding a game stays what it was: the game is still tracked, only the library leaves it out.
- **Find a game.** A search field above your games filters them as you type, ignoring accents and the order of words. Ctrl+F jumps into it, and opens the search on other pages. The command palette finds games the same way.

### Updates

- **Check for updates yourself.** Settings, About shows whether Vaultime is up to date and has a button to check now. A running Vaultime also looks for a new version every six hours, not only when it starts.

### Journal

- **Go to any day.** A calendar button beside the week arrows opens a date picker and shows the week of the day you pick.
- **Play past midnight on the next day too.** The next day's strip shows the rest of the session, with a short line in the journal, and each day's total counts only its own hours.
- **Games side by side, drawn cleanly.** Sessions that overlap on the day strip now form one rounded block. The stripes run on without breaks from one stretch to the next, and every change between games leans along them. A client left open through several matches, like Teamfight Tactics in the League client, reads as one block with the matches striped inside it.
- **The right games side by side.** The note under the strip names only the games that actually ran together, one line for each group. When one game ran through all of it, like a launcher, the note says which games ran alongside it. Before, it listed every game that overlapped any other that day as if they had all run at once.

## [0.3.0] - 2026-10-02

### Appearance

- **Make it yours.** Settings has a new Appearance section. Pick dark, light or the system's mode, one of six ground tones, an accent color from six swatches or any color you like, and a background picture of your own or a game's art, with dim and blur so text stays readable. The look stays on this PC, and backups leave it out.
- **The window wears your colors too.** The icon in the tray and the title bar takes your accent color, signed in to cloud backup or not. On Windows 11 the title bar takes the tone of the page and the window border your accent. The taskbar keeps the icon of the Start menu shortcut. On Linux the tray icon follows, and the window icon on X11.

### Window

- **A window that keeps its size.** Like a game client, Vaultime opens at one fixed size: Compact, Standard, Large or Extra large, picked in Settings under Window. Standard is the default. Sizes too large for your screen are marked, and the window steps down to one that fits. Free lets you resize and maximize the window as before. The size stays with this PC when you restore a backup.
- **Made for small windows too.** In narrow windows the year of days in Stats spans the full width, the notes under the numbers wrap instead of being cut off, and the game list fits more games in a low window.

### Journal

- **Journal colors from the real artwork.** A game's color in the journal is now the main color of its cover, a little more vivid, so a red logo stays red instead of a mix of all its colors. Black, white and grey covers get a grey, not a made-up color, and their game pages stay grey too. Covers with two strong colors, like a gold and blue logo, show both: the time bars and the game's name blend from one into the other. When a game's first color is taken that week, it uses its second one, and a color only shifts when neither fits.

### Covers

- **Covers framed your way.** Adding an image opens a frame to drag and zoom it, and Adjust frames the cover in use again. Zoom out to show a wide logo whole. Photos get a soft, dimmed copy of themselves behind them, logos a plain backdrop in their own color, so a black logo stays visible. An image you frame again counts as one of yours.
- **Tidy up your covers.** The cover section lists the images you added apart from the ones Vaultime found. Delete any of them, and the next one takes over if it was the cover. The file itself stays where it is, so Scan folder finds a deleted image from the game folder again.
- **Scans keep your cover.** Scan folder keeps the images it already knows and the cover you chose, where it used to replace them and could switch the cover. Images that changed on disk are read again.
- **More picture formats.** Add image and the background picture also take GIF, TIFF, TGA, QOI, PNM and SVG files, besides PNG, JPEG, WebP, BMP and ICO. Animations show their first frame, and text and pictures inside an SVG file are left out.

## [0.2.0] - 2026-10-02

### Library

- **A new look for the type.** Titles and the wordmark use a wide Mona Sans, sentences about play the same face at normal width, and the interface Geist, with Geist Mono for times and numbers. The website and the logo match.
- **Simpler idle setting.** The idle time in Settings steps a minute at a time with minus and plus, can still be typed, and saves on its own like the switches next to it.
- **Room for longer names.** The library rail is a little wider, so more of each game title fits, and it shows the copyright next to the version. Settings lists it under About too.
- **Journal colors that stand apart.** Each game in a week of the journal gets its own clear color, and its name in the entries takes the color of its bar. Games keep the color of their cover where it does not clash with another game, and violet stays free for active time.
- **Sessions told in more ways.** Session lines vary their wording and notice more: a first look at a game, a return after weeks away, your longest session yet, a game left open, play past midnight and another round on the same day. A session with less than a minute of idle time reads "all of it active", and one that sat idle the whole time "all of it idle". Each session keeps its sentence wherever it shows up, and weeks are summed up in more than one way.

### Backups

- **Plain terms for the beta.** The terms of service now say clearly that cloud backup is a free private beta that comes without warranty and is used at your own risk.
- **Clearer cloud forms.** The button that shows a password works every time, not only while you first type it. Each cloud form says under the field what is wrong, like a password that is too short or a passphrase that does not match, and a wrong password shows right above the button you pressed.

## [0.1.0] - 2026-09-30

The first public release.

### Tracking

- **Automatic tracking.** Once a game is in your library, start it however you like and Vaultime records the session. Runtime, active playtime and idle time are counted apart.
- **Keeps running in the tray.** Closing the window keeps tracking, and Vaultime starts with Windows or when you log in on Linux. Both can be turned off in Settings. The tray menu shows the game running with its time and how long you played today.
- **Light on your PC.** A check for running games takes a few milliseconds every five seconds, and the window stops drawing while it sits in the tray.
- **Sleep aware.** Time while your PC sleeps is not counted.
- **Controller play counts.** Buttons and sticks count as input, so a game played on a controller does not turn idle. On Windows this covers Xbox controllers and controllers that act as one.
- **Nothing extra to install on Linux.** Vaultime asks the X server directly which window is in front and when you last used the keyboard or mouse. On Wayland, GNOME reports the idle time. Games that keep the screensaver off still turn idle when you leave.
- **Careful matching.** Games are matched by their full path, so two games with the same file name stay apart. Libraries behind junctions or symlinks and games that run through Wine still match.
- **Honest trust labels.** Every session keeps a hash-linked event log. Sessions with a clock jump or a record changed outside Vaultime are marked Suspicious, sessions rebuilt after an unclean exit Recovered, and both say what happened. The library marks a game for such sessions from the last 30 days, and its page counts all of them.

### Library

- **Library home.** Opens on the game you play right now or last, in colors taken from its cover, with the last seven days in numbers, a shelf of recent games and every game below.
- **Game pages.** The last two weeks at a glance, every session as a sentence, totals and the cover you pick.
- **Journal.** Your play week by week, with a 24 hour strip for each day. Games that ran side by side are hatched on the strip and count once in the day and week totals.
- **Where each game stands.** Mark a game as Backlog, Playing, Finished or Dropped on its page and filter the library by it. The journal notes the day, for example "You finished Hades II after forty-two hours."
- **Notes on sessions.** Write a line on any session in the journal or on the game page. Notes never change tracked time.
- **Honest corrections.** Cut a session short when a game was left running, take out a session that was no play at all, or add play from another PC. Changed sessions are labeled Edited or Manual and keep the old times and your reason in their log.
- **Playtime from before Vaultime.** Settings reads the playtime Steam counted for the games in your library, shows what it adds and counts it toward each game's total. Time Vaultime already tracked counts once, and reading Steam again keeps your corrections and the sessions you added by hand.
- **Stats.** Your year in play: a calendar of every day with your streaks, when in the week you play, your games with active and idle time apart, the months, how long your sessions run and the games you leave running.
- **Your games, sorted your way.** The list on the left sorts by recent play, title or playtime and keeps the choice.
- **Live bar and search.** The running game and its timer stay at the bottom of every page, and Ctrl+K jumps to any game, page or action.
- **Game discovery.** Reads what Steam, the Xbox app, Epic, GOG, EA, Ubisoft Connect, Battle.net, Riot, Rockstar, Amazon Games, itch.io, HoYoPlay, Legacy Games, Big Fish, Heroic and Lutris have installed, and scans common game folders on every drive for the rest. Any other game can be added by hand.
- **Steam covers.** Steam games get the cover art Steam already keeps on your PC.
- **Artwork.** Picks up cover art from your game folders, or add your own.
- **Hidden games.** Hide a game from the library without losing it. It stays tracked, its sessions still count in the journal and your totals, and Settings lists hidden games to bring them back.

### Backups

- **Local backups** to any folder, with a checksum for every file and a preview before a restore replaces anything. A restore only takes the files a backup may hold and keeps this PC's backup folder setting. Damaged artwork is skipped instead of stopping the restore.
- **Automatic backups** once a day and when Vaultime quits, the newest seven kept, in Vaultime's data folder or a folder you pick. Artwork that did not change is stored once for all of them. Signed in PCs also back up to the cloud once a day.
- **Invite-only cloud backup** on our own server. Free, with the same limits for every account: 1 GiB for backups and artwork together and up to 30 backups. Backups are encrypted on your PC before upload, and artwork is uploaded once and shared by every backup. At 30 backups a new upload replaces the oldest. When the storage is full, an upload is refused until you delete older backups. A backup passphrase that does not open your earlier cloud backups is refused. The server slows down password guessing and ends a session whose sign-in was copied.
- **Signed in at a glance.** The logo and the tray icon turn violet while the PC is signed in to cloud backup.
- **Password change** on the Cloud page. Your other PCs are signed out, and the backup passphrase stays the same.
- **Export.** Save every finished session as CSV for a spreadsheet or as JSON for other tools, with notes, trust labels and, in JSON, each game's status and earlier playtime.

### Platforms

- **Windows** with an installer for your user account.
- **Linux** as .deb, .rpm and AppImage. Every release is installed and started on Debian, Ubuntu, Fedora, Arch and openSUSE before it is published.
