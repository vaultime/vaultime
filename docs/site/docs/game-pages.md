# Game pages and artwork

Every game has a page in the colors of its cover, with its history, its totals and the settings that decide how it is tracked.

![A game page with its history, recent sessions and totals](../../../assets/screenshots/game.webp "A game page takes its tint from the cover.")

## History

**History** charts the game's active and idle time over the last **30 days**, **12 months** or all **Years**. Each day, month or year has a faint slot, also one without play, and the one you point at, or move to with the arrow keys, lights up from top to bottom beside a card with its time. The 30 days name each Monday under its own column, as many as fit, and today at the end, and clicking or tapping a day with play opens that day in the journal, as Enter does. **Every day** shows a calendar of the year for this game alone, and clicking a day opens that day in the journal.

## Sessions and the event log

**Recent sessions** lists the game's latest sessions with their labels and the time each counts, as the journal shows them. A copy of phone play that counts nothing has no line of its own: the line of the copy that holds its time, or of the correction that took out all its time, says where else it was read and shows the notes you left on such copies of the game, so the list holds as many lines that count as the totals count sessions. Point at one to add a note or correct it, use **Add a session** for play Vaultime did not see, and **Start a timer** to time play away from the PC as it happens.

The **Event log** below lists the events in the records of the game's sessions that say something: when tracking started, sleep left out, flags with their reason, the end, corrections and sessions added by hand. The times saved along the way stay out, and only the newest 12 entries show. It is the place to look when a number seems off.

## Totals

The totals show the game's runtime, active and idle time, the number of sessions and how many were Suspicious or Recovered, and the longest session and when you first played it where its marks do not show them. A session counts only where it adds time, so a copy of phone play whose time counts in another copy is none, and the longest session is the settled one that counts the most time: one still running, here or on another device, or held open by a phone may still grow and waits until it ends, and a Suspicious one is left out as its length is in doubt. So is one left running, as overnight: a session of at least 30 minutes that was idle for three fifths of its time or more. With playtime imported from Steam, **Before Vaultime** shows that part on its own.

## Marks

**Marks**, under the history, lines up the game's marks on one line, the oldest first, each with a seal and its day, and its next hour mark at the end with the time still to go. Click a mark to open its day in the journal. Where they do not all fit, the line opens at its newest end and scrolls.

- **First played**, the day of the game's first session, for a game without playtime from before Vaultime.
- **Hours**: ten, twenty-five, fifty, a hundred, two hundred fifty, five hundred and a thousand hours, then every thousand, on the day the game's time passed each one, so a mark passed after midnight takes the next day. Marks passed in playtime from before Vaultime say so.
- **Longest session**, the game's longest session yet, as the journal notes it, only the one that stands.
- **Back after** a break of two months or more, counted from where the game's play before it ended. The moment Steam last saw it played counts as play too, for the sessions after it, as play on a device without Vaultime, such as a Steam Deck, unless a session Vaultime tracked of the game began within half an hour after it or ran across it: Steam notes that moment when it starts a game, so then it is the launch of that session.
- **Finished**, each time you set the game to Finished, with the time it had counted by then. A Finished you change again before you play the game again was taken back and leaves no mark.

Vaultime works the marks out each time from the sessions as the totals count them, so a correction, a merge or a linked install moves a mark with the time it stands on.

## Status

The heart next to the status makes the game one of your [favorites](library.md#favorites). **Set a status** marks a game as Backlog, Playing, On hold, Finished or Dropped. On hold is for a game you set aside to come back to. The status shows in the journal on the day you set it, and the library can filter and group by it. A second install that counts as the game keeps the status it had, but the game shows its own until you unlink the install.

## Cover art

### Where covers come from

Steam games get Steam's own cover from its library cache. For other games Vaultime looks through the install folder and the program's folder, three levels deep, and prefers files named like a cover, capsule, poster or banner over logos and screenshots. **Scan folder** looks again. Images it no longer finds go once it finds another, so a scan that finds nothing, as for a game whose folder moved or a phone's game, keeps the cover.

The **Cover** section groups images into **Added by you** and **Found on this PC**. Click one to make it the cover.

### Your own images

**Add image** takes a picture in PNG, JPEG, WebP, GIF, BMP, ICO, TIFF, TGA, QOI, the PNM family or SVG of up to 64 MB, on a phone through Android's picker, so a phone's game can have a cover besides its app icon. On a phone the picker also offers photos in HEIC, HEIF and AVIF, which many phone cameras save, and Android turns them into PNG for Vaultime, at most 2560 pixels on the longest side. AVIF needs Android 12 or later. You then frame it:

- Drag the image, use the mouse wheel or the slider to zoom.
- **Fill** covers the whole frame, **Fit whole image** shows all of it.
- Space next to a photo fills with a blurred, dimmed copy of it. A logo with a see-through background gets a plain backdrop in a fitting shade.
- **Use as cover** saves it. **Adjust** frames the current cover again later.

Vaultime keeps a copy of each image, so the original file can move or go away.

### Deleting images

The cross on an image deletes it after you confirm. The file it came from is never touched, so **Scan folder** finds an image Vaultime found there again.

### Colors from the cover

The page takes its tint from the cover, and so does the game's mark in the journal. Its art also fills the window behind the panels while the page is open, unless Settings, Appearance shows a picture or no background.

## One game, two installs

A game you own in two launchers, say through Steam and GOG or in the Xbox app and on Steam, can count as one game. On the page of the copy you want to fold in, pick a game under **Counts as**. From then on:

- Both installs stay tracked, each with its own program.
- The library, journal, stats, live bar and tray show one game with one history, under the title, cover and colors of the game it counts as.
- Its page names every launcher in the line above the title and lists the installs under **Also counts**, each with its program, a way to edit it and **Unlink**.
- Each session says which install recorded it, for example *Played through GOG.*
- Two installs running at the same time count once in the stats.

Linking changes nothing in the record of any session, so **Unlink** brings the install back as a game of its own with its own sessions, at any time. Deleting a game also deletes the installs on this PC that count as it, so unlink first to keep one. Games of other PCs that count as it stay, with their sessions, and show as games of their own. When you [merge another PC](several-pcs.md), its linked installs come along as one game too.

## Tracking

The **Tracking** section shows the program Vaultime watches and how the game is recognized, by its full path or by any game program in its install folder. It also holds:

Count only when no other game runs
: For launchers and game clients. Its time beside another game is set aside, see [How playtime is counted](counting.md#launchers-that-step-aside).

Edit
: Changes the title, the program and the install folder, for example after a game moved to another drive. On a phone, whose games are apps, it changes the title.

Hide
: Leaves the game out of the library while it is still tracked. See [Home and the library](library.md#hide-a-game).

Delete
: Removes the game, its other installs on this PC and all of their sessions from this PC. Games of other PCs linked to it stay with their play. Backups made earlier keep what goes, and the ledger notes the removal. Check *It is not a game* to make sure its program is never suggested or tracked again.
