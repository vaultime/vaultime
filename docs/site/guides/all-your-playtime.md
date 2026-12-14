# How to see all your playtime in one place

Most launchers count only their own games, and not every launcher shows a number at all. To see your hours across all of them, you need one app on your PC that notices every game you start, whichever launcher started it.

![A desk at night with a game on the monitor, a controller and a notebook](../art/desk.jpg "One place for every game you play on your PC.")

## Why your hours are spread out

- A launcher counts a game only while it runs from that launcher. A game you own in two launchers usually has two counts that never meet.
- Most launchers keep a total and the day you last played, not a history of your days.
- Games you installed yourself, from a folder, a mod pack or an old disc, are counted by no launcher, and adding one to Steam as a shortcut puts no hours on your profile.

## Count every game with Vaultime

Vaultime is a free app for Windows, macOS and Linux that watches which game runs and counts it, wherever it came from. Its Android app counts the games on your phone too.

1. [Download Vaultime](/#download) and install it. You need no account.
2. Pick **Discover games**. Vaultime reads what Steam, the Xbox app, Epic, GOG, EA, Ubisoft Connect, Battle.net, Riot, HoYoPlay and other launchers installed on Windows, what Steam, Heroic, Lutris and itch.io installed on Linux and what Steam, Epic, GOG Galaxy, Heroic and itch.io installed on a Mac, and looks through the usual game folders. You check the games you want, and you can add any game by hand.
3. Play the way you always do. You start games from their launchers, and Vaultime notices them on its own.
4. For the hours from before, pick Settings, Earlier playtime, **Import from Steam**. Vaultime reads how long Steam says you played each Steam game that is installed and in your library, and counts nothing twice.

## What you see

- Every game in one library with its runtime, its active time and its idle time. Active time is the time you actually played, idle time is the rest. See [How playtime is counted](../docs/counting.md).
- A journal of your days, with every session written as a sentence and a 24 hour strip for each day.
- A page for each launcher with its own hours, so you still see what came from Steam and what from GOG.
- A game you own in two launchers can count as one game, while each launcher keeps the time played through its copy.
- Your year told in chapters in **Year in games**, from your game of the year to the games you finished.

## What it cannot see

- Play on a console or another device without Vaultime. You can add such a session by hand, and it is labeled Manual. A phone with the Android app counts its own games and [joins your history](../docs/devices.md#add-a-phone).
- Hours from before you installed it, except the totals Steam reports for installed games.
- Your launcher accounts. Vaultime never signs in to a launcher and reads only what is on your PC.

## Launcher by launcher

How each launcher shows your playtime and what it counts:

- [Steam](steam-playtime.md)
- [The Steam Deck](steam-deck-playtime.md)
- [Epic Games](epic-games-playtime.md)
- [GOG Galaxy](gog-galaxy-playtime.md)
- [The Xbox app](xbox-app-playtime.md)
- [The EA app](ea-app-playtime.md)
- [Ubisoft Connect](ubisoft-connect-playtime.md)
- [Battle.net](battle-net-playtime.md)
- [League of Legends and VALORANT](riot-games-playtime.md)
- [Genshin Impact and other HoYoPlay games](hoyoplay-playtime.md)
- [Heroic and Lutris on Linux](linux-playtime.md)

## Your data stays on your PC

Vaultime keeps everything on your PC, in its data folder and its log folder, with its keys in the system's credential store. It goes online only to look for updates and, if you use them, for cloud backup and the devices you paired at home. See [Your data and privacy](../docs/data-and-privacy.md).
