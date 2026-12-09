# Backups

Vaultime backs up your library and history to a folder by itself every day. A sync folder keeps those backups on your other PCs too. Cloud backup to a server you or a friend run is an optional extra, encrypted on your PC before anything leaves it.

## Local backups

Local backups are plain folders you can keep anywhere. Settings, Local backups holds everything about them.

Back up automatically
: On from the start. Vaultime makes a backup once a day and when it quits, unless the last one is less than an hour old or nothing changed since, and keeps the newest seven. Quitting never waits for a merge, a cloud upload or another backup that still runs. The backup then comes at the next start, and so does one after a crash or a power cut. The backup on quit goes to the `backups` folder inside the data folder, so a folder you picked never holds up quitting, and the next backup carries it into that folder once it is there. Which backup is newer goes by the history it holds, as this PC's ledger notes it, and between backups of the same history by the order Vaultime made them in, never by the clock, so after the clock was set back the newest one is still the one kept and handed to your paired devices, and how old a backup of the running Vaultime is goes by a clock that counts through sleep and that no one sets. Backups you save by hand are never deleted.

Automatic backups go to
: The `backups` folder inside the data folder to begin with. **Change** picks another one. A folder on another drive keeps your history safe when the drive fails. On a Mac, a folder that macOS asks about waits until you opened the window once, see [macOS](platforms.md#macos). Vaultime never makes a folder you picked anew, so while its drive is unplugged no backup fills up another disk in its place. Several PCs may share one folder, each keeps and deletes only its own backups. To keep your backups on your other PCs, use a [sync folder](#sync-folder). The backups Vaultime saves before a merge and for paired devices always stay in the `backups` folder inside the data folder, so a drive that is away or slow never holds up a merge. A daily backup takes what it holds in a moment and writes it into the folder you picked while merges, restores and uploads go on. One that a restore came between is left out, and the next one takes its place. Those that older versions saved in the folder you picked go as new ones take their place.

Save a backup
: Makes a backup right now, into a folder you pick.

Restore from a backup
: Shows what is inside a backup, and only **Replace with this backup** replaces your history with it.

Restore from a file
: The same for a backup saved as one zip file, like one a phone saved.

**History** lists the latest backups with their time. While automatic backups fail, as when their folder is on a drive that is away, it says so first, with why, until one gets through. When Vaultime cannot read whether automatic backups are on or where they go, it makes none rather than guess, and History says so.

Automatic backups keep an image that did not change in one file they share. When a new backup finds that file damaged or gone, it copies the image afresh and puts the sound copy back into every backup of this PC in that folder, so restoring an older one brings the image back.

### On a phone

A phone picks no folders, so Settings, Local backups there saves and restores one file through Android's file picker, which reaches your phone's storage, Downloads, a USB stick or a cloud drive app you have.

Save a backup
: Saves a backup right now as one zip file, where you pick.

Restore from a file
: Opens such a file, made on this phone or saved from a PC's backup folder as a zip, as Windows, macOS or Linux zip a folder, and shows what is inside it. Only **Replace with this backup** replaces the history on the phone with it.

The phone keeps its daily backups in its data folder, which uninstalling Vaultime deletes, so save a file now and then or back up to a PC or a server. Android's own backup leaves Vaultime out, as the key that signs a phone's ledger must never reach another phone.

## Sync folder

A sync folder is a folder that a sync service or a NAS keeps the same on every PC, such as one in Dropbox, Google Drive, OneDrive or Syncthing. Settings, Sync folder holds it.

Folder
: **Choose** picks the folder. Vaultime keeps a folder named Vaultime in it, with a folder for each PC, and copies a backup of this PC there right away, or once the drive of the automatic backups is back when it is away. A folder that holds no backups yet is [encrypted](#encryption) as you choose it. Choose the same folder on each of your PCs. A PC that holds nothing of yours of its own yet, no play it recorded and no change you made to its library, copies nothing, so a new install can restore first. **Stop** leaves the backups in the folder, keeps new ones on this PC and forgets the folder's key on this PC.

Each PC copies every automatic backup there and keeps its newest three. Every image is stored once, so your sync service uploads an unchanged cover only once. Each image and database is checked as it goes in. A new backup reads the images already there, and every copy the database, so one that got damaged there is replaced. A backup whose database got damaged on this PC stays out, and the next check makes a new one in its place. A PC only ever writes its own folder, and never through a link: while its folder there or the folder of its images is a link, the section says so and nothing is copied or deleted, and a link in place of a backup or an image is replaced. The backup made when Vaultime quits goes there at the next start, so a folder that is away never holds up quitting. A folder that is away, like a NAS that is off, gets the newest backup once it is back. While automatic backups are off, no new backup of this PC reaches the folder.

Below the folder, every PC with a backup there has a row:

- **Merge** brings in another PC's sessions the first time, with the same dialog as any [merge](several-pcs.md#merge-another-pc). After that its newer backups come in by themselves within the hour, each time you open the window or come back to it, and right after a restore, as from the cloud.
- **Restore** replaces this PC's history with that backup, after the same preview as a local restore. On a new install it sets the PC up again, see [Several PCs](several-pcs.md#setting-a-pc-up-again).

A folder that is away, like a drive that is unplugged, or one the system does not let Vaultime open says so in place of the rows. On a Mac, allow Vaultime the folder in System Settings, Privacy & Security, Files and Folders. When the newest backup of this PC did not get into the folder, the section says why until one does.

Only one copy of Vaultime puts the backups of a PC into the folder. When another copy runs as the same PC, as after an earlier Vaultime's data folder was copied to a new PC, the section says so, and choosing the folder again with **Change** on the PC you use makes that copy the one that does.

A backup the sync service is still bringing in fails its check and waits for the next look. One whose images are not all there yet waits for them up to an hour before it comes in by itself, then comes in without the missing ones, which come at a later look once they arrived. **Merge** and **Restore** never wait for them.

### Encryption

A folder Vaultime encrypted holds every backup sealed with a key your PCs share. Each PC keeps the key in the system's credential store, never in a backup, and seals what it writes before it leaves the PC: the database deflated to about a quarter of its size, so the folder holds about a third of what plain backups take, and the images in packs. Your sync service, or anyone who gets the folder, sees how many PCs share it, how many files each keeps, their sizes rounded up and when they change, the folder's random id, when and how often its key changed, by the key files in its `keys` folder, and when a PC joined with a code, by the short-lived files in its `join` folder. It sees no names, games, images or play times. Each file opens only as what it is, where it is, so a file that was changed, renamed or moved from another folder does not open and is left out, and the PC's next older whole backup comes in its place. One cut short waits as one still syncing, for up to an hour. Which play counts stays with the [ledger](ledger.md), as for every backup.

- The first PC shows the folder's **recovery key** once, apart from the one of a cloud account. Keep it in a password manager, on paper or in the file **Save as file** writes. Without it, or a PC that has the folder's key, nobody can open these backups, Vaultime included. The dialog closes only once you tick that you keep it. When Vaultime stops before you tick, the section says so and offers **Change the key** for a new one. On Windows the window stays out of screenshots, recordings and shared screens while it shows the key. Elsewhere, or when that fails, the key stays hidden until you pick **Show anyway**, and **Copy** and **Save as file** work meanwhile.
- The section shows **Key**, Encrypted, while this PC holds the key. **Add a PC** shows a code for another PC, which works for one PC and for 10 minutes. Type it on the other PC with **Type a code**, keep Vaultime open on both, and pick **Let it in** once this PC asks. The two PCs never meet on a network: the code runs a short handshake through two files in the folder, so the sync service may take a minute each way. The key goes only to the PC that typed the code, sealed for it alone, and nothing in the folder opens with the code later. Five tries that do not open with the code, or two PCs that type it at once, end it. When the credential store of the PC that typed the code does not take the key, its dialog says why, and **Try again** asks the store once more without a new code. On Windows the window stays out of screenshots, recordings and shared screens while it shows the code. Elsewhere, or when that fails, the code stays hidden until you pick **Show anyway**.
- A PC that has no key for the folder copies nothing into it and says how to open it. **Use the recovery key** opens it with the folder's recovery key, also while every other PC is off, and copies a backup of this PC in right away. The recovery key of a cloud account does not open it, and the form says so.
- Work in the background never has the system ask to unlock its credential store. While the store stays locked, Vaultime copies nothing into the folder and the section says so, and **Unlock** asks for it once for as long as Vaultime runs.
- **Change the key** makes a new key and shows a new recovery key once. Do it when a PC you no longer use still has the key, or the recovery key got out. This PC's next backup goes in with the new key and its backups with the old key go. The old recovery key and the old key open nothing written after the change, only what was there before, which a PC that had the key could read anyway, and what your sync service keeps in its version history. Every other PC stops copying into the folder until you open it there again with **Type a code** from a PC that has the new key, or with the new recovery key. Its own backups go on meanwhile, and its next copy carries everything.
- Only a PC that held the old key can write a change the others take. A key file that does not check out is ignored and named in the section. A PC that finds a newer key file it cannot check, as the one between is missing, stops copying to be safe and names it: if none of your PCs changed the key, delete that file from the folder's `keys` folder. A key file that names this PC as the one that changed the key, which it did not, offers **Change the key** here.
- When two PCs change the key at once, or encrypt a new folder at once, each keeps its own, and the section says when backups of another PC use a key this one lacks. Type a code from the PC whose key all should share on the others. A key file no backup uses goes after a week.
- When the folder's key file is gone, the section says so, as a new PC needs it to open the folder with the recovery key. **Change the key** writes a new one.
- Each PC notes which folder it keeps the key for. While its credential store does not answer, lost the key or holds one that does not read, it copies nothing into that folder, so it never writes plain backups where it sealed them before, and the section says so. When the folder then holds no key file and nothing sealed, as when its drive is away and the place it was mounted at shows, connect the drive, or choose the folder again with **Change**, which encrypts it anew. While the credential store does not answer, **Stop** and **Change** leave that folder as it is and say how to get the store back: unlock its keyring, start it or restart the PC, or set a keyring up where none is there now. Only where no keyring is there at all does **Change** still choose a folder that needs no new key, as one with backups in it.
- A PC that keeps no key for its folder works on without the credential store. A plain folder it never encrypted, which holds no key file and nothing sealed, goes on taking plain backups while the keyring is locked, fails or is not there. A system without a keyring keeps a folder you choose plain and says so. A keyring that is there but fails, as when you dismiss its prompt, fails the choice of a folder Vaultime would encrypt, and you can try again, while a folder that needs no new key is chosen all the same.
- When the drive of a folder you choose drops while Vaultime encrypts it, or a backup still on its way into it holds it, Vaultime keeps the key it made until it can remove what it wrote there, which it does once the drive is back, when Vaultime starts, or at the next **Change** or **Stop**. Until then it chooses no other new folder to encrypt, nor that folder at whatever path its drive comes back, which it knows by the key file there, and says which one waits. Should such a key file be in the folder you use, the section says so and offers no way in, until Vaultime removes it. **Let it go and choose** chooses anyway, without waiting for a drive that does not answer: the Vaultime files that pick left there stay unreadable, for you to delete.
- Choosing a folder, **Stop** and the section's other steps wait at most 30 seconds in all for a backup still on its way into a folder and for a first look at a drive or share that does not answer, then say so. A first backup such a step puts in that does not get there says why in the section.
- One of these steps runs at a time. Another you start meanwhile, as after you left Settings and came back, says so and does nothing, and the section shows the first as running until it is done. Ticking that you keep a recovery key always counts. A step whose folder does not answer, as on a drive or share that dropped, ends and says so, and one whose folder stops answering while it writes there waits for it, which the section says after a while.

If every PC is lost, install Vaultime, let the sync service bring the folder, choose it, open it with **Use the recovery key**, and restore the newest backup of the old PC with **Restore** on its row, keeping the switch that says this PC is that one set up again.

> [!NOTE]
> A folder of plain backups, like one Vaultime 0.7 made, stays unencrypted. Anyone who can open it can read them.

## Devices at home

Settings, Devices at home pairs a phone or another PC with this PC over your network at home. Paired devices hand each other their newest backup directly, without a server or a sync folder, and every backup that comes in goes through the same checks as a merge.

On the PC, **Add a device** shows a code for a few minutes: a QR code for a phone, and the same pairing as an address and a code to type. On a phone, pick **Scan a code** under Devices at home and hold the camera over the QR code, or pick **Type the code** and type the address and the code. On another PC, pick **Pair with another PC** and type them. A typo in the code, a wrong character or two characters swapped, shows before Vaultime dials. The PC then names the device that asks, and it pairs only once you pick **Let it pair**. Your first answer stands. Closing the code on the PC, or **Cancel** on the device, stops the pairing until the device accepted the PC, and each side keeps the pairing only once the other confirmed it, so a connection that drops leaves neither side paired. Each side signs the pairing with the key of its ledger. A device that names a device Vaultime knows but cannot sign with a key known for it only says it is that device, which the PC tells you before you let it in. It pairs, its play waits for you to confirm its key with **Merge**, and it never takes the place of a device paired with another key. A phone that joins your cloud account by the QR code is weighed the same way. A code works for one device. A device that tries a wrong code five times can try it no more, while the code still works for the others, so no device ends it. On Windows the window stays out of screenshots and shared screens while it shows the code. Elsewhere, or when that fails, the code stays hidden until you pick **Show anyway**, so show it only while nobody records or shares your screen.

The device that took the code syncs with the PC: a phone each time Vaultime comes to the front, every 15 minutes while it stays there and right after it wrote new play, a PC when Vaultime starts and every hour, and either one when you pick **Sync now**. Each side takes only a backup newer than the one it has, and only the images it lacks. A backup that brings a key this device does not know yet, or sessions that fail their check, waits for you with **Merge**, as in the sync folder. **Remove** ends the pairing on both devices, and from then on nothing passes between them. A device you remove on the PC hears it on its next sync, and a PC you remove on a device hears it at once, or the next time the device reaches it. Until then its row says Removing, and **Forget now** lets go of a device that is gone for good, which Vaultime also does by itself 30 days after you removed it. When the other device removed this one, its row says so, and **Forget** takes it away, or Vaultime after 30 days. Each lets go of the backup the other handed over, and the play that came in stays. A sync in the background never has the system ask to unlock its credential store, where the key it pairs with is kept. The first time you bring Vaultime's window to the front after it started, it reads the key once, which may ask, and holds it for as long as Vaultime runs. While the store stays locked, the row says so, and **Unlock** asks for it again.

Before each sync, the device that took the code looks for the PC: a few short messages straight to the addresses the PC had, then one to every device of the network, so a PC that got a new address from the router is found again. It looks only in a network at home where it reached the PC before, which a PC knows by its address range and its router. A PC whose system does not know the router's hardware address at that moment, as right after waking, first sends the router one empty message so that it does. A phone knows it by the range alone, as Android names the router only to apps that may read your location, so it also looks in another network that uses the same range, as many routers do. A phone looks only over Wi-Fi or Ethernet, never over mobile data. Elsewhere, or while a VPN takes the traffic of the network at home, the device does not look and says so, and it does not pair there either. These messages name neither device and go to ports from 49152 to 65535 that change every 15 minutes. The PC answers only a message sent since Vaultime started there, by the time the message names and allowing for a clock up to two minutes behind, so one that someone recorded before gets no answer.

While a device is paired, the PC hears for these messages on all its addresses and answers only from its address in your network at home. It takes connections only while a code shows, at the address the code shows, and for up to 20 seconds after it answered a paired device, at the address it answered from, each time on a new port from 49152 to 65535. It answers a device only while a code shows or once that device paired, and each side proves itself with a key the other one kept when they paired. A device that dials without the code learns nothing of the PC, not even its key. The connection is encrypted with the Noise protocol. The first time, your system may ask whether Vaultime may take connections. Allow it for your network at home, or a paired device cannot reach the PC. On Android 17 and later, Vaultime asks for Nearby devices when it pairs.

> [!NOTE]
> Pairing works only while both devices are in the same network at home and Vaultime runs on both. Away from home, use cloud backup.

## What a backup holds

A backup holds your games, every session with its full log, the ledger, your settings and the cached artwork.

Some things belong to the PC they were set on:

- The look, the text size, the window size, the folder automatic backups go to and the sync folder are in the backup, but a restore keeps this PC's own. On a PC where nobody ever changed the look, like a new one, the restore brings the look of the backup: mode, ground tone, accent, where the background comes from, and its dim and blur. The text size never comes from a backup of another PC, as it suits the screen it was picked on. A picture of your own stays out of backups.
- The background picture and the key that signs the PC's ledger are left out of backups.

The ledger notes every restore.

## Restoring

A restore takes in only the sessions that pass their check with the keys this PC trusts, or that this PC vouched for before in the same state. A session of this PC that was still running when the backup was made is closed as [Recovered](trust-labels.md) at its last saved time, counting at most five minutes past the last note the ledger holds. On a phone, a session its read of the usage history held open, as the game could still come back, stays as the backup holds it, as another device may keep a longer copy of it. Vaultime adds nothing to it any more, and play after it counts as a session of its own. A session another PC was still running stays open as that PC recorded it, see [Several PCs](several-pcs.md#running-sessions). A backup of a PC this one has never seen is taken at its word, like a [first merge](several-pcs.md#which-sessions-count). The sessions and games of another PC stay that PC's, as after a merge: only that PC [corrects](several-pcs.md#corrections) its sessions, and this PC never tracks its games.

On a fresh install with no history of its own, restoring a backup of another PC makes this PC continue as that PC. The restore preview asks first, with a switch that is on by default. Turn it off and this PC stays the PC it is, and the backup's sessions come in as another PC's, as on a PC with history of its own. See [Several PCs](several-pcs.md#setting-a-pc-up-again). A phone never continues as another device: the sessions of a backup another device made stay that device's, and the phone goes on as itself, under its own name, never with the keys of the device that made the backup.

Vaultime refuses a backup that is damaged or holds database parts it never writes.

Before every restore, from a folder, a file, the sync folder or the cloud, Vaultime saves a backup of what it replaces, also while automatic backups are off, so restoring that backup undoes a restore made by mistake. A device without games has nothing to keep and saves none. These backups stay in the `backups` folder inside the data folder, named `vaultime-before-restore`, and the newest three are kept, counted once a restore went through, so a restore of the oldest of them that fails keeps it. A restore that failed and is tried again saves no second one. **History** lists them as Before a restore.

## Cloud backup

> [!NOTE]
> Cloud backup runs on a Vaultime server that you or a friend set up, on a rented server or a NAS at home. [Your own server](own-server.md) shows how. Vaultime works fully without it.

### Turning it on

Cloud backup is off on a new install, and the menu has no Cloud page. Turn on **Use cloud backup** under Settings, Cloud backup, and the Cloud page joins the menu. Turned off, Vaultime neither signs in nor uploads backups, and it does not read a saved sign-in from the keyring. A PC that is signed in keeps cloud backup until you sign out.

### Signing up

On the Cloud page, type the address of the server under **Your server** and pick **Connect**. Vaultime checks that a Vaultime server answers there, remembers it for this PC and says whether it takes new accounts and whether they need a sign-up code. **Create an account** asks for a username and a password of at least 15 characters, and for the sign-up code on a server that has one. Whoever runs the server gives you the code. A few words in a row make a password that is long and easy to remember.

Vaultime then shows your recovery key once. Copy it or save it as a file, keep it where only you can reach it, and tick that you did. With it you can set a new password when you forget yours. On Windows and a phone the window stays out of screenshots, recordings and shared screens while it shows the key. Elsewhere, or when that fails, the key stays hidden until you pick **Show anyway**, and **Copy** and **Save as file** work meanwhile.

> [!CAUTION]
> Your password, your recovery key and the devices signed in to your account are the only ways into your cloud backups. A signed-in device makes a new recovery key without asking for the password, so keep your devices locked. Nobody else can let you in, whoever runs the server included. Your local backups depend on none of them.

### Signing in

On another PC, connect to the same server and sign in with your username and password. The PC opens your account's key with the password, so it reads your backups at once. An account made before Vaultime 0.8 signs in with its email address once a PC moved it, see [Moving from 0.7](#moving-from-07).

A phone joins without a password. On a PC that is signed in, pick **Add a phone** under Your devices, then **Show the code**. On the phone, turn on **Use cloud backup** under Settings, Cloud backup, then pick **Scan a code** on the Cloud page and hold the camera over it. Both screens then show the same six digits. Pick **Let it in** on the PC only if they match, and the phone signs in to your account and backs up as a device of its own. The code holds a secret the server never sees, and your account's key reaches the phone sealed for it alone. A code works for one phone and a few minutes, and a second phone that scans it ends it. On Windows the window stays out of screenshots and shared screens while it shows the code. Elsewhere, or when that fails, the code stays hidden until you pick **Show anyway**. Where the phone's camera cannot scan, as when it has none or Vaultime may not use it, connect and sign in on the phone with your username and password, as on another PC.

**Forgot your password?** under Sign in sets a new password with your recovery key. **New recovery key** under Account replaces the recovery key from a PC that is signed in, as when the saved one is lost. The old one stops working, and Vaultime shows the new one once.

### Moving from 0.7

A PC still signed in with Vaultime 0.7 shows **Move your account** on the Cloud page. Choose a new password of at least 15 characters. Your backup passphrase works too if it is that long. The backups you made with 0.7 stay readable, as the PC takes the key of your backup passphrase along into the account. A PC where the passphrase was never entered asks for it when the account has backups. Vaultime then shows your recovery key, and your other PCs sign in with the new password. **Sign out instead** forgets the sign-in of 0.7 on this PC and with it the key of your backup passphrase, after it asks. The account and its backups stay on the server, and another PC still signed in with 0.7 can move it. Until one does, this version cannot sign in to it. If no PC is still signed in with 0.7, the account cannot move: create a new account.

The first backup after the move uploads every image again, as the account's new key names them anew, while the backups of 0.7 keep their copies until they rotate out. An account near its space limit may then hear that its cloud storage is full: delete backups of 0.7 you no longer need on the Cloud page and back up again.

### How it works

- Backups are encrypted on your PC with your account's key before they are uploaded, so the server only stores data it cannot read.
- Your password never leaves your PC. Vaultime stretches it with Argon2id into a key that signs you in and a key that opens your account's key. The server keeps only a hash of the first and your account's key locked with the second.
- The sign-in and the account's key stay in your system's keychain, so daily backups run without asking.
- **Back up every day** uploads a backup of this PC once a day while you are signed in, once something changed since the last one, whatever your other PCs upload. On a phone the switch is **Back up automatically** on the Cloud page. While Vaultime is in front, the phone looks when it opens, each time it comes back and every 15 minutes, and backs up once something changed and its newest backup is at least 20 minutes old. Sessions that came in from your other devices do not count as a change on a phone, as they back up their own, except those of a device with no backup in the account, which the phone takes there. A merge that brings anything else the phone did not have yet, like a game, a cover, a note or a status, counts once, as the phone backs up its whole library. What you change on the phone always counts, also on the games and sessions of your other devices. **Back up now** uploads one right away.
- A backup waits while the key of this PC's ledger waits for the credential store, see [The ledger and integrity](ledger.md#when-the-credential-store-is-locked).
- The daily backup and the merges that come in by themselves never have the system ask to unlock its credential store, where the sign-in is kept. The first time you bring Vaultime's window to the front after it started, it reads the sign-in once, which may ask, and holds it for as long as Vaultime runs. While the store stays locked, the Cloud page says so and the daily backup waits, and **Unlock** asks for it again.
- Artwork is stored once per account, so unchanged covers are not uploaded again. A merge downloads only the images it takes in.
- **Restore** on a backup works like a local restore, after you confirm.
- **Your devices** lists every PC and phone signed in to your account, by the name you gave it. A PC from a version before 0.7 shows as Vaultime Windows Desktop or Vaultime Linux Desktop. **Remove** signs out a device you no longer use and frees its place, and its backups stay.
- **Change password** asks for the current password and a new one. **Sign out my other PCs** is on by default, so a password that got out stops working everywhere else. Your backups stay as they are.
- When another copy of Vaultime backs up as this PC, as after you copied the data folder of an earlier Vaultime to a new PC, the server turns this PC's backups away and the Cloud page says so. **This is the PC I use** takes its place back, and from then on the server turns the other copy away.

### Space and rotation

Every account on a server gets the same space, by default 1 GiB for backups and artwork, and keeps up to 30 backups. Whoever runs the server can [change the limits](own-server.md#limits). **Space used** on the Cloud page shows how much is taken. When there are 30 backups, a new backup replaces older ones once it is safely stored, first the oldest of the PC or phone with the most backups, so one that backs up often never pushes out the history of the others. When the space is full, older ones make room until the account fits again: of the oldest backup of each PC or phone, the one that frees the most space goes first, so a large old backup goes before many small ones. The newest backup of each PC always stays, so your other PCs can merge it. An account keeps backups of up to 50 PCs, phones included. Past that, a new PC backs up once you delete the backups of one you no longer use on the Cloud page. The server refuses a backup larger than 512 MiB or one that does not fit the space beside the newest backups of your other PCs. It also refuses a new backup of a PC less than 15 minutes after that PC's last one. The limits are there so that no account can fill the server.

### What the server sees

Your username, the platform and app version of each PC you back up from and when it registered and last signed in, and for each backup when it was made, how large it is and how many games, sessions and images it holds. It also sees the encrypted size of each image, the public keys each PC signs its [ledger](ledger.md) with and the newest ledger entry each backup holds, so a merge from the cloud can check them, a copy that fell behind cannot upload as the newest, and a PC that merged a newer backup refuses an older one. The name you gave a PC goes with its registration and its backups, encrypted with your account's key. Your password never reaches the server, and the server cannot read your games, sessions, artwork or PC names. The [privacy policy](../../legal/privacy-policy.md) has the details.
