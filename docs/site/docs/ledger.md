# The ledger and integrity

Each session keeps a log that only grows, and each PC keeps a signed ledger over those logs. Together they make most changes made outside Vaultime visible, though not every one, see [Where the checks end](#where-the-checks-end). They cannot stop them.

## The session log

A session is not a single number that gets overwritten. It is a list of events: tracking started, the times saved along the way, sleep left out, changes of the system clock, the end, and later any correction you make. Each event carries a fingerprint of the one before it, so the events form a chain. The session's totals must match its newest event that counts time.

Changing an event, removing one or editing the totals breaks the chain or the match, and the session turns [Suspicious](trust-labels.md). A change of the system clock is noted with its size, and the check adds those sizes up again, so a session whose changes passed two minutes in all without the label fails too. Corrections are events too. They name the old values and your reason, so nothing is overwritten without a trace. The event log on a game's page shows the newest events of its sessions, without the times saved along the way.

## The ledger

A chain inside the database can be rebuilt by someone who rewrites the whole database. That is what the ledger is for.

Each PC keeps a ledger, a second chain that it signs with a key of its own. The key is in the system's credential store: the Credential Manager on Windows, kept on this PC alone, the keyring on Linux, the keychain on a Mac and a store sealed by Android's Keystore on a phone. The file `device-key-binding` next to the database names the key, the keys it replaced and a mark of this machine made from its id. Neither goes into a backup or leaves the PC through Vaultime, and a copy of the data folder does not carry the key while the store holds it. A machine whose credential store takes nothing, as a Linux desktop without a keyring service, keeps the key in the file `device-key` next to the database, bound the same way, until a store answers. The ledger:

- pins a session's record when the session starts, every five minutes while it runs, idle time included, when it notes a change of the system clock, when it ends and when it is corrected,
- notes every session you remove, together with its game,
- notes every restore and every session taken in from another PC,
- notes when a new install takes over the PC whose backup it restored, see [Several PCs](several-pcs.md#setting-a-pc-up-again).

Next to its own ledger, a PC keeps the ledgers of the other devices it trusts that a merge brought, as those devices wrote them, so its backups pass that play on with the pins of the device that recorded it, see [Several PCs](several-pcs.md#which-sessions-count).

The file `device-keys` lists every public key the PC has signed with or took over, so older entries still count as its own after a new key. The ledger names them too: each new key's first entry names the key that handed the PC over to it, and a takeover names the keys it took over. So when `device-keys` is lost or older than the ledger, Vaultime counts those keys as its own again at the next start and lists them in the file once more.

Every restore gives the PC a new key. Its ledger goes on in a new chain, whose first entry the old key signs to hand the PC over to the new one, instead of going on from the restored copy of the old chain. The old key stays in the credential store under its own entry, so it can still hand the PC over on your cloud server. A restore keeps the new key before it puts the restored history in place, so a PC that goes down in between starts with the new key and the history it had. The new key's first entry then still carries the handover.

Between two pins, Vaultime saves a session's time every 30 seconds without pinning it. After a crash, a session counts up to its last saved note, but at most five minutes past the last one the ledger holds. A session whose notes run further, as when the last one was raised outside Vaultime, counts up to those five minutes and turns Suspicious. Sessions recorded before Vaultime pinned these notes keep their time as it was.

A session that was rewritten outside Vaultime, even with its own log rebuilt to match, no longer matches what the ledger pinned and turns Suspicious. So does a session no ledger knows. Sessions recorded before the ledger existed were taken in as they were when it began.

The ledger begins on the first start of a PC, and a start where it cannot begin stops with a message, as play recorded then would have no pins. The binding notes that the key a first start makes has not begun its ledger yet, so a PC that goes down in between starts again as on its first start, and one that went down just after the ledger began notes it at the next start. A ledger found empty on a PC that already had its key was emptied outside Vaultime. It takes in no session then, so every session it held turns Suspicious, and it goes on under a new key that the old key hands the PC over to, as your other PCs and your cloud server may hold entries of the old key.

## When the credential store is locked

Vaultime reads the key at a start without letting the credential store ask, as nothing should ask for a password before you opened its window. A store that would ask, like a Linux keyring that did not unlock at sign-in or a Mac's keychain after an update, leaves the key waiting. Tracking goes on all the same: the sessions are written as always and the pins they need wait, with the fingerprints this run wrote, until the key reads. Vaultime reads it again quietly every minute and the first time its window comes to the front, so a keyring another program unlocks lets it through.

Settings, This PC says the store is locked. **Unlock** reads the key as you asked, which may let the store ask for its password. Once the key reads, the waiting pins go in, and an event changed meanwhile no longer matches them and turns Suspicious. Until then nothing goes to your other devices, the sync folder or the cloud, and backups of other devices are not merged by themselves, so no other device sees play without its pins. A merge, restore, correction or pairing you start reads the key as you asked first, and a pairing shows no code and takes none until it reads.

A new key that a locked store did not take yet, as on a first start, is held in memory alone. It signs the play of this PC, but nothing goes to your other devices, the sync folder or the cloud, also when you start it, backups of other devices are not merged by themselves, and no pairing or join code shows it to another device, until the store takes it, by itself or with **Unlock**. A start before that makes another key, which no other device saw.

When Unlock does not open the store, as after the keyring was removed or its password forgotten, **Sign with a new key** lets the ledger go on under a new key. The waiting play is signed with it. Nothing that could sign a handover is left, so your other devices ask you once to confirm the new key.

Should Vaultime close before the key read, the next run that reads it signs the sessions recorded meanwhile at the state it finds them. They keep the Local label like any other session, though nothing on the PC tells them from sessions added outside Vaultime while the store was locked. Sessions that began while the key waited name no pin interval, so a crash before it reads keeps their recorded time instead of cutting it. So does a game that was running when the key began to wait after a change to the ledger, as its checkpoints since note that their pins come later. The first checkpoint of such a session once the key read names it, so from then on its checkpoints are pinned every five minutes and a crash counts it at most five minutes past the last pin, as any other session.

## Checking the ledger

Settings, This PC shows the state of the ledger:

In order
: The ledger is unchanged and no session it knows is gone. A single session that no longer matches its pins still turns Suspicious.

Sessions missing
: Sessions in the ledger are gone from the history without a note that you removed them.

Changed
: The ledger itself was changed or emptied outside Vaultime, so the sessions it covered then are marked Suspicious, and they stay so, as Vaultime never signs over an entry it did not sign. The PC goes on under a new key as soon as it notices: the old key hands the PC over to the new one in an entry that names the break, so play recorded since counts as before, merges go on, and your other PCs take the new key without asking. The trust the old ledger gave other PCs keeps counting, each entry checked by its own signature. It stays Changed, so the break stays visible. Should the new key not begin, as while the credential store takes no new key, the key waits as for a [locked store](#when-the-credential-store-is-locked): play goes on, its pins wait for the new key, and Settings says so. A key kept in a file or in memory alone stops only at a drive that refuses writes, and play goes on in the old ledger until it can, while Settings shows the ledger as Changed without the note that it went on under a new key.

## What the checks catch

Unless a change stays within what [Where the checks end](#where-the-checks-end) lists, as a rewrite of the history and the ledger together does, the checks catch:

- A session's times or events edited in the database.
- A session whose log was rebuilt to look consistent.
- Sessions deleted outside Vaultime, but for the newest ones deleted together with the newest ledger entries.
- Changes of the system clock while a game runs, of more than two minutes in all besides a second and 500 millionths of the session's time.
- Time added to the last saved note of a session before a restart, beyond five minutes past what the ledger holds.
- Times below zero or longer than ten years, which only a damaged or made up record holds.
- Sessions that turn up without this PC or a trusted PC having recorded them. A PC this one has never seen is trusted on its first merge or restore.
- Backups that are damaged, hold database parts Vaultime never writes or date a change far in the future. Those are refused before anything is merged or restored. Play of a game or device a backup holds no row for comes in under a stand-in, see [Backups](backups.md#restoring).

## Where the checks end

> [!CAUTION]
> The ledger shows changes. It does not prevent them, and it is no proof for anyone else.

- Someone with your PC can rewrite the history and the ledger together, and nothing will look wrong. On Windows and Linux any program you run can read the key while the credential store is open, as neither store checks who asks. On a Mac the keychain asks you before another program reads it, and anyone who knows your password can allow that. While it holds the key, the store keeps it out of copies of the data folder and out of backups other tools make.
- Sessions recorded while the key waited and signed only after a restart are vouched for as they were found then.
- Removing the newest sessions together with the newest ledger entries leaves a shorter ledger that still checks out.
- A made up backup of a PC this one has never seen can bring in made up play, since such a PC is taken at its word, see [Several PCs](several-pcs.md#which-sessions-count).
- Up to five minutes past the last note the ledger holds can be added to a session that was cut off without anything looking wrong.
- Vaultime only knows what happened while it ran. Play while it was closed is not recorded at all.
- Changes of the system clock of up to two minutes in all while a game runs, besides a second and 500 millionths of the session's time, keep a session Local, so they can move up to that much of its play to another day. A clock set before a game starts or between two sessions is not seen.
- No server checks your history. That is why there is no Verified label.

All of this helps you trust your own records and notice when something went wrong. It is not anti-cheat.

## When the key is lost

If the credential store answers without the key, for example after it was wiped, or the key is gone with its binding, as after a fresh install without the old data folder, Vaultime makes a new key and goes on. A store that does not answer is never taken for one that lost the key, and on Linux only an open keyring tells. The PC's earlier entries still count through `device-keys` when that file survived. Other PCs that merge from this one see a new key and count its sessions only once you confirm the backup comes from this PC, see [Several PCs](several-pcs.md#new-keys).

Vaultime 0.8 moves the key files of earlier versions, `device-key` and `device-key-previous`, into the credential store at its first start, reads each key back, and removes the files at a later start once the store still holds every key. While the store is locked, the PC signs from the files as before. Going back to an older Vaultime afterwards gives the PC a new key, which your other PCs ask you once to confirm, see [Several PCs](several-pcs.md#new-keys). Back on this version, the PC goes on with the key the older one made, moves it into the store and keeps the key before it among its earlier ones.

A fresh install that restores the PC's last backup before anything else continues as that PC and takes over the keys the backup names for it, see [Several PCs](several-pcs.md#setting-a-pc-up-again).

A backup made in Vaultime never carries the key, on purpose.

## A copied data folder

A data folder copied to another machine carries the mark of the machine it came from, and so does a copy of a whole home folder or profile that brought the credential store along. Vaultime starts such a copy as a new PC that holds the old PC's play as that PC's:

1. It saves the copied database as a backup, `vaultime-copied-` followed by the time, in the `backups` folder of the data folder.
2. It sets the old PC's `device-keys` and pairings aside with `.copied` added, as they belong to that install, and removes the key files an earlier Vaultime or a machine without a credential store left, so no copy signs with the old PC's key.
3. It gives the PC a new id and a new key.
4. It restores that backup with the takeover off, as for a backup of another PC. The old PC's games and sessions come in as that PC's, its trust comes along, and this PC tracks none of its games.

Its ledger begins by naming the PC it was copied from and where that PC's ledger stood, in place of a handover, which only the old key in the other machine's store could sign. Settings, This PC says which PC's data folder it started from. Nothing records before the restore went through, and a start that went down in between goes on where it stopped. When the restore keeps failing, the start's message names the backup. Move it out of its folder, and Vaultime starts without that play, which Settings, Other PCs can merge later.

While the new PC holds nothing of yours of its own, no play it recorded and no change you made to its library, Settings, This PC offers **Continue as** with the old PC's name. It restores the saved backup with the switch that this PC is the old one set up again, as a fresh install that restores that PC's backup first does, see [Several PCs](several-pcs.md#setting-a-pc-up-again). That suits a move to a new computer by copying the folder, and a machine whose id changed, as after a Linux reinstall that kept the home folder.

A copy made by an earlier Vaultime, which marked no folder, still carries the key file. Started on another machine, it moves that key into the store as the PC it was copied from, and both copies then back up as that PC, see [Backups](backups.md#sync-folder).

Vaultime writes the binding and its key files whole next to the old ones, waits until they are on the disk and only then moves them in place, and waits again until the move is on the disk, so a power cut leaves either the old file or the new one.
