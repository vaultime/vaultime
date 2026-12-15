Rules for `apps/desktop/src/`, the pages, their design system and the logo. They add to the root `AGENTS.md`.

## Cloud, pairing and sync folder

- The sync folder's section counts the core steps it waits for
  (`useStepCalls`) and asks the core for the rest (`step_runs`,
  `asking_account`), so it shows a step started before it was shown again
  and locks its buttons while one is in flight. The steps follow
  `apps/desktop/src-tauri/src/backup/AGENTS.md`.
