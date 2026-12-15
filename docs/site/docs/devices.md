# Adding and replacing devices

Vaultime keeps one history across your PCs and phones. Each device records its own play, and the others take it in, so every device shows all of it. This page helps you pick how they share it, set up a new device and replace an old one.

## Pick a way to share

Three ways bring your devices together, and you can use more than one at a time. Each backup that comes in goes through the same checks as a [merge](several-pcs.md#which-sessions-count), whichever way it took. Home then says up to when the play of each device whose backups came in is here, see [Home](library.md#home).

| | Devices at home | Sync folder | Cloud backup |
|---|---|---|---|
| Needs | Both devices in your network at home | A folder a sync service or a NAS keeps the same | A [Vaultime server](own-server.md) you run |
| Phones | Yes | No | Yes |
| Away from home | No | Wherever the folder syncs | Yes |
| Encrypted | On the way between the devices | Yes, before it leaves the PC, but a folder of 0.7 stays plain until **Encrypt**, and a PC without a keyring keeps one plain | Yes, before it leaves the device |

- [Devices at home](backups.md#devices-at-home) pairs a phone or another PC with a PC over your network at home. It needs no server and no account, only both devices at home with Vaultime running.
- A [sync folder](backups.md#sync-folder) suits PCs that share a folder already, like one in Syncthing or on a NAS. A phone cannot use one.
- [Cloud backup](backups.md#cloud-backup) works from anywhere, on a server you run on a rented server or a NAS.

## Add a phone

1. Install Vaultime on the phone and give it usage access when it asks, so it can read how long your games ran.
2. Bring it together with your PC. On a phone, Settings is the icon at the top of Home, and Cloud joins it once cloud backup is on, see [On a phone](library.md#on-a-phone-or-in-a-narrow-window).
   - At home: on the PC, open Settings, Devices at home, pick **Add a device** and **Show the code**. On the phone, open Settings, Devices at home and pick **Scan a code**, or **Type the code** there to type the address and the code the PC shows where the camera cannot scan. Pick **Let it pair** on the PC.
   - With cloud backup: on a PC that is signed in, open Cloud, pick **Add a phone** under Your devices and **Show the code**. On the phone, turn on **Use cloud backup** under Settings, Cloud backup, then open Cloud and pick **Scan a code**. Pick **Let it in** on the PC once both show the same digits. Where the camera cannot scan, sign in on the phone with your username and password under Your server instead. From then on the play of each comes in on the other by itself, with no merge to start: the phone's within the hour after it backed up, which it does while Vaultime is open on it and about every hour while it is closed, and the PC's with its cloud backup, once a day and within the hour after you played on it.
3. The phone syncs each time Vaultime comes to the front and every 15 minutes while it stays there, and with a PC at home also right after it wrote new play. While Vaultime is closed, it syncs about every hour once new play came, see [Android](platforms.md#android). Play you just had on the phone goes along at once, up to where the phone read it, and the phone adds its end with its next sync. Android runs the hourly sync less often for an app you seldom open, so open Vaultime now and then.

A phone is a device of its own. Its play shows on your PCs beside theirs, and it never takes the place of another device.

## Add another PC

1. Install Vaultime on the new PC.
2. Bring it together with your other PCs in one of the ways above: pick **Pair with another PC** under Devices at home and type the address and the code the first PC shows, choose the same sync folder, or sign in to the same cloud account.
3. A PC that paired takes in the other one's play by itself, also from a sync folder or the cloud. From those, the first merge of each other PC that did not pair waits for you: pick **Merge** on its row. After that its newer play comes in by itself.

## Replace a PC

1. On the old PC, make sure its newest play is in a backup: pick **Save a backup** under Settings, Local backups, or let the sync folder or the cloud take one.
2. On the new PC, install Vaultime and restore that backup before you play: from a local backup under Local backups, from the sync folder with **Restore** on the old PC's row, or from the Cloud page. Keep the switch that says this PC is the old one, set up again. The new install then [continues as that PC](several-pcs.md#setting-a-pc-up-again), with its sessions as its own. A device backs up to the cloud or the sync folder by itself only once it holds something of yours of its own: play it recorded, or a change you made to its library, like a cover, a status, a note, a link or a title. Play merged from other devices is theirs. Links between games, and links you removed, travel to every device, so each shows a linked game once. So signing in to restore from the cloud leaves no empty PC in your account, as a new install with only the games it found uploads nothing by itself.
3. Pair your devices at home again. A pairing belongs to the install, not to its backups, so first remove the old PC on each device and pick **Forget now** on its row, as the old install cannot hear it. The new install keeps no key that could prove it is the old PC, so each device says it only says it is, and its play counts there once you confirm its key with **Merge** on its row.
4. With cloud backup, sign in on the new PC, and once the old one is gone, pick **Remove** on it under Your devices.

Copying the old PC's data folder to the new PC instead makes the new one a PC of its own that holds the old one's play as that PC's. Before you play or change anything there, **Continue as** under Settings, This PC makes it continue as the old PC, as a restore does, see [The ledger](ledger.md#a-copied-data-folder).

## Replace a phone

1. Sync the old phone one last time. Android keeps the usage history on the phone itself, so play that no PC took in yet goes with the old phone.
2. On the new phone, install Vaultime, give it usage access, pick your games and add it as in [Add a phone](#add-a-phone). Each game counts as one game with the old phone's game of the same app, see [Games from another PC](several-pcs.md#games-from-another-pc). When you set Vaultime up again on the same phone, the days its earlier install counted count once, in either order and under any name, as every install on one phone notes the same id of that phone.
3. Remove the old phone on your PC under Devices at home, and under Your devices on the Cloud page. If the old phone no longer runs Vaultime, it never hears the removal, so pick **Forget now** on its row.

The old phone's play stays in the history of your PCs and comes over to the new phone with the next sync.

## Retire a device

Sync it one last time, then remove it under Devices at home and under Your devices on the Cloud page. Its play stays in the history of the others. A pairing removed on one device ends on the other too once that one hears it, so removing it on either side is enough while both still run Vaultime.

## When play does not come over

- Under Devices at home, each device says when it last synced and why the last sync failed. Where the other device failed on its side, the row says only that, as the reason may name the folders there, and the other device's row says why. A PC must be in your network at home with Vaultime running, and its system must let Vaultime take connections. A device looks for it only in a network where it reached it before. On Android 17 and later, allow Nearby devices for Vaultime: while Android keeps Vaultime from the network at home, Devices at home says so with **Allow**, or **Open settings** once you turned it down.
- A backup that brings a key the device does not know yet, or sessions that fail their check, waits for you with **Merge** on its row.
- A backup a sync service is still bringing in waits for the next look.
- More in [Troubleshooting](troubleshooting.md).
