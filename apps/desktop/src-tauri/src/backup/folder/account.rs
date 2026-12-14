// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The folder's key through the cloud account. A PC signed in to an account
//! keeps a copy of the newest key on its server, sealed with a key from the
//! account key, unless the change that made it said not to, and a PC of the
//! account that lacks the key takes it from there. The copy lives on the
//! server rather than in the folder: a PC removed from the account loses its
//! sign-in and with it the copy of the next key, while every PC ever signed
//! in keeps the account key for good.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::LazyLock;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

use log::{info, warn};

use super::key::{self, FolderKey, Held, Reading, Ring};
use crate::cloud::folder_keys::{self, FolderKeyCopy, Put};
use crate::cloud::session::{self, Online};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};

/// What the last copy of this run sent the account, by database: the
/// account, the folder and the key, so the copies of a run ask the server
/// only once for each key and account, and the server's message where it
/// kept no copy, which the next copy asks again and the section says.
type Shared = HashMap<PathBuf, (String, Option<String>)>;

/// What this run shared or found shared, see `Shared`.
#[cfg(not(test))]
static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);

#[cfg(test)]
thread_local! {
    /// The same for each test thread, as each has a sign-in of its own,
    /// which a thread `share` starts takes along.
    static SHARED: std::cell::RefCell<std::sync::Arc<Mutex<Shared>>> =
        std::cell::RefCell::default();
}

/// Runs `change` on what this run shared, held only that long, as the
/// sign-in that a copy opens may forget it.
#[cfg(not(test))]
fn with_shared<T>(change: impl FnOnce(&mut Shared) -> T) -> T {
    change(&mut SHARED.lock().unwrap_or_else(PoisonError::into_inner))
}

#[cfg(test)]
fn with_shared<T>(change: impl FnOnce(&mut Shared) -> T) -> T {
    SHARED.with_borrow(|shared| change(&mut shared.lock().unwrap_or_else(PoisonError::into_inner)))
}

/// Forgets what this run shared, as the sign-in changed, so the next copy
/// shares the key with the account signed in now.
pub fn forget_shared() {
    with_shared(HashMap::clear);
}

fn place(db: &Database) -> PathBuf {
    db.path().map_or_else(PathBuf::new, Path::to_path_buf)
}

/// Keeps the newest key of `ring` on the account's server when this PC is
/// signed in, uses cloud backup, see `credentials::cloud_backup_on`, and
/// the server keeps none of that folder or an older one. A
/// key whose recovery key the player has not said they keep stays off it,
/// as the pick or the change that made it may still go back, see
/// `picking::unconfirmed`. Fails quietly, as the folder works without it,
/// and keeps the server's message where it turned the copy down for the
/// section, see `refused`.
///
/// The server's copy is the one authority between keys of one generation,
/// as after two PCs changed the key at once: where it keeps another key of
/// the newest one's generation that this PC holds too, a step of the
/// player, `take`, replaces it with the newest, as only a way in brings
/// such a key, and a copy in the background takes the server's key first
/// instead, see `key::take_at`, with the sync folder as picked and its
/// root, `at`. So every PC follows the server's copy and none turns it
/// back. A step's copy shares on a thread of its own, which it returns, so
/// no step waits for the server, and a copy in the background shares once
/// it let go of the lock of its folder, see `publish_taking`.
pub(super) fn share(
    db: &Database,
    ring: &Ring,
    at: (&Path, &Path),
    take: bool,
) -> Option<JoinHandle<()>> {
    let key = ring.newest();
    if !ring.key_file_of_newest().is_some_and(|file| file.account)
        || super::picking::unconfirmed(db).contains(&key.check_hex())
        || !crate::credentials::cloud_backup_on(db)
    {
        return None;
    }
    // Named by the account, so a sign-in that changes while a copy runs
    // never leaves the next account without its copy.
    let Ok(Some(signed_in)) = session::kept() else {
        return None;
    };
    let mark = mark_of(&signed_in.account_id, key);
    // A ring with another key of the newest one's generation asks the server
    // each time, as another PC may have put that one there since, which this
    // PC then follows.
    if !ring.holds_twin()
        && with_shared(|shared| {
            shared
                .get(&place(db))
                .is_some_and(|(shared, refused)| *shared == mark && refused.is_none())
        })
    {
        return None;
    }
    let sharing = Sharing {
        place: place(db),
        account: signed_in.account_id,
        key: key.clone(),
        held: ring.checks(),
    };
    if !take {
        sharing.run(Some((db, at)));
        return None;
    }
    #[cfg(test)]
    let (secrets, shared) = (
        crate::secure_storage::shared(),
        SHARED.with_borrow(std::sync::Arc::clone),
    );
    Some(std::thread::spawn(move || {
        #[cfg(test)]
        {
            crate::secure_storage::share(secrets);
            SHARED.set(shared);
        }
        crate::secure_storage::quietly(|| sharing.run(None));
    }))
}

/// What `share` notes once the server of the account `account` keeps `key`.
fn mark_of(account: &str, key: &FolderKey) -> String {
    format!("{account}\n{}\n{}", key.folder(), key.check_hex())
}

/// What `share` sends the account: the newest key of a ring, with the
/// checks of every key of it, and where and for which account it notes
/// what the server keeps.
struct Sharing {
    place: PathBuf,
    account: String,
    key: FolderKey,
    held: Vec<String>,
}

impl Sharing {
    /// Shares the key, see `share`, for a step of the player when `adopt`
    /// is none, else for a copy in the background into the folder `adopt`
    /// names with its database, which takes the server's key of the same
    /// generation first, unless a step of the player runs, as a way in
    /// replaces the server's copy with its own.
    fn run(&self, adopt: Option<(&Database, (&Path, &Path))>) {
        let key = &self.key;
        let Ok(online) = Online::open() else {
            return;
        };
        // The server keeps a copy of this key or of a newer generation, or
        // it says why not.
        let counts = |kept: &FolderKeyCopy| {
            kept.generation > key.generation()
                || (kept.generation == key.generation() && kept.key_check == key.check_hex())
        };
        let kept = |online: &Online| {
            folder_keys::fetch(online, key.folder())
                .map(|kept| kept.is_some_and(|kept| counts(&kept)))
        };
        // The mark of the key the server keeps now, with why it turned this
        // one down, or none where nothing changed that it would note.
        let done = folder_keys::fetch(&online, key.folder()).and_then(|there| {
            if there.as_ref().is_some_and(counts) {
                return Ok(Some((mark_of(&self.account, key), None)));
            }
            // Another key of this generation that this PC holds too, which
            // only a way in brings.
            let other = there.filter(|there| {
                there.generation == key.generation() && self.held.contains(&there.key_check)
            });
            let replaces = match (other, adopt) {
                (Some(_), Some((db, _))) if super::step_runs(db).is_some() => return Ok(None),
                (Some(there), Some((db, (picked, root)))) => {
                    let Some(theirs) =
                        key::open_from_account(key.folder(), &there, &online.key.folder_wrap_key())
                    else {
                        warn!("the account's copy of the sync folder's key does not open");
                        return Ok(None);
                    };
                    let noted = mark_of(&self.account, &theirs);
                    key::take_at(db, theirs, picked, root, Reading::Background)?;
                    info!("this PC seals with the key of the sync folder the account keeps");
                    return Ok(Some((noted, None)));
                }
                (Some(there), None) => Some(there.key_check),
                (None, _) => None,
            };
            let copy = FolderKeyCopy {
                generation: key.generation(),
                key_check: key.check_hex(),
                sealed_key: key::seal_for_account(key, &online.key.folder_wrap_key())?,
            };
            let refused = match folder_keys::put(&online, key.folder(), &copy, replaces.as_deref())?
            {
                Put::Kept | Put::Unknown => None,
                // Turned down as another device put a newer key or another of
                // this generation meanwhile, or as the account keeps the keys
                // of as many folders as it may.
                Put::Refused(message) => (!kept(&online)?).then_some(message),
            };
            Ok(Some((mark_of(&self.account, key), refused)))
        });
        match done {
            Ok(Some((noted, refused))) => {
                if let Some(message) = &refused {
                    info!("the account's server keeps no copy of the sync folder's key: {message}");
                }
                with_shared(|shared| shared.insert(self.place.clone(), (noted, refused)));
            }
            Ok(None) => {}
            Err(error) => info!("the key of the sync folder did not reach the account: {error}"),
        }
    }
}

/// What the section says while the account's server turned down the copy
/// of the newest key of `ring` this run sent, see `share`, none else.
pub(super) fn refused(db: &Database, ring: &Ring) -> Option<String> {
    let key = ring.newest();
    let of_key = format!("\n{}\n{}", key.folder(), key.check_hex());
    let message = with_shared(|shared| {
        shared
            .get(&place(db))
            .filter(|(mark, _)| mark.ends_with(&of_key))
            .and_then(|(_, refused)| refused.clone())
    })?;
    Some(format!(
        concat!(
            "Your cloud server keeps no copy of this folder's key for your account: {}. Open the folder on your other ",
            any_device!(),
            "s with a code from this one."
        ),
        message.trim_end_matches('.')
    ))
}

/// Removes the account's copy of the key of the folder id `folder` while
/// it is still the key whose check is `check`, as this PC gave that folder
/// a new folder id in place of it, so the account's limit counts only the
/// folders in use. It runs on a thread of its own, so the pick answers
/// first, and reads the credential store only without asking. A copy of
/// another key stays, as another device still uses that folder, and so
/// does one where the server cannot be asked or cloud backup is off. Its
/// thread, none for an id that is not a folder id or without cloud backup.
pub(super) fn drop_copy(
    db: &Database,
    folder: &str,
    check: &str,
) -> Option<std::thread::JoinHandle<()>> {
    if !key::is_folder_id(folder) {
        warn!("an earlier note names no folder id, so no copy of the account's goes");
        return None;
    }
    if !crate::credentials::cloud_backup_on(db) {
        return None;
    }
    let (folder, check) = (folder.to_owned(), check.to_owned());
    #[cfg(test)]
    let secrets = crate::secure_storage::shared();
    Some(std::thread::spawn(move || {
        #[cfg(test)]
        crate::secure_storage::share(secrets);
        crate::secure_storage::quietly(|| drop_now(&folder, &check));
    }))
}

/// `drop_copy` on this thread.
fn drop_now(folder: &str, check: &str) {
    let Ok(online) = Online::open() else {
        return;
    };
    match folder_keys::delete(&online, folder, check) {
        Ok(true) => info!("the account's copy of the key of a folder this PC encrypted anew went"),
        Ok(false) => {}
        Err(error) => {
            info!("the account's copy of an earlier key of the sync folder stays: {error}");
        }
    }
}

/// The keys the account's server keeps for the folder ids the key files at
/// `root` name, each opened with the account key, which a way in fetches
/// before it takes the lock of the steps, see `picking::open_with_account`,
/// and a copy in the background before it takes the lock of its folder, see
/// `super::account_copies`, so no lock waits for the server. None where
/// this PC is not signed in, cloud backup is off or the server does not
/// answer, and those that came before one did not. An error only where the
/// store would have to ask the player first.
pub(super) fn copies(db: &Database, root: &Path) -> Result<Vec<FolderKey>> {
    if !crate::credentials::cloud_backup_on(db) {
        return Ok(Vec::new());
    }
    let online = match Online::open() {
        Ok(online) => online,
        Err(error @ VaultimeError::Locked(_)) => return Err(error),
        Err(_) => return Ok(Vec::new()),
    };
    let mut asked = HashSet::new();
    let mut keys = Vec::new();
    for file in key::key_files(root).files {
        if !asked.insert(file.folder.clone()) {
            continue;
        }
        let copy = match folder_keys::fetch(&online, &file.folder) {
            Ok(Some(copy)) => copy,
            Ok(None) => continue,
            Err(error) => {
                info!("the account's copy of the sync folder's key did not come: {error}");
                break;
            }
        };
        match key::open_from_account(&file.folder, &copy, &online.key.folder_wrap_key()) {
            Some(key) => keys.push(key),
            None => warn!("the account's copy of the sync folder's key does not open"),
        }
    }
    Ok(keys)
}

/// Takes the first of `copies`, keys from the account, that a key file of
/// the sync folder picked at `picked`, with its folder `root`, names, and
/// that this PC lacks, the way `reading` allows. It reads and keeps only
/// the keys of that folder, see `key::access_at`. Whether one was taken,
/// and an error only where the store would have to ask the player first.
pub(super) fn take_copy(
    db: &Database,
    picked: &Path,
    root: &Path,
    copies: Vec<FolderKey>,
    reading: Reading,
) -> Result<bool> {
    let files = key::key_files(root).files;
    let held = match key::held_at(db, picked, reading) {
        Ok(Held::Keys(keys)) => keys.iter().map(key::FolderKey::check_hex).collect(),
        Ok(Held::Missing) => HashSet::new(),
        Ok(Held::Locked) => return Err(crate::secure_storage::locked()),
        Err(_) => return Ok(false),
    };
    // A PC behind a change takes only a key that comes from the keys it
    // holds by changes that each check out.
    let ring = match key::access_at(db, picked, root, reading) {
        Ok(key::Access::Behind(ring, _)) => Some(ring),
        Ok(key::Access::Locked) => None,
        Ok(key::Access::KeyringLocked) => return Err(crate::secure_storage::locked()),
        _ => return Ok(false),
    };
    for key in copies {
        let folder = key.folder().to_owned();
        let named = files.iter().find(|file| {
            file.folder == folder
                && file.generation == key.generation()
                && file.key_check == key.check_hex()
        });
        // A change kept off the account comes from no copy of its generation.
        let kept_off = files.iter().any(|file| {
            file.folder == folder && file.generation == key.generation() && !file.account
        });
        let Some(named) =
            named.filter(|_| !kept_off && ring.as_ref().is_none_or(|ring| ring.descends(&key)))
        else {
            continue;
        };
        if held.contains(&named.key_check) {
            continue;
        }
        return match key::take_at(db, key, picked, root, reading) {
            Ok(()) => {
                info!("the sync folder opened with the cloud account");
                Ok(true)
            }
            // The store locked meanwhile, which waits for the page's Unlock.
            Err(error @ VaultimeError::Locked(_)) => Err(error),
            Err(error) => {
                warn!("could not keep the key of the sync folder: {error}");
                Ok(false)
            }
        };
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    use chrono::{TimeDelta, Utc};
    use serde_json::json;

    use super::super::picking::{self, Encryption, NewRecoveryKey};
    use super::super::sealed::tests::{encrypted, sharing};
    use super::super::tests::sync_folder;
    use super::*;
    use crate::backup::testing::Pc;
    use crate::cloud::fake::serve;
    use crate::cloud::keys::AccountKey;
    use crate::cloud::session::{self, Stored};

    /// A sign-in to `account` on the server at `address`.
    fn sign_in_to(address: &str, account: &str) -> Stored {
        Stored {
            server: address.into(),
            account_id: account.into(),
            username: "anna".into(),
            device_id: "this-row".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        }
    }

    /// This device signs in to `address` anew, as after a sign-out, since
    /// a sign-in never takes the place of one kept.
    fn signed_in(address: &str, key: &AccountKey) {
        session::forget().unwrap();
        session::keep(&sign_in_to(address, "account-1"), key).unwrap();
    }

    /// The answers a first copy of a key to the account takes.
    fn first_copy() -> Vec<(&'static str, String)> {
        vec![
            ("404 Not Found", r#"{"error":{"message":"none"}}"#.into()),
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
        ]
    }

    /// How long a probe tries to reach the fake server, which takes a
    /// connection at once while it runs. Windows takes two seconds to refuse
    /// one whose answers all went.
    const PROBE_REACH: std::time::Duration = std::time::Duration::from_millis(250);

    /// Sends a probe to the fake server at `address`, which takes the next
    /// answer, so the requests before it are all that came. A server whose
    /// answers all went takes none.
    fn probe(address: &str) {
        let server = address.trim_start_matches("http://").parse().unwrap();
        let Ok(mut probe) = TcpStream::connect_timeout(&server, PROBE_REACH) else {
            return;
        };
        let _ = probe.write_all(b"GET /probe HTTP/1.1\r\nHost: probe\r\nContent-Length: 0\r\n\r\n");
        let mut answer = String::new();
        let _ = probe.read_to_string(&mut answer);
    }

    fn is_probe(request: &crate::cloud::fake::Request) -> bool {
        request.head.starts_with("GET /probe ")
    }

    /// The key of the sync folder at `root`, picked as `picked`, taken from
    /// the account's copies as a copy in the background takes it.
    fn open(db: &Database, picked: &Path, root: &Path, reading: Reading) -> Result<bool> {
        take_copy(db, picked, root, copies(db, root)?, reading)
    }

    /// The sync folder of `pc` as picked.
    fn picked_of(pc: &Pc) -> PathBuf {
        super::super::picked(&pc.db).unwrap()
    }

    /// `share` of a copy of `pc` in the background into its sync folder.
    fn shared_by(pc: &Pc, ring: &Ring) {
        let picked = picked_of(pc);
        let root = super::super::root_in(&picked);
        assert!(share(&pc.db, ring, (&picked, &root), false).is_none());
    }

    /// The account's copy of the newest key of `ring`, sealed for `account`.
    fn copy_for(ring: &Ring, account: &AccountKey) -> String {
        let copy = FolderKeyCopy {
            generation: ring.newest().generation(),
            key_check: ring.newest().check_hex(),
            sealed_key: key::seal_for_account(ring.newest(), &account.folder_wrap_key()).unwrap(),
        };
        serde_json::to_string(&copy).unwrap()
    }

    #[test]
    fn locked_take_stays_locked() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, ring) = encrypted(&laptop);
        let account = AccountKey::new().unwrap();
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        desktop.act();
        let (address, served) = serve(vec![("200 OK", copy_for(&ring, &account))]);
        signed_in(&address, &account);
        // Read once, and then the keyring locks.
        Online::open().unwrap();
        key::held(&desktop.db, Reading::Background).unwrap();
        crate::secure_storage::lock_quietly(true);
        let opened = crate::secure_storage::quietly(|| {
            open(
                &desktop.db,
                &picked_of(&desktop),
                &root,
                Reading::Background,
            )
        });
        crate::secure_storage::lock_quietly(false);
        served.join().unwrap();
        assert!(
            matches!(opened, Err(VaultimeError::Locked(_))),
            "{opened:?}"
        );
    }

    #[test]
    fn copy_keeps_folder_key() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, ring) = encrypted(&laptop);
        let account = AccountKey::new().unwrap();
        let dropbox = laptop.context.app_dir.join("Dropbox");
        sync_folder(&desktop, &dropbox);
        // A copy into that folder started, and then the desktop picked
        // another one, which has a key of its own.
        desktop.act();
        let other = desktop.context.app_dir.join("Other");
        std::fs::create_dir_all(&other).unwrap();
        picking::choose(&desktop.db, &other, || Ok(())).unwrap();
        let ours = |pc: &Pc| match key::held(&pc.db, Reading::Player).unwrap() {
            Held::Keys(keys) => keys[0].check_hex(),
            _ => panic!("no key"),
        };
        let before = ours(&desktop);
        let (address, served) = serve(vec![("200 OK", copy_for(&ring, &account))]);
        signed_in(&address, &account);
        assert!(!open(&desktop.db, &dropbox, &root, Reading::Player).unwrap());
        served.join().unwrap();
        assert_eq!(ours(&desktop), before);
    }

    fn ring_of(pc: &Pc, root: &Path) -> Ring {
        let key::Access::Open(ring) = key::access(&pc.db, root, Reading::Player).unwrap() else {
            panic!("the folder is not open");
        };
        ring
    }

    #[test]
    fn shares_the_key_once() {
        let laptop = Pc::new("laptop");
        let (root, _) = encrypted(&laptop);
        let account = AccountKey::new().unwrap();
        let mut answers = first_copy();
        answers.push(("204 No Content", String::new()));
        let (address, served) = serve(answers);
        signed_in(&address, &account);
        let ring = ring_of(&laptop, &root);
        shared_by(&laptop, &ring);
        // The next copy asks the server nothing.
        shared_by(&laptop, &ring);
        probe(&address);
        let requests = served.join().unwrap();
        assert!(is_probe(&requests[3]), "asked once");
        let folder = ring.newest().folder().to_owned();
        assert!(
            requests[2]
                .head
                .starts_with(&format!("PUT /v2/folder-keys/{folder} "))
        );
        let sent = requests[2].json();
        assert_eq!(sent["generation"], 1);
        assert_eq!(sent["key_check"], ring.newest().check_hex());
        let secret = crate::hex::encode(ring.newest().secret());
        assert!(!requests[2].body.contains(&secret), "never the key itself");

        // Another PC of the account opens the folder with it.
        let copy: FolderKeyCopy = serde_json::from_value(sent).unwrap();
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        desktop.act();
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Locked
        );
        let (address, served) = serve(vec![("200 OK", serde_json::to_string(&copy).unwrap())]);
        signed_in(&address, &account);
        assert!(open(&desktop.db, &picked_of(&desktop), &root, Reading::Player).unwrap());
        served.join().unwrap();
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Open
        );
    }

    /// Probes the fake server at `address` until it answered `left` more, so
    /// a test that made fewer requests than it served reads them all.
    fn probe_rest(address: &str, left: usize) {
        for _ in 0..left {
            probe(address);
        }
    }

    #[test]
    fn refused_copy_says_why() {
        let laptop = Pc::new("laptop");
        let (root, _) = encrypted(&laptop);
        let full =
            r#"{"error":{"message":"an account can keep the keys of up to 16 sync folders"}}"#;
        let mut answers = first_copy();
        answers[2] = ("409 Conflict", full.into());
        answers.push(("404 Not Found", r#"{"error":{"message":"none"}}"#.into()));
        // The next copy asks again, and the server turns it down again.
        let again = answers.clone();
        answers.extend(again);
        let (address, served) = serve(answers);
        signed_in(&address, &AccountKey::new().unwrap());
        let ring = ring_of(&laptop, &root);
        shared_by(&laptop, &ring);
        let said = picking::key_state(&laptop.db)
            .unwrap()
            .unwrap()
            .account_refused;
        assert!(said.is_some_and(|said| said.contains("16 sync folders")));
        shared_by(&laptop, &ring);
        let requests = served_within(served);
        assert!(
            requests[4].head.starts_with("GET /v2/folder-keys/"),
            "asked again"
        );

        // Another PC changed the key at the same time, and the server keeps
        // its key of the same generation.
        let desktop = Pc::new("desktop");
        let (root, ring) = encrypted(&desktop);
        let theirs = json!({
            "generation": ring.newest().generation(),
            "key_check": "ff".repeat(16),
            "sealed_key": "00",
        })
        .to_string();
        let same = r#"{"error":{"message":"the server holds another key of that generation"}}"#;
        let (address, served) = serve(vec![
            ("200 OK", theirs.clone()),
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("409 Conflict", same.into()),
            ("200 OK", theirs),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        shared_by(&desktop, &ring_of(&desktop, &root));
        served_within(served);
        let said = picking::key_state(&desktop.db)
            .unwrap()
            .unwrap()
            .account_refused;
        assert!(said.is_some_and(|said| said.contains("another key")));
    }

    /// Two PCs that shared the folder changed its key at once, and the
    /// laptop took the desktop's key with its recovery key since: the
    /// folder, the laptop's ring of both keys, newest the desktop's, the
    /// laptop's ring before, newest its own, and the two new keys.
    fn changed_at_once(
        laptop: &Pc,
        desktop: &Pc,
    ) -> (PathBuf, Ring, NewRecoveryKey, NewRecoveryKey) {
        let (picked, _) = picking::tests::shared(laptop, desktop);
        let root = super::super::root_in(&picked);
        let keys = root.join(crate::constants::SYNC_KEYS_DIR);
        laptop.act();
        let laptops = picking::change_key(&laptop.db, true, || Ok(())).unwrap();
        picking::confirm_recovery_key(&laptop.db, &laptops.check).unwrap();
        let own = ring_of(laptop, &root);
        let name = own.newest().file_name();
        let aside = laptop.context.app_dir.join("aside.json");
        std::fs::rename(keys.join(&name), &aside).unwrap();
        desktop.act();
        let desktops = picking::change_key(&desktop.db, true, || Ok(())).unwrap();
        std::fs::rename(&aside, keys.join(&name)).unwrap();
        laptop.act();
        picking::open_with_recovery(&laptop.db, &desktops.key, || Ok(())).unwrap();
        (picked, own, laptops, desktops)
    }

    /// A server for the account that takes requests but never answers, and
    /// its address.
    fn silent_server() -> (std::net::TcpListener, String) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        (server, address)
    }

    /// The first request that reaches `server`, waited for at most
    /// `STUCK_TIMEOUT`.
    fn first_request(server: &std::net::TcpListener) -> TcpStream {
        let until = std::time::Instant::now() + picking::tests::STUCK_TIMEOUT;
        loop {
            match server.accept() {
                Ok((asked, _)) => return asked,
                Err(_) if std::time::Instant::now() < until => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("no request came: {error}"),
            }
        }
    }

    #[test]
    fn copy_lets_go_before_server() {
        let laptop = Pc::new("laptop");
        encrypted(&laptop);
        super::super::tests::played(&laptop);
        let backup = super::super::tests::back_up(&laptop);
        let (server, address) = silent_server();
        signed_in(&address, &AccountKey::new().unwrap());
        let picked = picked_of(&laptop);
        let secrets = crate::secure_storage::shared();
        std::thread::scope(|scope| {
            let copy = scope.spawn(|| {
                laptop.act();
                crate::secure_storage::share(secrets);
                super::super::publish(&laptop.db, &backup)
            });
            let asked = first_request(&server);
            // The copy asks the server only once it let go of its folder.
            assert!(super::super::publishing_lock(&picked).try_lock().is_some());
            drop((asked, server));
            copy.join().unwrap().unwrap();
        });
    }

    #[test]
    fn locked_copy_asks_before_lock() {
        let laptop = Pc::new("laptop");
        encrypted(&laptop);
        let picked = picked_of(&laptop);
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &picked);
        super::super::tests::played(&desktop);
        let backup = super::super::tests::back_up(&desktop);
        let (server, address) = silent_server();
        signed_in(&address, &AccountKey::new().unwrap());
        let secrets = crate::secure_storage::shared();
        std::thread::scope(|scope| {
            let copy = scope.spawn(|| {
                desktop.act();
                crate::secure_storage::share(secrets);
                super::super::publish(&desktop.db, &backup)
            });
            let asked = first_request(&server);
            // A copy without the key asks before it takes the folder's lock.
            assert!(super::super::publishing_lock(&picked).try_lock().is_some());
            drop((asked, server));
            assert!(copy.join().unwrap().is_err());
        });
    }

    #[test]
    fn step_leaves_share_behind() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        laptop.act();
        let chosen = picking::choose(&laptop.db, &picked, || Ok(())).unwrap();
        let recovery = chosen.recovery_key.unwrap().key;
        sync_folder(&desktop, &picked);
        super::super::tests::played(&desktop);
        let backup = super::super::tests::back_up(&desktop);
        let (server, address) = silent_server();
        signed_in(&address, &AccountKey::new().unwrap());
        let secrets = crate::secure_storage::shared();
        std::thread::scope(|scope| {
            let step = scope.spawn(|| {
                desktop.act();
                crate::secure_storage::share(secrets);
                picking::open_with_recovery(&desktop.db, &recovery, || {
                    super::super::take_and_publish(&desktop.db, &backup)
                })
            });
            let asked = first_request(&server);
            // The step ends while the server has not answered.
            let until = std::time::Instant::now() + picking::tests::STUCK_TIMEOUT;
            while !step.is_finished() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let ended = step.is_finished();
            drop((asked, server));
            assert!(ended);
            step.join().unwrap().unwrap();
        });
    }

    #[test]
    fn way_in_replaces_copy() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, _, laptops, desktops) = changed_at_once(&laptop, &desktop);
        let root = super::super::root_in(&picked);
        let ring = ring_of(&laptop, &root);
        let kept = json!({
            "generation": ring.newest().generation(),
            "key_check": laptops.check,
            "sealed_key": "00",
        })
        .to_string();
        let (address, served) = serve(vec![
            ("200 OK", kept),
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        // The copy of the way in replaces the server's copy in one change.
        share(&laptop.db, &ring, (&picked, &root), true)
            .unwrap()
            .join()
            .unwrap();
        let requests = served_within(served);
        assert!(requests[2].head.starts_with("PUT "));
        assert_eq!(requests[2].json()["key_check"], desktops.check);
        assert_eq!(requests[2].json()["replaces"], laptops.check);
        assert!(refused(&laptop.db, &ring).is_none());
    }

    #[test]
    fn copy_follows_server_key() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, own, laptops, _) = changed_at_once(&laptop, &desktop);
        let root = super::super::root_in(&picked);
        let account = AccountKey::new().unwrap();
        // The server kept the laptop's key, as the way in's copy never
        // reached it, and the laptop's copies follow it, also after a
        // restart, without a copy of their own.
        let kept = copy_for(&own, &account);
        let (address, served) = serve(vec![("200 OK", kept.clone()), ("200 OK", kept)]);
        signed_in(&address, &account);
        shared_by(&laptop, &ring_of(&laptop, &root));
        assert_eq!(ring_of(&laptop, &root).newest().check_hex(), laptops.check);
        forget_shared();
        key::forget_held(&laptop.db);
        shared_by(&laptop, &ring_of(&laptop, &root));
        let requests = served_within(served);
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|request| request.head.starts_with("GET "))
        );
        assert_eq!(ring_of(&laptop, &root).newest().check_hex(), laptops.check);
    }

    #[test]
    fn copy_follows_later_swap() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, own, laptops, desktops) = changed_at_once(&laptop, &desktop);
        let root = super::super::root_in(&picked);
        let account = AccountKey::new().unwrap();
        let ring = ring_of(&laptop, &root);
        // The server keeps the desktop's key, and then another PC puts the
        // laptop's in its place, which this run follows without a restart.
        let (address, served) = serve(vec![
            ("200 OK", copy_for(&ring, &account)),
            ("200 OK", copy_for(&own, &account)),
        ]);
        signed_in(&address, &account);
        shared_by(&laptop, &ring);
        assert_eq!(ring_of(&laptop, &root).newest().check_hex(), desktops.check);
        shared_by(&laptop, &ring_of(&laptop, &root));
        assert_eq!(served_within(served).len(), 2);
        assert_eq!(ring_of(&laptop, &root).newest().check_hex(), laptops.check);
        // What it notes is the key the server keeps now.
        let noted = with_shared(|shared| shared.get(&place(&laptop.db)).cloned());
        assert!(noted.is_some_and(|(mark, _)| mark.ends_with(&laptops.check)));
    }

    #[test]
    fn step_holds_copy_back() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, own, laptops, desktops) = changed_at_once(&laptop, &desktop);
        let root = super::super::root_in(&picked);
        let account = AccountKey::new().unwrap();
        let kept = copy_for(&own, &account);
        let (address, served) = serve(vec![("200 OK", kept.clone()), ("200 OK", kept)]);
        signed_in(&address, &account);
        // A copy in the background while a step of the player runs leaves
        // the server's key for a copy after it.
        super::super::one_step(&laptop.db, || {
            shared_by(&laptop, &ring_of(&laptop, &root));
            Ok(())
        })
        .unwrap();
        assert_eq!(ring_of(&laptop, &root).newest().check_hex(), desktops.check);
        shared_by(&laptop, &ring_of(&laptop, &root));
        assert_eq!(served_within(served).len(), 2);
        assert_eq!(ring_of(&laptop, &root).newest().check_hex(), laptops.check);
    }

    #[test]
    fn way_in_asks_server_first() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let account = AccountKey::new().unwrap();
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        desktop.act();
        // The server holds its answer until the test looked at the steps.
        let (came, asked) = std::sync::mpsc::channel::<()>();
        let (looked, held) = std::sync::mpsc::channel::<()>();
        let (address, served) = crate::cloud::fake::serve_with(
            vec![("200 OK", copy_for(&ring, &account))],
            move |_| {
                came.send(()).unwrap();
                let _ = held.recv_timeout(HELD_ANSWER);
            },
        );
        signed_in(&address, &account);
        let secrets = crate::secure_storage::shared();
        std::thread::scope(|scope| {
            let desktop = &desktop;
            let opening = scope.spawn(move || {
                desktop.act();
                crate::secure_storage::share(secrets);
                picking::open_with_account(&desktop.db, true, || Ok(()))
            });
            asked.recv_timeout(HELD_ANSWER).unwrap();
            // The section sees the way in, which refuses no step meanwhile.
            assert_eq!(
                super::super::step_runs(&desktop.db),
                Some(super::super::FolderStep::Account)
            );
            super::super::one_step(&desktop.db, || Ok(())).unwrap();
            looked.send(()).unwrap();
            assert!(opening.join().unwrap().unwrap());
        });
        served.join().unwrap();
        assert_eq!(
            ring_of(&desktop, &root).newest().check_hex(),
            ring.newest().check_hex()
        );
    }

    #[test]
    fn step_copy_asks_no_server() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        sharing(&laptop, &desktop);
        laptop.act();
        let second = picking::change_key(&laptop.db, false, || Ok(())).unwrap();
        picking::confirm_recovery_key(&laptop.db, &second.check).unwrap();
        picking::change_key(&laptop.db, false, || Ok(())).unwrap();
        desktop.act();
        super::super::tests::played(&desktop);
        let backup = super::super::tests::back_up(&desktop);
        let (server, address) = silent_server();
        signed_in(&address, &AccountKey::new().unwrap());
        // The recovery key of a key changed since opens the folder, and the
        // step's own copy finds it behind, which it leaves to the account's
        // way in, which asks before the lock of the steps.
        picking::open_with_recovery(&desktop.db, &second.key, || {
            super::super::take_and_publish(&desktop.db, &backup)
        })
        .unwrap();
        assert!(server.accept().is_err(), "the step asked the server");
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Behind
        );
    }

    #[test]
    fn unconfirmed_key_stays_off() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        // Its recovery key showed, and the player has not said they keep it.
        crate::db::repo::settings::set_setting(
            &laptop.db,
            crate::constants::SYNC_RECOVERY_UNCONFIRMED_SETTING,
            &ring.newest().check_hex(),
        )
        .unwrap();
        let (address, served) = serve(first_copy());
        signed_in(&address, &AccountKey::new().unwrap());
        shared_by(&laptop, &ring_of(&laptop, &root));
        probe_rest(&address, 3);
        let requests = served.join().unwrap();
        assert!(is_probe(&requests[0]), "asked nothing");
    }

    #[test]
    fn new_folder_id_drops_copy() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        std::fs::create_dir_all(&picked).unwrap();
        picking::choose(&laptop.db, &picked, || Ok(())).unwrap();
        let noted = key::noted(&laptop.db).unwrap();
        let (check, before, _) = key::note_parts(&noted).unwrap();
        // The keyring lost the key, the folder emptied, and it is chosen
        // again, which gives it a new folder id.
        key::tests::clear_store(&laptop.db);
        std::fs::remove_dir_all(super::super::root_in(&picked)).unwrap();
        // The server holds its answer to the copy until the pick answered,
        // or for a while at most.
        let (answered, held) = std::sync::mpsc::channel::<()>();
        let (address, served) = crate::cloud::fake::serve_with(
            vec![
                ("200 OK", r#"{"challenge":"c1"}"#.into()),
                ("204 No Content", String::new()),
            ],
            move |request| {
                if request == 0 {
                    let _ = held.recv_timeout(HELD_ANSWER);
                }
            },
        );
        signed_in(&address, &AccountKey::new().unwrap());
        let started = std::time::Instant::now();
        let chosen = picking::choose(&laptop.db, &picked, || Ok(())).unwrap();
        assert!(
            started.elapsed() < HELD_ANSWER,
            "the pick waited for the copy"
        );
        answered.send(()).unwrap();
        assert!(chosen.recovery_key.is_some());
        let requests = served.join().unwrap();
        assert!(
            requests[1]
                .head
                .starts_with(&format!("DELETE /v2/folder-keys/{before} "))
        );
        assert_eq!(requests[1].json()["key_check"], check);
    }

    /// The requests `served` took, failing where the server still waits
    /// for one after a while, as when a copy asked less than the test
    /// answers.
    fn served_within(
        served: std::thread::JoinHandle<Vec<crate::cloud::fake::Request>>,
    ) -> Vec<crate::cloud::fake::Request> {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(served.join().unwrap()));
        finished
            .recv_timeout(HELD_ANSWER)
            .expect("the server waits for a request that never came")
    }

    /// How long a test server holds an answer back at most.
    const HELD_ANSWER: std::time::Duration = std::time::Duration::from_secs(5);

    #[test]
    fn bad_folder_id_drops_nothing() {
        let laptop = Pc::new("laptop");
        assert!(drop_copy(&laptop.db, "../../etc", &"ab".repeat(16)).is_none());
    }

    #[test]
    fn cloud_off_asks_no_server() {
        let laptop = Pc::new("laptop");
        let (root, _) = encrypted(&laptop);
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        // A sign-in kept past turning cloud backup off, as with a store
        // locked at login.
        for pc in [&laptop, &desktop] {
            crate::db::repo::settings::set_setting(
                &pc.db,
                crate::constants::CLOUD_BACKUP_SETTING,
                "false",
            )
            .unwrap();
        }
        let (server, address) = silent_server();
        signed_in(&address, &AccountKey::new().unwrap());
        laptop.act();
        let ring = ring_of(&laptop, &root);
        shared_by(&laptop, &ring);
        let newest = ring.newest();
        assert!(drop_copy(&laptop.db, newest.folder(), &newest.check_hex()).is_none());
        desktop.act();
        assert!(!picking::open_with_account(&desktop.db, true, || Ok(())).unwrap());
        assert!(server.accept().is_err(), "the server was asked");
    }

    #[test]
    fn delete_names_its_key() {
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            (
                "409 Conflict",
                r#"{"error":{"message":"another key"}}"#.into(),
            ),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let online = Online::open().unwrap();
        let (folder, check) = ("cd".repeat(16), "ab".repeat(16));
        // A copy of another key stays.
        assert!(!folder_keys::delete(&online, &folder, &check).unwrap());
        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("DELETE "));
        assert_eq!(requests[1].json()["key_check"], check);
    }

    #[test]
    fn sign_in_clears_shared() {
        let laptop = Pc::new("laptop");
        let (root, _) = encrypted(&laptop);
        let fake_server = || {
            serve(vec![
                ("404 Not Found", r#"{"error":{"message":"none"}}"#.into()),
                ("200 OK", r#"{"challenge":"c1"}"#.into()),
                ("204 No Content", String::new()),
            ])
        };
        let shared = || with_shared(|shared| shared.contains_key(&place(&laptop.db)));
        let (address, served) = fake_server();
        signed_in(&address, &AccountKey::new().unwrap());
        shared_by(&laptop, &ring_of(&laptop, &root));
        served.join().unwrap();
        assert!(shared());
        // Another account signs in, which gets its own copy.
        let (address, served) = fake_server();
        signed_in(&address, &AccountKey::new().unwrap());
        assert!(!shared());
        shared_by(&laptop, &ring_of(&laptop, &root));
        served.join().unwrap();
        assert!(shared());
        session::forget().unwrap();
        assert!(!shared());
    }

    #[test]
    fn other_accounts_copy_fails() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, ring) = sharing(&laptop, &desktop);
        let theirs = AccountKey::new().unwrap();
        let copy = FolderKeyCopy {
            generation: 1,
            key_check: ring.newest().check_hex(),
            sealed_key: key::seal_for_account(ring.newest(), &theirs.folder_wrap_key()).unwrap(),
        };
        let stranger = Pc::new("stranger");
        sync_folder(&stranger, &laptop.context.app_dir.join("Dropbox"));
        stranger.act();
        let (address, served) = serve(vec![("200 OK", json!(copy).to_string())]);
        signed_in(&address, &AccountKey::new().unwrap());
        assert!(!open(&stranger.db, &picked_of(&stranger), &root, Reading::Player).unwrap());
        served.join().unwrap();
        // Signed out, nothing is asked.
        session::forget().unwrap();
        assert!(!open(&stranger.db, &picked_of(&stranger), &root, Reading::Player).unwrap());
    }

    #[test]
    fn opened_despite_failed_copy() {
        let laptop = Pc::new("laptop");
        let (root, _) = encrypted(&laptop);
        let ring = ring_of(&laptop, &root);
        let account = AccountKey::new().unwrap();
        let copy = FolderKeyCopy {
            generation: 1,
            key_check: ring.newest().check_hex(),
            sealed_key: key::seal_for_account(ring.newest(), &account.folder_wrap_key()).unwrap(),
        };
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        desktop.act();
        let (address, served) = serve(vec![("200 OK", json!(copy).to_string())]);
        signed_in(&address, &account);
        // The key comes, and the backup after it does not go in.
        let opened = picking::open_with_account(&desktop.db, true, || {
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        served.join().unwrap();
        assert!(opened.unwrap());
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Open
        );
        let problem = super::super::publish_problem(&desktop.db).unwrap_or_default();
        assert!(problem.contains("disk is full"), "{problem}");
    }

    #[test]
    fn two_behind_opens() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, _) = sharing(&laptop, &desktop);
        laptop.act();
        picking::change_key(&laptop.db, true, || Ok(())).unwrap();
        picking::change_key(&laptop.db, true, || Ok(())).unwrap();
        let ring = ring_of(&laptop, &root);
        let account = AccountKey::new().unwrap();
        let copy = FolderKeyCopy {
            generation: 3,
            key_check: ring.newest().check_hex(),
            sealed_key: key::seal_for_account(ring.newest(), &account.folder_wrap_key()).unwrap(),
        };
        desktop.act();
        let (address, served) = serve(vec![("200 OK", json!(copy).to_string())]);
        signed_in(&address, &account);
        assert!(open(&desktop.db, &picked_of(&desktop), &root, Reading::Player).unwrap());
        served.join().unwrap();
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Open
        );
        assert_eq!(ring_of(&desktop, &root).newest().generation(), 3);
    }

    #[test]
    fn kept_off_copy_refused() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, _) = sharing(&laptop, &desktop);
        laptop.act();
        picking::change_key(&laptop.db, false, || Ok(())).unwrap();
        let ring = ring_of(&laptop, &root);
        // A PC still signed in puts the new key on the server anyway.
        let account = AccountKey::new().unwrap();
        let copy = FolderKeyCopy {
            generation: 2,
            key_check: ring.newest().check_hex(),
            sealed_key: key::seal_for_account(ring.newest(), &account.folder_wrap_key()).unwrap(),
        };
        desktop.act();
        let (address, served) = serve(vec![("200 OK", json!(copy).to_string())]);
        signed_in(&address, &account);
        assert!(!open(&desktop.db, &picked_of(&desktop), &root, Reading::Player).unwrap());
        served.join().unwrap();
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Behind
        );
    }

    #[test]
    fn change_kept_off_the_account() {
        let laptop = Pc::new("laptop");
        let (root, _) = encrypted(&laptop);
        picking::change_key(&laptop.db, false, || Ok(())).unwrap();
        let (address, served) = serve(vec![("204 No Content", String::new())]);
        signed_in(&address, &AccountKey::new().unwrap());
        shared_by(&laptop, &ring_of(&laptop, &root));
        // The one answer goes to this probe, so share asked nothing.
        probe(&address);
        let requests = served.join().unwrap();
        assert!(is_probe(&requests[0]), "{}", requests[0].head);
    }

    #[test]
    fn new_account_gets_its_copy() {
        let laptop = Pc::new("laptop");
        let (_, ring) = encrypted(&laptop);
        let (address, served) = serve(first_copy());
        signed_in(&address, &AccountKey::new().unwrap());
        shared_by(&laptop, &ring);
        served.join().unwrap();
        // Another account's sign-in lands while a copy runs, after the
        // copy took its mark.
        let (address, served) = serve(vec![("204 No Content", String::new())]);
        let other = AccountKey::new().unwrap();
        crate::secure_storage::store_account_key("account-2", &other.stored()).unwrap();
        let stored = serde_json::to_string(&sign_in_to(&address, "account-2")).unwrap();
        crate::secure_storage::store_account_session(&stored).unwrap();
        shared_by(&laptop, &ring);
        probe(&address);
        let requests = served.join().unwrap();
        assert!(
            requests[0].head.starts_with("GET /v2/folder-keys/"),
            "{}",
            requests[0].head
        );
    }

    #[test]
    fn background_copy_never_asks() {
        let laptop = Pc::new("laptop");
        encrypted(&laptop);
        super::super::tests::played(&laptop);
        let (address, served) = serve(vec![("204 No Content", String::new())]);
        signed_in(&address, &AccountKey::new().unwrap());
        // A new run whose store stays locked to calls that never ask, with
        // the folder's key read before.
        crate::secure_storage::forget_held();
        crate::secure_storage::lock_quietly(true);
        let copied = super::super::publish(&laptop.db, &super::super::tests::back_up(&laptop));
        crate::secure_storage::lock_quietly(false);
        copied.unwrap();
        probe(&address);
        let requests = served.join().unwrap();
        assert!(is_probe(&requests[0]), "{}", requests[0].head);
    }

    #[test]
    fn settings_open_never_asks() {
        let laptop = Pc::new("laptop");
        encrypted(&laptop);
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        desktop.act();
        let (address, served) = serve(vec![("204 No Content", String::new())]);
        signed_in(&address, &AccountKey::new().unwrap());
        // Settings opens in a run whose store would ask for the sign-in.
        crate::secure_storage::forget_held();
        crate::secure_storage::lock_quietly(true);
        let opened = picking::open_with_account(&desktop.db, false, || Ok(()));
        crate::secure_storage::lock_quietly(false);
        assert!(matches!(opened, Err(VaultimeError::Locked(_))));
        probe(&address);
        let requests = served.join().unwrap();
        assert!(is_probe(&requests[0]), "{}", requests[0].head);
    }

    /// The copy through a running server, as `scripts/cloud-e2e.sh` starts
    /// it: shared, taken by another PC, again after a change of the key, and
    /// never replaced by an older key.
    #[test]
    #[ignore = "needs a running API with open sign-ups, set VAULTIME_E2E_API"]
    fn folder_key_round_trip() {
        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let name = format!("e2e-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let device = crate::cloud::account::ThisDevice {
            client_device_id: format!("{name}-install"),
            name: Some("Laptop".into()),
        };
        crate::cloud::account::sign_up(&api, &name, "e2e password, long enough", None, &device)
            .unwrap();
        let laptop = Pc::new("laptop");
        let (root, first) = encrypted(&laptop);
        shared_by(&laptop, &first);
        let desktop = Pc::new("desktop");
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        desktop.act();
        assert!(open(&desktop.db, &picked_of(&desktop), &root, Reading::Player).unwrap());
        assert_eq!(
            ring_of(&desktop, &root).newest().check_hex(),
            first.newest().check_hex()
        );

        laptop.act();
        let changed = picking::change_key(&laptop.db, true, || Ok(())).unwrap();
        picking::confirm_recovery_key(&laptop.db, &changed.check).unwrap();
        shared_by(&laptop, &ring_of(&laptop, &root));
        desktop.act();
        assert!(open(&desktop.db, &picked_of(&desktop), &root, Reading::Player).unwrap());
        assert_eq!(ring_of(&desktop, &root).newest().generation(), 2);

        let online = Online::open().unwrap();
        let folder = first.newest().folder();
        let older = FolderKeyCopy {
            generation: 1,
            key_check: first.newest().check_hex(),
            sealed_key: key::seal_for_account(first.newest(), &online.key.folder_wrap_key())
                .unwrap(),
        };
        assert!(matches!(
            folder_keys::put(&online, folder, &older, None).unwrap(),
            Put::Refused(_)
        ));
        let kept = folder_keys::fetch(&online, folder).unwrap().unwrap();
        assert_eq!(kept.generation, 2);

        // A folder given a new id drops the copy of the one it had, only
        // while it is of the key this PC had.
        assert!(!folder_keys::delete(&online, folder, &first.newest().check_hex()).unwrap());
        assert!(folder_keys::fetch(&online, folder).unwrap().is_some());
        drop_now(folder, &kept.key_check);
        assert!(folder_keys::fetch(&online, folder).unwrap().is_none());
        assert!(!folder_keys::delete(&online, folder, &kept.key_check).unwrap());
    }
}
