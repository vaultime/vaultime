Rules for `apps/desktop/src/`, the pages, their design system and the logo. They add to `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

## Design

- On Android the page takes `--window-*` for the size without the
  keyboard (`lib/page-environment.ts`), which picks the shell, so typing
  never changes it.

## Cloud, pairing and sync folder

- A step of the cloud account without a recovery key to show finishes by
  itself (`finish_quietly`), and the pages run that quiet finish before
  their merges and backups.
- While a renewal of the sign-in in the background waits for a store that
  takes the new tokens without asking, the Cloud page asks for Unlock.
- While a phone may not reach a server at home, as Android 17 lets
  connections into the network at home only time out until the player
  allows Nearby devices, the Cloud page asks for them.
- The pages run the check after play where they run (`AFTER_PLAY_EVENT`),
  merges first, as `apps/desktop/src-tauri/src/backup/AGENTS.md` says.
- The sync folder's section counts the core steps it waits for
  (`useStepCalls`) and asks the core for the rest (`step_runs`,
  `asking_account`), so it shows a step started before it was shown again
  and locks its buttons while one is in flight. The steps follow
  `apps/desktop/src-tauri/src/backup/AGENTS.md`.
