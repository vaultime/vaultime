# Privacy Policy

**Effective date:** December 14, 2026

Vaultime is a local-first application for Windows, macOS, Linux and Android that tracks how long you play games. This policy explains what data it keeps, where, and why.

The controller responsible for this data under the GDPR is Dominik Schwimmbeck, reachable at [vaultime@outlook.de](mailto:vaultime@outlook.de).

## 1. Data on Your Device

Everything below stays on your device unless you choose to back it up to a sync folder, a paired device or a cloud server:

- **Game library.** Titles, executable paths, install folders and the id a launcher gives each of its games.
- **Session history.** Start and end times, runtime, active and idle time, and integrity records. A session on a PC also notes how long after the PC started it began and each of its saved notes was made, counted through sleep, so the sessions of one start of the PC compare by when they ran whatever the clock showed. With the session's times, this also tells when the PC was turned on. It names that start by a keyed hash of what your system calls it with the ids of the PC and of its system's install, and that install by a keyed hash of both ids. The hashes cannot be turned back into either and tell only which sessions began in one start of the PC and which ran on one install.
- **What you write down.** The status you give each game, notes on sessions, sessions you add by hand and the reasons you give for corrections.
- **Earlier playtime.** If you import it, the playtime Steam counted for the games in your library and when you last played them there.
- **Artwork.** Images found in your game folders or imported by you, plus cached thumbnails.
- **Programs seen running.** For a program from your game folders that runs in front without being in your library: its path, a title made from its folder or file name, how long it ran in front and when it was first and last seen, so Discover can offer it. This stays on your device and is left out of backups.
- **Programs Discover offered.** The paths of the programs and install folders Discover showed you or of games you removed, and the ids their launchers give those games, so it offers each one only once and adds no game you removed again.
- **On a phone.** The apps you picked as games with their icons, and Android's record of when they came to the front and left it and when the screen went off or the phone shut down or started. Vaultime copies that record into its data folder in the background, about every hour while Vaultime is closed, the phone is online and its battery is not low, and once a day in any case, into a file for each day it copies, as Android keeps it only about ten days, with Android's count of the phone's starts and when the phone started by its clock at the copy. Each time it reads the record into sessions, it removes the files whose events all lie more than an hour before where that read stopped, but never the newest file. A file that does not read whole stays until no read can need its day, ten days after it, and then goes with a line in the log. The copies stay on the phone. The games, their covers and the sessions made from the record go into your backups like those of a PC. Each of those sessions notes Android's count of the phone's starts and when the phone started by its clock, so a later read can follow a clock you set. Android tells Vaultime when the phone starts and when its clock is set, also while Vaultime is closed, and Vaultime then notes the same two numbers with the time since the start in a file of its data folder. It notes them there too when it opens and finds no line of the phone's current start yet, the clock changed or that it was force stopped, so the file shows when it was opened then, and when a read of the record finds the clock missing from the file. The file holds nothing about play, never leaves the phone and drops its oldest starts once it grows past 2000 lines. The phone also notes a keyed hash of the id Android gives Vaultime on it in its device entry and in each session it reads. Android keeps that id while the phone, its user and the signature of the app stay the same, also when you install Vaultime again, and changes it when the phone is reset, so the play of one phone counts once across its installs. The hash cannot be turned back into Android's id, no other app can match it, and it says nothing about you.
- **Settings.** Tracking preferences such as the idle threshold.
- **Device identity.** A random ID created on the first start, used to tell your devices apart in your history.
- **Paired devices.** For each phone or PC you paired at home: its random ID, the name and system it gave, the key it proves itself with, for a PC its address in your network and the networks where your device reached it, by their range and, where the system tells it, the hardware address of their router, and when it last synced. A device you removed stays on the list until it heard so, and one that removed yours until you forget it, each for at most 30 days. This list is left out of backups.
- **Backups of paired devices.** The newest backup each paired device handed over, with its images, unencrypted like a local backup.
- **Logs.** Technical log files in the app's log folder, used for troubleshooting.

This data lives in the app's data folder and its log folder on your device. Vaultime sends it only where you set it up to go: a sync folder, a paired device or a cloud server.

**Devices at home (optional).** Once you pair a phone or another PC at home, the paired devices hand each other their newest backup directly over your local network by themselves whenever the device that took the pairing code syncs: a PC when Vaultime starts, every hour and two minutes after a game on it ended, a phone while Vaultime is in front and, while it is closed, about every hour once new play came. No server is involved. Before each sync, a device looks for its PC with a few messages in a local network where it reached the PC before, a phone only over Wi-Fi or Ethernet, never over mobile data. A PC whose system does not know the hardware address of the network's router at that moment first sends the router one empty message so that it does. A phone tells networks apart only by their address range, so it also sends them in another network that uses the same range. They name neither device. While a device is paired, a PC hears for these messages on all its addresses and answers only from its address in your local network. It takes connections only while a pairing code shows and for up to 20 seconds after it answered a paired device, and lets in only a device that holds the code or that it paired with.

**Sync folder (optional).** Once you choose a sync folder, Vaultime copies its backups there, so the service or NAS that keeps that folder the same on your devices holds them too. A folder Vaultime encrypted holds them sealed with a key only your PCs keep: the service sees how many PCs share the folder, how many files each keeps, their sizes rounded up and when they change, the folder's random ID, when its key changed and when a PC joined with a code, but no names, games or images. As a PC copies its play there at the start of the hour after a game ended or Vaultime started, those changes tell the service the hours in which play on that PC ended or Vaultime started there. While plain backups of a PC that has not updated remain in the folder, the empty backup each PC that encrypted leaves in its old place names that PC's device ID, which older versions made from the computer's name. A folder of plain backups, like one an earlier version made or one chosen on a system without a keyring, holds them unencrypted.

## 2. Cloud Backup on a Server You Choose (Optional)

We do not run a cloud backup service. Cloud backup works with a Vaultime server that you or someone you trust sets up, and whoever runs that server is responsible for the data on it. Vaultime contacts a server only once you turn cloud backup on and enter its address, and sends it your data only after you sign in. A Vaultime server stores:

- **Account.** Your username, whether the account may sign in, and when it was created. Accounts made before version 0.8 keep their email address as their username.
- **Password.** Never the password itself. The app stretches it with Argon2id on your device into a login key, of which the server keeps only a hash, and a key that locks your account key. An account made with Vaultime 0.7 sends its old password once more when it moves, which the server checks against the hash a server of 0.7 kept and then deletes together with that hash.
- **Keys.** Your account key, locked once with your password and once with your recovery key, so the server cannot open it, the settings the app stretches your password with, a hash of what your recovery key gives for signing in, and the public key that checks the changes your devices sign.
- **Sign-in sessions.** Hashed refresh tokens with the device they belong to, when each was handed out, renewed or ended, its expiry and whether the session renews strictly, as one that a request with an ID opened or renewed does.
- **Devices.** A tag the app makes of the device's ID with your key, which the server cannot read back, a label of its platform such as Vaultime Windows Desktop, the platform, the app version, when the device registered, and when it last signed in or told the server its new name or app version, as after a rename or an update. The name you gave the device is stored with it encrypted with your key, so the server cannot read it. For each of your devices also the public keys it signs its history with, which the server keeps once registered up to its limits, past which it forgets the oldest, so another of your devices can check a backup it merges.
- **Backups.** An archive of your local data that is encrypted and padded on your device before upload, so its size tells only roughly how large it is. The key comes from your account key, which only your devices can open, so the server cannot read the archive. Next to it the server keeps its size, its checksum, when it arrived, the tag of your device and the newest entry of the device's history it holds with the key that signed it, so a copy that fell behind cannot upload as the newest, and a device that merged a newer backup refuses an older one. A PC uploads two minutes after a game ended once its newest backup is an hour old, so when its backups arrived can tell the server when play on it ended, to within minutes. Its label, when it was made, the app version that made it and the number of games and sessions, and the name you gave the device, are stored with it encrypted with your key, so the server cannot read them. Which images it uses stays visible, see Artwork.
- **Artwork.** Every image is encrypted on your device the same way and uploaded once, then shared by all backups that contain it. The server knows how many images you store, their encrypted sizes and which backups use them. Each image is named by a code made from the image and your key, so the server cannot read an image or match it with anyone else's. Its size stays visible, and covers of well known games have well known sizes, so a size can hint at a game.
- **Sync folder key.** For an account whose devices share an encrypted sync folder, the folder's key sealed with your account key, so the server cannot open it, with the folder's random ID, the key's generation and a check that tells keys apart without telling anything about them, and when it changed. Deleting the account deletes it.
- **Links for a phone.** While a PC shows a code for a phone to join your account, for a few minutes: the account and the PC that opened it, a hash of the code's token, the phone's request and what the PC hands it, both sealed so the server cannot read them, and the details of the phone listed under Devices once the PC lets it in. The server deletes the link once it ran out.
- **Answers for a resend.** A change your device may have to send again, as when its answer got lost, carries a random ID, and the server keeps the change's answer for a resend under a hash of that ID: that of a change from a signed-in device, or of the move of an account made with Vaultime 0.7, for a day, at most 64 for each device, and that of a sign-up, a sign-in of a new device, a password set with your recovery key or a phone's claim of its sign-in for 15 minutes, and that of a renewal of a sign-in until the token it handed out is used or runs out or the device is removed. Each answer is sealed with a key that comes from the ID, which only your device holds, so the server cannot read it once the change is done. It names the device, the moved account, the sign-in session or the phone's link it came from, or for a sign-up, the sign-in of a new device or a recovery only the kind of request.

The server does not store IP addresses in its database. To slow down password guessing it counts requests per IP address in its memory, holds them only as hashes keyed with a random key it makes at each start and never writes them to disk. Wrong passwords are counted per account name in its database, kept as a hash of the name keyed with a secret of the server, which the database does not hold, with when the count began and, once there were many, until when the next try waits, and forgotten after a right password or recovery key, or a day after the count began.

## 3. Data We Do Not Collect

- No analytics or telemetry.
- No crash reports.
- No advertising identifiers or behavioral profiling.
- No camera pictures. On a phone the camera runs only while you scan a code to join your cloud account or to pair with a PC, and only with the camera permission you give it. Vaultime reads each frame for the code on the phone and keeps none of them.
- No cookies and no tracking on the website. It loads nothing from other services, its fonts come from the same server.
- No data from other programs. To detect games and tell active from idle time, Vaultime reads which programs run, which window is in front and when you last used the keyboard, mouse or a controller. It keeps only that input happened, never which key or button, and stores nothing from it but the resulting active and idle time. To find games it reads the install lists of game launchers, and when you import earlier playtime it reads Steam's playtime file once. It keeps only what belongs to games in your library and the programs seen running listed in section 1, and it notes no program outside your game folders. On a phone it reads the list of apps your launcher shows, so you can pick your games, and with the usage access you give it, Android's usage history. Of that history it keeps only the record listed in section 1, nothing about other apps.

## 4. Third Parties

The website, the downloads and app updates come over HTTPS from a server operated by the Vaultime maintainer, rented from IONOS SE, which runs the hardware as a processor on the maintainer's behalf. Like any web server it sees your IP address while it answers a request, and it keeps no access logs. This serves our legitimate interest in delivering the website, the downloads and updates (Art. 6(1)(f) GDPR).

Email to and from [vaultime@outlook.de](mailto:vaultime@outlook.de) goes through Microsoft Outlook.com. Microsoft processes these messages and the addresses in them to deliver and store them. We use your messages only to answer you, which is our legitimate interest (Art. 6(1)(f) GDPR).

No other third parties, such as analytics, advertising or cloud storage providers, receive your data.

## 5. Retention

- **Local data** stays until you delete it or the app's data folder. The backups a paired device handed over stay until you or the other device remove the pairing.
- **Data on a cloud server** stays as long as whoever runs that server keeps it, or until you delete your account there. A Vaultime server replaces the oldest backups of an account once it reaches its limits, removes unfinished uploads after about an hour, links for a phone once they ran out and the answers it kept for a resend once their time is over.

## 6. Deletion

- Delete local data by removing Vaultime's data folder, its log folder, which on Windows lies apart from it in `%LOCALAPPDATA%\com.vaultime.app\logs` and on a Mac in `~/Library/Logs/com.vaultime.app`, Vaultime's entries in your system's credential store, which hold its keys and sign-ins, and the backups in a folder you picked for them. On Android, uninstalling Vaultime removes all of it but the files you saved elsewhere.
- To stop sharing with a paired device, remove it under Settings, Devices at home on either device. Nothing passes between the two from then on. The other device hears of it the next time the two reach each other, and each removes the backups the other handed over.
- Delete individual cloud backups from the Cloud page in the app.
- To remove a device from your cloud account, use **Your devices** on the Cloud page. Its backups stay.
- A Vaultime server deletes your account when one of your signed-in devices asks for it with your password, and with it, in the same step, the account's devices, sessions, keys, backups, artwork and the answers it kept for a resend, and the files of an upload that ran at that moment within the hour. Only its answer to the deletion itself stays for a day, so your device learns of it when that answer got lost.

## 7. Security

- Vaultime talks to cloud servers over HTTPS only, and over plain HTTP only to a server on the same device.
- Paired devices talk only over your local network, encrypted with the Noise protocol, and each one proves itself with a key the other kept when they paired. A PC lets the connection of a sync past its first bytes only with the proof of an answer it just gave that device.
- Backups are encrypted on your device with XChaCha20-Poly1305 before upload. Each backup carries a check value made from your key, so a wrong key is noticed. It reveals nothing about the key.
- Your password never leaves your device. Sign-in secrets, the account key, the key that signs the device's ledger and the keys of the sync folder and of pairings are kept in your operating system's credential store. A PC whose system has no credential store, such as a Linux desktop without a keyring, keeps the ledger's key in the file `device-key` in the data folder until one answers.
- Session history is kept in hash chains, so silent edits can be detected. They cannot be prevented.

## 8. Children

Vaultime is not directed at children under 16. We do not knowingly collect data from children.

## 9. Changes

We may update this policy as the product evolves. Material changes are noted in the changelog.

## 10. Your Rights

The data on your device is yours to read at any time. Settings, Export saves your sessions as CSV or JSON, and a local backup copies your library and history.

For data a cloud server holds about you, contact whoever runs it. For data we hold about you, such as email you sent us, you can ask for a copy, have it corrected or deleted, restrict its processing, receive it in a portable format and object to its processing. Write to [vaultime@outlook.de](mailto:vaultime@outlook.de). You can also complain to a data protection supervisory authority.

## 11. Contact

For privacy questions, email Dominik Schwimmbeck at [vaultime@outlook.de](mailto:vaultime@outlook.de).
