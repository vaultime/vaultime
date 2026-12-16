Rules for `apps/desktop/src-tauri/src/phone/`, the phone shell in the core and its pass in the background. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

- On Android the core checks certificates with Android's own checks and
  keeps the sign-in in a store sealed by the Keystore (`phone/android.rs`).
- Work in the background runs in the app's process: `PhoneSyncWorker` and
  the daily `UsageJournalWorker` copy through `JournalCopy`, and the pass
  takes the core the window opens through `phone/shared.rs`, whose
  `core.lock` refuses a second process. Only the window sets ndk-context,
  once in a process, so a process the worker started has none, and nothing
  but the window's start reads it (a test in `phone/mod.rs` finds every
  reader). Each run of the worker hands the pass a stop flag of its own.

## Pass

- While Vaultime is closed, `PhoneSyncWorker` hands the core a pass
  (`phone/pass.rs`), each step of which runs only while
  `PHONE_PASS_BUDGET_SECS` lasts and its worker was not stopped. It takes
  the core the window shares (`phone/shared.rs`) without asking, restoring
  or making a key, shares nothing while `ledger::may_share` says no, never
  signs in, out or changes the account, and renews the sign-in under
  `RENEWAL` as a command does. It leaves the read to the window only where
  an earlier read stopped past the copy's end, which the reader would take
  for a clock that ran ahead (`ReadStart::ahead`).
- A pass says what became of the play its worker copied: done, owed, which
  WorkManager tries again soon, or waiting (`Outcome::Waits`), as while no
  paired computer took it, the data folder did not open or another pass
  ran. A pass that fails says waiting too, never done. The play keeps its
  note until a pass is done, see Manifest and work in the background in
  `apps/desktop/src-tauri/gen/android/AGENTS.md`.
- While a phone may not reach a server at home, as Android 17 lets
  connections into the network at home only time out until the player
  allows Nearby devices, a pass in the background leaves the cloud alone
  and owes nothing for it, by the same look at the prefixes the phone
  reaches directly, which the worker hands it (`OnLinkPrefixes`).
