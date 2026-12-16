# Steam Deck Game Mode

In Desktop Mode Vaultime runs on the Steam Deck as on any Linux PC. In Game Mode no desktop starts it, so a plugin for Decky Loader can start the same Vaultime without its window. Play in both modes goes into one history, as the play of one PC.

## Before you play in Game Mode

1. In Desktop Mode, download `Vaultime.AppImage` from the [download section](https://vaultime.org/#download) and keep it in your home folder. Make it executable once, as [Getting started](getting-started.md#linux) shows. SteamOS keeps its system folders read-only, and an update may remove what a package manager installed there, so the AppImage is the Vaultime for the Deck.
2. Open Vaultime once in Desktop Mode. It sets up its data folder, the login item and the place of its backups there, and Game Mode tracks only after that.
3. Install a plugin for Decky Loader that starts Vaultime in Game Mode. Game Mode needs such a plugin, and none is published yet, as Vaultime has no plugin of its own. Plugin authors start it as [Game Mode for plugin authors](game-mode-plugins.md) describes.

## What runs in Game Mode

Vaultime counts your games, keeps its ledger, finds the games your launchers installed, makes its automatic backups, hands the Deck's play to the sync folder and syncs with your devices at home, as in Desktop Mode. A sync with your devices at home merges their play in Game Mode too. With automatic cloud backups on, it uploads the Deck's backup after play as Desktop Mode does, once the newest is an hour old, and tries again an hour later when the server does not answer. The newer backups of your other devices in the sync folder and on your cloud server come in at the next start in Desktop Mode, which merges them. It shows no window, no tray icon and no messages, and it neither updates itself nor changes the login item. The journal, the stats and Settings wait for Desktop Mode, where updates come in too.

- **The window in front.** gamescope, which draws the screen in Game Mode, tells Vaultime which window is in front. A game counts as in front while you play it, and Steam's menu or the Quick Access menu over it count as a switch away after 15 seconds, as another window in front does on a PC.
- **Whether you are there.** Key presses, touches and mouse moves in gamescope's windows count, and so do controllers, the Deck's own included where the system lets Vaultime read them. Without input the game's own activity decides, as on a desktop where Vaultime does not see every input.
- **The keyring.** Game Mode never asks to unlock a keyring, as nobody is there to answer. Where your keyring keeps the key of the ledger and does not open by itself, play waits to be signed and nothing is shared until Vaultime reads the key in Desktop Mode, see [Troubleshooting](troubleshooting.md#the-ledger-waits-for-this-pcs-key).

## When Vaultime ends

Leaving Game Mode, switching to Desktop Mode or shutting the Deck down ends Vaultime as **Quit Vaultime** in the tray does: the running sessions close and the day's play is backed up. Vaultime also ends once gamescope does. In Desktop Mode, Vaultime waits for the Vaultime of Game Mode to end before it starts: from the login item as long as it takes, and when you open it up to 30 seconds, after which it says so and how to end it.

## When it does not start

A start that cannot run ends with a code that says why, which the plugin can show you:

| Why | What to do |
|---|---|
| Vaultime has no data folder yet | Open Vaultime once in Desktop Mode. |
| Its database does not open | Open Vaultime in Desktop Mode, which offers to restore a backup. |
| Another Vaultime runs | Nothing, as that one counts your play already. |
| Another Vaultime is still finishing its quit | Start Vaultime again in a moment. It waited up to 120 seconds for the other one, which still closes its sessions and backs up. |
| Something else went wrong | Its log says why, see [Troubleshooting](troubleshooting.md#where-to-look-first). |
