# Several PCs

Play on more than one PC and bring it together in one history. Each PC keeps recording its own sessions, and a merge copies the sessions of another PC from one of its backups.

## Merge another PC

1. On the other PC, pick **Save a backup** under Settings, Local backups, and bring the backup folder over, on a USB stick or through a folder that syncs.
2. On this PC, go to Settings, Other PCs and pick **Merge a backup of another PC**.
3. Pick the backup folder with **Pick a folder**, or a backup file, as a phone saves one, with **Pick a file**. A phone picks a backup file. Vaultime shows what would come in before anything changes: new sessions, sessions that grew since the last merge, sessions that fail their check and the games that come along.
4. Decide for each game whether it counts as the same game as one on this PC.
5. Pick **Merge**.

Vaultime saves a backup of this PC before each merge, so restoring that backup undoes it, though this PC still knows how far the other PC's ledger went, so an older copy of it stays out. These backups stay in the `backups` folder inside the data folder, also when the automatic backups go to a folder you picked, so a drive that is away never holds up a merge. They are named `vaultime-safety`, and the newest three are kept apart from the seven daily ones, so merges never push those out. Merge again later and only what is new comes in. Notes and statuses come with every merge, and the one set last wins on every device: one you set after another device's came in counts as later, whatever the clocks of the two devices say. Sessions you removed here never come back, and neither does play removed on the other PC: a backup older than one of that PC merged here before, whichever way each came, never comes in, and the dialog says what to do. This PC notes how far each PC's ledger went in the same step that brings its play. Should that note not read, as after a change to the database outside Vaultime, merges of that PC stop and say so, or merges of every PC when none of it reads, and restoring a backup of this PC made before the change brings the note back. A restore keeps this true for the library it brings: what its backup had merged of each PC counts as merged, so play of another PC that it lacks comes in once with that PC's next merge, while a copy older than one this PC saw before stays out. A first merge of a PC whose backup holds no finished play yet brings nothing, but it records that you trust that PC, so its newer backups come in by themselves.

> [!NOTE]
> A merge is not a sync. The other PC never changes. A backup you pick merges only when you start it, and from a sync folder or the cloud only the first merge of a PC waits for you, none of a device this PC trusts already, like one it paired with or a phone that joined by its code.

### From a sync folder

With the same [sync folder](backups.md#sync-folder) on both PCs, Settings, Sync folder lists the newest backup of each PC in it. Pick **Merge** and the same dialog shows what would come in. After that first merge, newer backups of that PC come in by themselves within the hour, each time you open the window or come back to it, and right after a restore, under the same rules as from the cloud. While a merge preview shows a backup of a PC, from the sync folder, the cloud or a paired device, that backup does not come in by itself. Closing the preview lets go of the copy it read, and when Vaultime cannot remove that copy, as when another program holds a file in it, it says so and removes it at the next start, while merges by themselves go on.

### From the cloud

With cloud backup on both PCs, Settings, Other PCs lists the newest cloud backup of each of your other PCs, with its name. Pick **Merge** and the same dialog shows what would come in. After that first merge, newer backups of that PC come in by themselves within the hour, each time you open the window or come back to it, and right after a restore:

- A game that is new here counts as one of yours only when it comes from the same launcher with the same launcher id. Otherwise it stays on its own, and you can link it on its game page, unless it is a phone game of an app another device brought already, see [Games from another PC](#games-from-another-pc).
- A backup that brings a key this PC does not trust, or sessions that fail their check, waits for you. The row says why, and **Merge** opens the dialog. It is tried again by itself once that may let it in: one with a new key once this PC trusts another key, as after you confirmed one or paired, one with sessions that fail their check also once another merge took play in.
- A backup that does not come in, like one still syncing or one from a Vaultime this PC cannot read, says so on its row, and **Merge** shows why. Vaultime tries again at the next check when it was still syncing, the server could not be reached, the download was cut short or this PC was busy. One refused for what it holds, like one from a Vaultime this PC cannot read, waits for a newer backup.
- A backup older than one the cloud gave here before never comes in either, so a server cannot pass an old copy off as the newest one.
- Which backup is newer goes by the backup itself and how far its ledger goes, never by the clock of the device that made it, so a device whose clock was set ahead for a while still comes in, and so does a backup that only changed notes or statuses.

Each device uploads its own backup when something changed, a PC at most once a day, and the server always keeps the newest backup of every device, so the others can merge it.

## Which sessions count

Sessions come over exactly as the other PC recorded them, byte for byte. This PC's ledger then vouches only for those that pass their check with the keys it trusts for the PC that recorded them. A session that fails comes in Suspicious and stays visible, so nothing is laundered by a merge.

- The first time Vaultime sees a PC, it takes that PC at its word, since it cannot know it yet. Its keys are trusted from then on. From the cloud it counts only the keys that PC registered with the cloud server, which keeps every key a PC registered up to its limits: 64 keys per PC and the keys of 500 PCs per account. Past 500 PCs the server forgets every key of the PC without a backup there that registered its newest key longest ago. Past 64 keys of a PC it forgets that PC's oldest keys, never one that signed a backup it keeps or one the PC registers at that moment. Any other key, a forgotten one too, needs you to confirm it, as described under New keys.
- A PC whose sessions came only through other PCs so far is taken at its word the same way on its first merge from the cloud, for the keys it registered there. From a backup you pick or the sync folder, Vaultime has nothing to check its key against, so you confirm it.
- A PC this one trusts also vouches for the sessions it took in from PCs this one has no keys for.
- A session that came through another device from a PC this one trusts counts only with that PC's own pins. A merge takes in the ledgers a backup holds of devices this PC trusts, byte for byte and never signed again, so each device's backups carry the ledgers of the play they pass on, and such a session comes in at once when that PC's own ledger in the backup vouches for it, under the keys this PC trusts for it or a key one of them handed over to. One whose ledger entries do not check makes the merge wait for you, as a session that fails its check does.
- A backup of an older version carries no ledgers of other devices. A merge that runs by itself leaves a session that came through it out for up to two days from when it ended or this PC first saw it, whichever was first, so the rest comes in, and that PC's own backup brings it vouched. A clock of that PC that runs ahead cannot stretch the wait, and the backup is looked at again once a session stops waiting. One that waited longer makes the merge wait for you.
- Two sessions of the same device and game with the same start and end are the same play written twice, and so are two read from a phone's usage history for the same app on the same phone that ran at the same time of that phone. Each session a phone reads notes when it ran by the time since the phone started, which no set of its clock moves, and two such sessions are copies where they overlap on it by more than a minute, or by more than half the shorter one for short play. A phone writes such a copy when it reads its history again after it restored an older backup of its own, and so does Vaultime set up again on the same phone, whose sessions name the same id of that phone as those of the install before. The sessions a phone wrote of one play as its clock was set while it ran follow one another on that time, and so do separate plays a set made show at the same hours, so none of them are copies. A session of an older version takes that time from when it was read, and one whose time since the start the phone could not tell, as for play before a restart its clock notes do not reach, compares by the times the clocks showed. A copy spans the play the phone read, so trimming it later changes nothing of it as a copy. A merge takes in every copy, and its dialog counts the copies of play here apart from the sessions that are not here yet. Where copies of one play meet, each moment counts in one of them: first one that passes its check, then one that only waits for you to confirm the key it came with, then one that fails its check, then one you corrected, the one corrected last first, then one that ended, then the longer one. The others leave that time to it, and a copy that the ones above it cover, but for less than a minute, or half of it for short play, counts nothing. So the play counts once, the same on every device that holds the same copies and trusts the same keys, whatever order they came in, and a copy that fails its check never cuts or ends a sound one, nor outranks one that only waits for your word. When a check changes, as when another program changed a ledger, Vaultime works out which copy counts again the next time it starts or notices that change. The journal shows such play once: a copy that counts nothing that week has no line of its own, and the line of the copy that holds its time says where else it was read. A session a phone held open counts up to where it was read, and ranks below an ended copy or a longer one held open. A longer copy of a session comes in like any newer version of it, and the time it shares with another copy counts once. Sessions of a PC that only overlap, as after its clock was set back, stay two.
- Only this PC's own keys count for its own sessions. A backup of this PC cannot be merged, and when you restore one, its keys vouch for nothing.

## New keys

When a PC signs with a new key, for example after its key file was lost, its new sessions do not count right away. The merge dialog asks you to confirm with **This backup comes from my** and the PC's name. Once you confirm, the sessions that came in Suspicious because of that key pass as well. When the backup brings nothing new, **Merge** still records that you trust the key, so the PC's next backups come in by themselves. A backup of the new key counts as newer than the ones of the old key merged before, also when this PC came to trust the new key through a pairing, while an old copy from before the new key stays older.

Only confirm when you know the backup really comes from that PC.

A restore gives a PC a new key as well, but there its old key hands over to the new one. PCs that trusted the old key take the new one without asking once they merge that PC's own backup. Its new sessions that reach a PC only through another PC's backup wait for a confirmation until then.

## Running sessions

A session that was still running on the other PC when its backup was made does not come in with a merge. It waits for a later backup, once it has ended there.

A phone's session is different. The phone writes play as soon as it reads it and keeps the session open while the game could still come back, until ten minutes passed without it. Such a session comes in with the merge up to where the phone read it, counts in the journal and the stats up to then, and never shows in the live bar or the tray. Only the phone ends it, and the next merge of the phone's backup brings the rest and the end. A phone that can no longer go on with such a session, as after a restore of an older backup or on Vaultime set up again, leaves it open for good and writes the play after it as a session of its own. The phone's ledger, in its own backup or passed on in another device's, tells a merge which sessions a restore left open there, so every device that trusts the phone shows them as left open. Where a longer copy of the open session that another device kept meets that later session, the time they share counts once, in the one that ranks higher.

Restoring a backup another PC made while a game ran there leaves that session open, exactly as that PC recorded it. Only the PC that recorded a session may close it, so it is never closed here as Recovered. It counts up to its last saved time, says it was still running on that PC, and never shows in the live bar or the tray. The next merge of that PC brings its real end.

## Setting a PC up again

When you set a PC up again, Vaultime makes a new key for it. If the first thing you do on the new install is restore that PC's last backup, the new install continues as that PC. The restore asks first with a switch that is on by default. A local restore names that PC, like "This is Desktop, set up again", and a cloud restore asks whether this PC is the one that made the backup, set up again.

Turn the switch off when this PC is not that PC, for example when you restore your desktop's backup on a new laptop just to look at its history. This PC then keeps its own id and keys, and the backup's sessions come in as the other PC's, the same as on a PC with history of its own. To set up a second PC for good, [merge](#merge-another-pc) the other PC's backup under Settings, Other PCs instead.

With the switch on:

- Its sessions are this PC's own again, and the keys the backup names for that PC count as this PC's own beside the new key.
- The ledger notes the takeover with the keys it took over, so it shows and can be checked. The PC's id and the list of its keys next to the database change only once the restored history is in place, so a PC that goes down before starts again as it was, and one that goes down after finishes the takeover from that note at its next start.
- Sessions the PC played after that backup, which another PC took in, come back as this PC's own with the next merge of that PC, as long as that PC checked them only with keys this PC counts as its own, the old ones or the new one.

Only a fresh install takes over: one without sessions, merges or restores of its own. It never continues as a phone, which goes on reading its play under its own id, so a phone's backup comes in as another device's. A PC with history of its own restores another PC's backup as described under [Backups](backups.md#restoring). Tracking goes on as that PC right after the restore, without a restart. A data folder copied to another machine is not the PC set up again: it starts as a new PC with the old one's play as that PC's, and until it holds something of yours of its own, **Continue as** under Settings, This PC makes it continue as the old PC, see [The ledger](ledger.md#a-copied-data-folder).

> [!CAUTION]
> Taking over trusts the backup the way a new PC trusts any PC it has never seen. The same goes for the first merge after it: a PC this one has never seen is taken at its word, also for the sessions it says it took in from this PC. A made up backup can therefore bring in made up play that reads as this PC's own, just as it could bring in made up play of a new PC on any install.

If that backup was made while a game ran, the game ran on there after the backup. So the session stays open here, counted up to its last saved time and shown as still running on that PC when its backup was made, and the next merge of another PC that took in its end brings the end it had. It never runs on this PC, and its time grows only with that end.

## Games from another PC

A game that comes along with a merge is never tracked on this PC. You can let it count as the same game as one you have here, and Vaultime then shows the two as one game in the journal, the stats and on the game's page.

Links you make between games of your PCs travel with every merge, so every device shows a linked game once, whatever order the backups of your devices come in: a third PC that merges the laptop before the desktop shows the desktop's game linked on the laptop as one game too. **Unlink** on any device travels the same way and keeps the two apart on every device, also when a later backup of a device that still had the link comes in, until you link them again anywhere. On a PC whose own game takes part, its own game stays the one the other counts as.

On a phone, a game you pick that another phone recorded already, as the same Android app, counts as one game with it by itself, under the title and cover of the game you picked. A game of another device that only shares the title, or a PC game, stays on its own. Restoring the backup of a device that counted your phone's game as one of its own keeps the two one game, now under your phone's. Games of that app that come later from other phones count as yours too. **Unlink** on the game's page keeps the two apart, and picking the app again does not link them anew.

The games of one Android app from several phones count as one game on every device, a PC included. A merge lets such a game that is new here count as the game the app shows as here: your phone's own game of it, else the one added first on any phone, here already or in the same backup. So the app shows as the same game on every device without a game of its own for it, whichever backup brought its games and in whatever order. When the first one comes in later, or a link made by an earlier version or a restore points elsewhere, the game that showed the app counts as it from then on, with the games that counted as that one, and the app keeps the title, cover, favorite and hidden state it had here. One you unlinked stays apart. The merge dialog says **Same Android app as** that game. Games of PCs never link this way, not even with the same launcher id.

Play you added by hand counts only around active play of the same game that another device recorded at the same time, so once you link the games, play you added here before its record came in counts as that device recorded it. Another game played at the same time counts as well, as both can be real. A game left running idle there sets nothing aside. Both sessions stay, and the time set aside comes back should the other device's session go. The merge names the sessions you added by hand that overlap what comes in.

## Corrections

Only the PC that recorded a session can correct it. Correct it there, then merge again, and the correction comes along. Where the journal shows phone play on the line of another device's copy and this device read a copy of all of it too, **Correct the time** on that line corrects the copy of this device, which then counts first unless a copy beside it does better on its check. A launcher [steps aside](counting.md#launchers-that-step-aside) only for games on its own PC.

## What is refused

- A backup of this PC itself.
- A backup of a PC without a ledger, or whose ledger of the key it signs with now was changed. Started again, Vaultime on that PC goes on under a new key, and its next backup merges. Sessions vouched for only by an older ledger of it that was changed come in Suspicious.
- A backup that is damaged, holds database parts Vaultime never writes or reads differently from one moment to the next.
