# Trust labels

Every session carries a label that tells how much its record can be trusted. A label that is not Local always comes with the reason.

## The labels

Local
: Recorded normally on this PC, with no sign of a change since. A phone's sessions are Local too. They are written from Android's usage history after the fact, so the clock checks of a PC do not apply to them. A phone session that goes on after its clock was set stays Local, as Android keeps the lengths right, and its line says how far the clock was set. One whose times Vaultime could only guess, as after it was force stopped, says that too. A session recorded while the PC's credential store was locked stays Local while its pins wait for the [key](ledger.md#when-the-credential-store-is-locked), and once they are in. One whose run closed before the key read is signed after a restart, at the state found then.

Suspicious
: Something about the record does not add up: the system clock was changed by more than two minutes in all while the game ran, besides a second and 500 millionths of the session's time, Vaultime's own clocks disagreed, or the record was changed outside Vaultime. The session keeps its time, but the label stays.

Recovered
: Vaultime stopped while the game ran without closing its session, for example after a crash or a power cut, and closed the session on the next start. It keeps the time up to Vaultime's last note, at most 30 seconds before the crash. Only five minutes past the last note the [ledger](ledger.md) holds count, so a session whose notes run further is Suspicious instead. A session another PC was still running when its backup was made is never closed here, see [Several PCs](several-pcs.md#running-sessions).

Edited
: Tracked, then corrected by you. The old times and your reason stay in the session's log.

Manual
: Added by you for play Vaultime did not see, like a session on another PC. It counts as active time unless recorded play of the game covers it, see [Add play Vaultime did not see](journal-and-stats.md#add-play-vaultime-did-not-see).

Once its window opens after a start, Vaultime checks the record of each session again, several at a time, as it keeps no checks from one start to the next. Until a session's record is checked its label says **Checking**, never Local, while one already marked Suspicious says so right away. With years of play this takes a second or two, and the pages do not wait for it.

There is no Verified label. Vaultime saves it for a check done by a server, and no such check exists yet. Nothing on your own PC can prove that a record is genuine, so Vaultime does not claim it.

## What makes a session Suspicious

- The system clock was set back or ahead while the game ran, by more than two minutes in all besides a second and 500 millionths of the session's time, also while the PC slept. Smaller changes, as when Windows sets the clock right by a few seconds, are noted in the session's log and keep it Local, see [When the clock changes](counting.md#when-the-clock-changes).
- Vaultime's steady clock ran ahead of the clock that keeps running through sleep, which counts all the time it counts.
- The changes of the clock the session's log notes do not add up, or passed two minutes in all without the label.
- The session's log or its totals were changed outside Vaultime, so they no longer match.
- The session names another game or another PC than when it started.
- Something was added to the session after it ended, other than a correction.
- A correction would have added time or moved the end past the times the session's clock showed while it ran, does not start from the times and the end the session had, or its end does not read, so it cannot show that it took time out only.
- The PC's [ledger](ledger.md) does not know the session, holds a different record of it, or was changed outside Vaultime.
- The session's time runs more than five minutes past the last note the ledger holds, as when the last note was raised before a restart.
- The session holds a time below zero or longer than ten years.
- The session came from [another PC](several-pcs.md) and did not pass its check with the keys this PC trusts for that PC.

Sessions an older Vaultime marked Suspicious for a change of the clock keep the label, as Vaultime never changes the history. Their line in the journal and the game's event log say how far the clock moved, worked out from the session's notes, and when that is two minutes or less, that Vaultime now notes such a change and keeps a session Local.

A suspicious session stays Suspicious when you correct it, so a correction can never hide a flag. Clock changes from time zones and daylight saving time do not count, as Vaultime keeps its times in UTC.

## Where labels show

- **The journal** shows the label next to each session and the reason under it.
- **The library** marks a game when one of its sessions from the last 30 days is Suspicious or Recovered.
- **A game's page** counts all of its Suspicious and Recovered sessions, and its event log shows when and why a session was flagged, and each change of the system clock a session noted, with its size.

## What the labels can and cannot do

The labels show changes. They cannot prevent them. Someone with access to your PC can rewrite both the history and the ledger, and a clever enough edit leaves no trace. Treat the labels as hints about your own records, not as proof for anyone else. [The ledger and integrity](ledger.md) explains how the checks work and where they end.
