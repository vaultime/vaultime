# How playtime is counted

Every five seconds Vaultime looks at which of your games run, whether one of them is in front and whether you are at your PC. From that it keeps three kinds of time apart. Only programs of your own login count, so a game another account left running on the same PC is never yours.

## Three kinds of time

::: times

Runtime is always active and idle time together. Each session in the journal and each game's totals show all three.

## When you count as away

You count as away after 5 minutes without keyboard, mouse or controller input. Change it under Settings, Tracking, **Count as idle after**. The buttons step by a minute, and you can type any value from 5 seconds up to a day.

Vaultime only asks the system when your last input happened. It does not record what you typed or clicked.

Two checks may lie further apart than that and one check more, as when Vaultime waited for a long merge. Only the idle time after the inputs Vaultime saw counts as active then, as the system tells only when the latest one happened, and the rest of the stretch counts as idle. When the latest answer cannot show that you were away, as one that failed or one that sees only some windows, the whole stretch counts as at a regular check.

When the system fails to answer, Vaultime goes by its last answer for as long as that still shows input within the idle time, and by the game's own activity after that, as where the system tells no input at all. An answer from before the PC slept no longer counts after it, and where the system leaves the sleep out of the time since your last input, Vaultime adds it back. The log notes when the answers stop and when they come back.

### Controllers

Controller input counts like the keyboard and mouse.

- **Windows.** Xbox controllers through XInput, read four times a second, and other gamepads, joysticks and wheels as they describe themselves to Windows. PlayStation, Steam and Switch controllers count while Steam Input runs them, too.
- **Linux.** Every device the system reports as a gamepad or joystick. Vaultime opens only those, never a keyboard or mouse.

A stick or trigger has to move past a small dead zone, and the motion sensors of PlayStation, Steam and Switch controllers do not count, so a resting controller does not keep you active. If a controller is not seen, see [Troubleshooting](troubleshooting.md#controller-play-counts-as-idle).

## Games in the background

A game turns idle 15 seconds after it leaves the front, so a quick look at another window does not cost you active time. If you play in a window next to other things, switch on **Count background games as active** under Settings, Tracking.

## Sleep and pauses

Time while your PC sleeps is never counted. When the clock that keeps running through sleep jumps ahead of the one that does not, or more than a minute passed between two checks that Vaultime did not spend waiting for its database, as in a standby that no clock tells, also one that came while it waited, that stretch is left out and the session's log says so. A check that came late because Vaultime waited for its database, as during a long merge, counts the whole time since the last one. On a system without a clock that keeps running through sleep, any stretch of more than a minute between two checks is left out instead. Input that the first check after a sleep finds, and the game's activity it measures, may have come before the sleep, so they count as from before it.

When a game is gone at a check that came more than a minute after the last one, its session ends at that last check, as the game may have closed any time in between.

## When the clock changes

Vaultime measures play with a clock that setting the system clock does not move, so a change of the clock, by hand or by a time service, never adds or takes away time. A change while a game runs is noted in the session's log with its size, also one while the PC slept, and so are small changes once they add up past a second and 500 millionths of the session's time. A time service that sets the clock right within 15 minutes after the PC wakes counts as the drift of that sleep, up to a second and 500 millionths of how long it slept, as the system clock keeps time during sleep with a less exact clock, and one that takes back what the clock showed past the sleep moves nothing. A sleep that begins within those 15 minutes counts with the one before, so a time service after both sets the clock right for both. The session stays Local while its changes move its clock by two minutes or less in all, as when Windows sets the clock right by a few seconds. A larger change marks it [Suspicious](trust-labels.md#what-makes-a-session-suspicious), and so does Vaultime's steady clock running ahead of the clock that keeps running through sleep, which counts all the time it counts. A change before a game starts or between two sessions is not seen, as no session runs to note it.

Play counts on the day the clock showed. Play before a change stays where the clock put it, and play after it goes on from where the changed clock stands. So a clock set ahead leaves the stretch it skipped empty, and after a clock set back, a stretch the clock showed twice holds the play of both times, each counted once. What compares the play of two sessions of one PC goes by when it happened, not by the clock alone, as each session notes how long after the PC started it began: a game that counts only when no other game runs steps aside only where another game ran at the same time, also play past that session's end, and two copies of one game, or two games side by side, share only the time they ran together. Where the clock showed a time twice, each session lines up with the time it really ran in. Sessions on either side of a restart of the PC never ran together, also where the clock shows their times overlap. A session you added by hand counts at the later of the times your PC's sessions show for it, and where two starts of the PC show it, in one of them. Sessions of another PC or a phone, those of older versions, and sessions you added for a time that no session of your PC covers, or only sessions of older versions, go by the clock. Cutting a session short at a time the clock showed twice asks which time you stopped, and a time it showed only before a step back, also one past the end, cuts there.

## When a session ends

A session ends once the game is missing at two checks in a row, so a game that restarts itself, after an update for example, stays one session when it is back before the second check after it closed, within five to ten seconds. The session's time counts up to the last check that saw the game. It ends as long after that check as really passed by a clock that a change of the system clock does not move, so a change in those last seconds does not move its end.

## How a game is recognized

Vaultime knows a game by the full path of its program. Games from launchers that give every game a folder of its own (Steam, Epic, GOG, Heroic, Battle.net, Riot, HoYoPlay, Ubisoft Connect, EA, Rockstar, the Xbox app, Amazon Games, itch.io and the Wargaming Game Center) also count when any game program in their install folder runs, since these launchers often start a game in several steps. A game's page says which of the two applies. The whole of a drive or share never counts as an install folder, nor does a drive mounted at a folder. Vaultime goes by the file name alone only when the system hides the full path, when the path leads nowhere Vaultime can see, as for a game in a container, or when the game runs through Wine.

Ignored programs never count, and games that came from [another PC](several-pcs.md) are never tracked here.

## Several games at once

Each game that runs gets a session of its own. Time played counts clock time once, so two games side by side for an hour add one hour to the day: in the journal's day and week totals, the hours played on the stats page, the last seven days on Home and in the tray, and today's time in the live bar and the tray. Each game's own totals still count all of its time.

### One game, two installs

A game installed twice, like through Steam and GOG, can count as one game. Both installs keep their own sessions, and when both run at the same time, or the game runs on two PCs at once, that time counts once in every total, to the minute: the library, the game's page, the journal and the stats. A game can only be played once at a time, so a stretch you played one install while the other sat idle counts as active. Where the clock of the phone or PC that played a game was set back while it ran, some minutes show twice and count twice, as it played them both times, and a copy of the game running beside it on another device or install shares that time.

### Launchers that step aside

Some launchers and game clients stay open while you play the game they started, like the League of Legends client. Switch on **Count only when no other game runs** on the game's page. Its time beside another game is then set aside: it stays in the session's record but counts nowhere, and switching it off brings it back. The game's page suggests the switch when other games often started while it was open.

## Midnight

Time counts on the day it happened. A session from 23:00 to 02:00 counts one hour on the first day and two on the next, in the stats, the journal's day totals, the library and the live bar. It counts where it happened on the clock, from the session's own notes: a session from 23:00 to 02:00 that slept from 23:30 to 01:30 counts half an hour on each day, not an even share of its span. When the clock was set while a game ran, each part of its play counts on the day the clock showed then, see [When the clock changes](#when-the-clock-changes). Days played and streaks count every day with time on it. The journal lists the session under the day it started and shows it as one session that runs on, see [Past midnight](journal-and-stats.md#past-midnight).

## Checkpoints and crashes

While a game runs, Vaultime notes its time whenever it switches between active and idle, and at least every 30 seconds. If Vaultime or the PC goes down while a game runs, the session is closed on the next start and labeled [Recovered](trust-labels.md), unless it was Suspicious, which it stays. It keeps its time up to the last note, so at most 30 seconds are lost.

## On a phone

A phone sees no game run. Each time Vaultime comes to the front, it reads from Android's usage history how long each of your games was in front and writes those sessions after the fact. While it is closed, it also reads about every hour once new play came, see [Android](platforms.md#android).

- A game counts from when one of its screens comes to the front until none of them is there, the screen turns off or the phone shuts down. A game that crashes stops counting when Android closes its screen. In split screen it keeps counting while another app shows beside it.
- Play goes into your journal and stats as soon as Vaultime reads it, up to that moment. Coming back to the game within ten minutes continues the same session, so the session stays open until ten minutes passed without the game, and the next read after that ends it, by itself while Vaultime stays open. Until then the journal shows it up to where it was read, Home leads with that game, and the bar at the foot of the window shows how long you played it and until when its session stays open. Your other devices take the open session in with the phone's next sync or backup and add the rest once the phone ended it, see [Several PCs](several-pcs.md#running-sessions).
- On a Chromebook, and in Android's desktop windows, a game window left open beside other windows keeps counting the same way, until you close or minimize it or the screen turns off.
- Android keeps its usage history for about ten days, so a new install brings in the play of those days only, and so does a game you pick later. Vaultime copies the history of your games in the background, about every hour while it is closed and the phone is online, and once a day in any case, so play stays when Vaultime is not opened for longer than that. The copy starts once you opened Vaultime after installing it. Force stopping Vaultime stops it until you open Vaultime again, and so does Android's hibernation of apps not used for a few months. From Android 12 on, while Android says it may pause Vaultime that way, Home says so with **Open settings**, which leads to the switch that turns pausing off for Vaultime, called Pause app activity if unused on most phones. Some phones never pause apps and show no such switch, so **Hide** takes the line away for good.
- Android moves the times in its whole usage history when you set the phone's clock. Vaultime follows that, also across a restart, as the phone notes each of its starts and each time you set the clock, also while Vaultime is closed. So setting the clock ahead for a time skip in a game and back again writes no play twice, and play counts at the time the clock showed while it ran, whenever Vaultime reads it: play during the skip on the day you skipped to, play before and after it on the day you played. Setting the clock while you play ends the session there, and the play after it goes on in a new session, whose line in the journal says how far the clock was set, so no session reaches over a set. The same goes for a phone that sets its own clock by more than two seconds, as automatic time does when the clock ran fast or slow. Each session notes when it ran by the time since the phone started, which no set of the clock moves, where the phone's notes of its starts reach that play, so play Vaultime reads again, after a restore or set up anew on the phone, counts once wherever the clock showed it. Play of an earlier start than those notes reach, as Vaultime set up anew has none of the starts before it, keeps the times Android lists. A Vaultime that was force stopped hears nothing until you open it again, so play from that time may keep the times Android lists too, and Home names the days such play may show twice, see [Troubleshooting](troubleshooting.md#home-says-play-may-show-twice). Changing the time zone moves nothing.

While Vaultime may not read that history, Home says so with **Allow usage access**. Android 15 and later hold the access back for an app installed from a file, so once you went there Home also offers **Open App info**, see [Android denies Vaultime usage access](troubleshooting.md#android-denies-vaultime-usage-access).

## Playtime from before Vaultime

Settings, Earlier playtime, **Import from Steam** reads how long Steam says you played each of your Steam games. That time counts toward each game's total and shows as **Before Vaultime** on its page, minus the time Steam and Vaultime both counted, so nothing counts twice.

- Steam's number is a snapshot of the moment it was read. Sessions of a Steam copy that ended before then come off, also ones that come in later from [another PC](several-pcs.md). Sessions after it count on top.
- Steam counts the playtime of your account in each of its games, so where two copies of one Steam game count as one, like another PC's copy a restore brought, only the number read last counts. Two Steam games you linked into one, like a demo and its full game, add up. Vaultime tells them apart by the id Steam gives each, or by the name of the folder Steam installs each in for a game you added by hand.
- A session you corrected comes off at the length Vaultime first tracked, so a cut stays cut when you read Steam again.
- A session you added by hand only comes off when you marked it as **Played through Steam**.
- Imported time stays out of the journal and the stats, because Steam does not say when you played.

**Read again** updates the numbers later, and **Remove** takes the imported time out.

## When the rules change

Vaultime keeps every session's full record, not just its totals. The stats are worked out from that record in quarter hours, and when a counting rule changes they are built again from the record. History is never changed to fit a rule.
