Rules for `apps/desktop/src-tauri/src/appimage/`, the AppImage that runs from a copy of itself. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

- An AppImage start copies the image once for each AppImage file into
  `<data folder>/appimage/<version>-<hash>` and execs the copy's `AppRun`
  first thing in `before_tauri`, Game Mode's start included
  (`appimage/mod.rs`). It copies only the runtime's FUSE mount, a `fuse` type
  on top at `APPDIR` in `/proc/self/mountinfo` whose options hold the
  player's `user_id`, which `fusermount3` sets to the user who mounts, so
  another user's mount on the public folder the runtime extracts to is
  never copied. Under `APPIMAGE_EXTRACT_AND_RUN` Vaultime runs in place.
- The copies live in the data folder, not the cache, as what can write the
  data folder can change the database already, and cache cleaners empty
  the cache. The hash in a copy's name never covers the whole content,
  which a start would read whole, and not the time its inode changed,
  which a `chmod` moves.
- Every folder from `/` down to the copies' folder, links followed and
  read only in a folder checked already, belongs to root or the player and
  lets no one else write in it, so no one else can swap one once checked
  and the later steps go by path. A sticky folder counts as shared. Group
  write counts as the player's only for the player's own group, named as
  the player and listing no one else, which no other account the system
  lists has as its group, and only without an access list, whose mask then
  stands in the group bits, as Ubuntu's `pam_umask` lets that group write
  the player's files. The copies' folder is the player's alone and
  refused, never narrowed, where it is wider, each entry of a copy is the
  player's and each entry of the image root's or the player's. A path of
  the copies' folder with a `:`, a `;`, a `$` or a control character is
  refused, as the lists of paths `AppRun` hands on split there and the
  loader replaces names after `$`.
- A start holds the copies' folder's lock while it makes, picks and
  removes copies, a Vaultime holds a shared lock on its copy's
  `APPIMAGE_COPY_USE_FILE`, taken before the exec and kept through it, and
  a start removes every other folder it made, by its name, that no
  Vaultime holds. Every lock goes on a regular file opened to read and
  write, as NFS emulates `flock` with byte-range locks, which need a file
  opened to write and refuse a folder. A copy is made under a staging name
  with its manifest last, its file system synced once, then moved in
  place, and runs only while it holds what its manifest says: its entries,
  bytes and a hash of each entry's path, kind, rights, size and link.
- The copy's program removes the mark each start leaves in the copy before
  the exec (`APPIMAGE_COPY_RUN_PREFIX`) once it shows that the copy works
  (`appimage::copy_works`): at the end of the desktop's setup, once Game
  Mode's core runs, or at any end it decides and says why, as a hand-off
  to the Vaultime that runs, a lock another one holds, a refusal of Game
  Mode, Quit at the question to restore, an error it shows (`fatal`) or a
  signal to quit before it is up, none of which says anything of the copy.
- A Vaultime that runs from a copy and reads it in the background removes
  the manifest only where the copy differs, an entry gone, of another
  kind, another user's or unreadable, never for an error that says nothing
  of it, as no file handle left, for damage that crashes no start. The
  copy's program removes its mark or a manifest only where `copies_folder`
  passes the copies' folder again, as it may run without a start before
  it. Where none can be made, as without room for it and
  `APPIMAGE_COPY_SPARE_BYTES`, Vaultime runs from the mount and logs why.
- The steps a start took reach the copy's program in
  `VAULTIME_APPIMAGE_STEPS`, which it takes out of its environment and logs
  marked as handed over, as any program may set it, without control
  characters, separators of lines or paragraphs and marks that turn the
  text's direction, in whole lines up to a cap worked out from the longest
  steps a start writes, by `PATH_MAX`,
  `NAME_MAX`, `APPIMAGE_STEP_TEXT_MAX_BYTES` and
  `APPIMAGE_STEP_REMOVALS_MAX`, the most steps on removed copies it hands
  on, so no step of a start is cut.
- Nothing is ever removed outside the copies' folder, and in it only the
  names a start makes.
