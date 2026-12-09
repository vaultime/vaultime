// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Letting a PC into an encrypted sync folder with a code. The PCs may never
//! meet on a network, so the code runs a two-message Noise handshake,
//! `NNpsk0`, through two files in the folder itself: the new PC writes a
//! request, the PC with the key reads it, asks the player, and answers with
//! the key sealed with keys from the code and from both one-time keys, so a
//! code that leaks later opens neither file in a provider's version history.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime};

use log::warn;
use serde::Serialize;
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, TransportState};
use zeroize::Zeroizing;

use super::key::{self, Access, FolderKey, Reading};
use super::{put_file, remove, root};
use crate::constants::{
    BACKUP_KEY_BYTES, PAIRING_CODE_TRIES, SYNC_JOIN_CODE, SYNC_JOIN_DIR, SYNC_JOIN_STALE,
};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::pairing::code::TypedCode;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PSK_INFO: &[u8] = b"vaultime sync join v1";
const ID_INFO: &[u8] = b"vaultime sync join id v1";
const PROLOGUE: &str = "vaultime sync join v1";
/// Bytes of the id both PCs take from the code for the names of its files.
const ID_BYTES: usize = 16;
/// Largest message of the handshake, as Noise allows.
const MESSAGE_BYTES: usize = 65_535;
const REQUEST: &str = "request";
const ANSWER: &str = "answer";
/// The joining PC's word, sealed with the keys of the handshake, that it
/// kept the key.
const TAKEN: &str = "taken";

/// What the page shows of a code this PC offers or a PC took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "step", content = "message")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum JoinStep {
    /// Waiting for the other PC, through the sync service.
    Waiting,
    /// A PC typed the code, and the player lets it in or not.
    Asking,
    /// The answer is in the folder, for the other PC to take.
    Answered,
    /// The other PC kept the key, as its word in the folder says.
    Done,
    /// The code ended, and why.
    Ended(String),
}

/// A code this PC shows, with what came of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct JoinOffer {
    /// The code as the page shows it, in groups.
    pub code: String,
    pub step: JoinStep,
}

/// The ids and keys both PCs take from a code.
struct Taken {
    id: String,
    psk: Zeroizing<[u8; BACKUP_KEY_BYTES]>,
}

fn taken(code: &TypedCode) -> Taken {
    let id = code.derive(ID_INFO);
    Taken {
        id: crate::hex::encode(&id[..ID_BYTES]),
        psk: Zeroizing::new(code.derive(PSK_INFO)),
    }
}

fn prologue(folder: &str, generation: u32) -> String {
    format!("{PROLOGUE}\n{folder}\n{generation}")
}

fn builder<'a>(psk: &'a [u8; BACKUP_KEY_BYTES], prologue: &'a [u8]) -> Result<Builder<'a>> {
    let params = PATTERN.parse().map_err(noise_error)?;
    Builder::new(params)
        .psk(0, psk)
        .and_then(|builder| builder.prologue(prologue))
        .map_err(noise_error)
}

fn noise_error(error: snow::Error) -> VaultimeError {
    VaultimeError::Invalid(format!(
        "The code did not open the other side's file: {error}"
    ))
}

/// A code this PC offers, by the database it belongs to.
struct Offer {
    code: TypedCode,
    taken: Taken,
    /// The folder its files go in, in the sync folder it was shown for.
    dir: PathBuf,
    made: Instant,
    /// Requests that did not open with the code, each counted once.
    tries: u32,
    seen: HashSet<[u8; 32]>,
    folder: FolderKey,
    stage: Stage,
}

enum Stage {
    Waiting,
    Asking(Box<HandshakeState>),
    /// With the keys the other PC's word comes sealed with, since when.
    Answered(Box<TransportState>, Instant),
    Done,
    Ended(String),
}

static OFFERS: LazyLock<Mutex<HashMap<PathBuf, Offer>>> = LazyLock::new(Mutex::default);

/// What a PC that took a code waits with: each request it wrote, with the
/// folder and generation it is bound to.
struct Joining {
    taken: Taken,
    /// The folder its files go in, in the sync folder it was taken for.
    dir: PathBuf,
    made: Instant,
    requests: Vec<(String, Box<HandshakeState>, String, u32)>,
    /// The key the answer brought, until it is kept, with the keys this
    /// PC's word goes sealed with.
    opened: Option<(FolderKey, Box<TransportState>)>,
}

static JOINING: LazyLock<Mutex<HashMap<PathBuf, Joining>>> = LazyLock::new(Mutex::default);

fn place(db: &Database) -> PathBuf {
    db.path().map_or_else(PathBuf::new, Path::to_path_buf)
}

fn lock<T>(map: &'static LazyLock<Mutex<T>>) -> MutexGuard<'static, T> {
    map.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How the requests of the code `id` bound to `generation` start, which
/// names the generation, so the PC that shows the code reads only those it
/// can open and a key file of another generation ends no code.
fn requests_of(id: &str, generation: u32) -> String {
    format!("{id}-{generation}")
}

/// The files in `dir` of `kind` whose names start with `prefix`, the id of
/// a code or that and a generation, also copies a sync service made beside
/// one.
fn files_of(dir: &Path, prefix: &str, kind: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Generation 1 never takes the requests of generation 10.
            name.strip_prefix(prefix)
                .is_some_and(|rest| !rest.starts_with(|char: char| char.is_ascii_digit()))
                && name.ends_with(&format!(".{kind}"))
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

/// Shows a new code that lets one PC into the folder for `SYNC_JOIN_CODE`,
/// in place of one shown before. Only a PC that holds the newest key offers
/// one.
pub fn offer(db: &Database) -> Result<JoinOffer> {
    super::one_step(db, || offer_now(db))
}

/// `offer` as the only step, see `super::one_step`.
fn offer_now(db: &Database) -> Result<JoinOffer> {
    super::picked_answers(db)?;
    let root = root(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    let Access::Open(ring) = key::access(db, &root, Reading::Player)? else {
        return Err(VaultimeError::Invalid(
            concat!(
                "This ",
                device!(),
                " has no key of the sync folder to hand on."
            )
            .into(),
        ));
    };
    cancel_offer(db);
    let code = TypedCode::new()?;
    let shown = code.shown();
    lock(&OFFERS).insert(
        place(db),
        Offer {
            taken: taken(&code),
            code,
            dir: root.join(SYNC_JOIN_DIR),
            made: Instant::now(),
            tries: 0,
            seen: HashSet::new(),
            folder: ring.newest().clone(),
            stage: Stage::Waiting,
        },
    );
    Ok(JoinOffer {
        code: shown,
        step: JoinStep::Waiting,
    })
}

/// Looks what came of the code this PC shows, as the page does every few
/// seconds while it shows: a request that opens with it asks the player, five
/// that do not and two that do at once end it, and its answer goes once the
/// other PC took it.
pub fn look_at_offer(db: &Database) -> Result<Option<JoinOffer>> {
    let mut offers = lock(&OFFERS);
    let Some(offer) = offers.get_mut(&place(db)) else {
        return Ok(None);
    };
    let dir = offer.dir.clone();
    let open = matches!(offer.stage, Stage::Waiting | Stage::Asking(_));
    if open && offer.made.elapsed() >= SYNC_JOIN_CODE {
        end(offer, &dir, "The code ran out. Show a new one.");
    } else if open {
        let asking = usize::from(matches!(offer.stage, Stage::Asking(_)));
        let mut opened = Vec::new();
        let ours = requests_of(&offer.taken.id, offer.folder.generation());
        for request in files_of(&dir, &ours, REQUEST) {
            let Ok(bytes) = fs::read(&request) else {
                continue;
            };
            if !offer.seen.insert(Sha256::digest(&bytes).into()) {
                continue;
            }
            match respond(offer, &bytes) {
                Ok(state) => opened.push(state),
                Err(_) => offer.tries += 1,
            }
        }
        if offer.tries >= PAIRING_CODE_TRIES {
            end(
                offer,
                &dir,
                "Requests that did not open with the code came too often, so the code ended. Show a new one.",
            );
        } else if opened.len() + asking > 1 {
            end(
                offer,
                &dir,
                concat!(
                    "More than one ",
                    any_device!(),
                    " typed the code, so it ended. Show a new one."
                ),
            );
        } else if let Some(state) = opened.pop() {
            offer.stage = Stage::Asking(Box::new(state));
        }
    } else if let Stage::Answered(transport, answered) = &mut offer.stage {
        // Only the other PC's word ends it, as one that gave up takes its
        // requests away too.
        let kept = files_of(&dir, &offer.taken.id, TAKEN).iter().any(|file| {
            let mut payload = vec![0; MESSAGE_BYTES];
            fs::read(file).is_ok_and(|word| transport.read_message(&word, &mut payload).is_ok())
        });
        let waited = answered.elapsed() >= SYNC_JOIN_CODE;
        if kept {
            remove_all(&dir, &offer.taken.id);
            offer.stage = Stage::Done;
        } else if waited {
            end(
                offer,
                &dir,
                concat!(
                    "No word came that the other ",
                    any_device!(),
                    " kept the key. If the folder did not open there, show a new code."
                ),
            );
        }
    }
    Ok(Some(shown(offer)))
}

/// Why a code ends whose folder or key changed since it showed.
const CHANGED: &str = "The key of the sync folder changed since this code showed. Show a new code.";

/// Ends `offer` for `why`, and takes its files out of `dir`.
fn end(offer: &mut Offer, dir: &Path, why: &str) {
    offer.stage = Stage::Ended(why.to_owned());
    remove_all(dir, &offer.taken.id);
}

fn shown(offer: &Offer) -> JoinOffer {
    JoinOffer {
        code: offer.code.shown(),
        step: match &offer.stage {
            Stage::Waiting => JoinStep::Waiting,
            Stage::Asking(_) => JoinStep::Asking,
            Stage::Answered(..) => JoinStep::Answered,
            Stage::Done => JoinStep::Done,
            Stage::Ended(why) => JoinStep::Ended(why.clone()),
        },
    }
}

/// The responder's side of a request, once it opened with the code.
fn respond(offer: &Offer, request: &[u8]) -> Result<HandshakeState> {
    let prologue = prologue(offer.folder.folder(), offer.folder.generation());
    let mut state = builder(&offer.taken.psk, prologue.as_bytes())?
        .build_responder()
        .map_err(noise_error)?;
    let mut payload = vec![0; MESSAGE_BYTES];
    let read = state
        .read_message(request, &mut payload)
        .map_err(noise_error)?;
    if read != 0 {
        return Err(VaultimeError::Invalid("A request with data in it.".into()));
    }
    Ok(state)
}

/// Lets in the PC whose request asks: the answer with the key goes into
/// the folder, for it to take. It hands on the newest key this PC holds
/// now, which a way in or the account's copy may have put in place of the
/// one of its generation the code showed with, and ends the code where the
/// key changed since, as the request is bound to that folder and
/// generation, saying what changed. A code past its request stays as it is
/// and says where it is, as after a second click.
pub fn let_in(db: &Database) -> Result<JoinOffer> {
    super::one_step(db, || let_in_now(db))
}

/// `let_in` as the only step, see `super::one_step`.
fn let_in_now(db: &Database) -> Result<JoinOffer> {
    super::picked_answers(db)?;
    // Read before the lock of the offers, as the store may ask. A store that
    // stays locked leaves the code as it is, for another try.
    let newest = match root(db) {
        Some(root) => match key::access(db, &root, Reading::Player)? {
            Access::Open(ring) => Ok((root.join(SYNC_JOIN_DIR), ring.newest().clone())),
            Access::KeyringLocked => return Err(crate::secure_storage::locked()),
            Access::Locked => Err(concat!(
                "This ",
                device!(),
                " has no key for the sync folder as it is now. Open it again, then show a new code."
            )),
            Access::Newer => Err(concat!(
                "A newer Vaultime encrypted the sync folder since this code showed. Update Vaultime on this ",
                device!(),
                ", then show a new code."
            )),
            Access::Plain | Access::Behind(..) => Err(CHANGED),
        },
        None => Err(CHANGED),
    };
    let mut offers = lock(&OFFERS);
    let offer = offers
        .get_mut(&place(db))
        .ok_or_else(|| VaultimeError::Invalid("No code shows.".into()))?;
    let dir = offer.dir.clone();
    // Any other stage stays as it was, and one past the request says where
    // the code is, as after a second click.
    let state = match std::mem::replace(&mut offer.stage, Stage::Waiting) {
        Stage::Asking(state) => *state,
        Stage::Waiting => {
            return Err(VaultimeError::Invalid(
                concat!("No ", any_device!(), " typed the code yet.").into(),
            ));
        }
        other => {
            offer.stage = other;
            return Ok(shown(offer));
        }
    };
    let newest = newest.and_then(|(now, newest)| {
        (now == dir
            && newest.folder() == offer.folder.folder()
            && newest.generation() == offer.folder.generation())
        .then_some(newest)
        .ok_or(CHANGED)
    });
    let newest = match newest {
        Ok(newest) => newest,
        Err(why) => {
            end(offer, &dir, why);
            return Ok(shown(offer));
        }
    };
    offer.folder = newest;
    // The handshake takes no second answer, so one that did not go in ends
    // the code and says why.
    match answer(offer, &dir, state) {
        Ok(transport) => offer.stage = Stage::Answered(Box::new(transport), Instant::now()),
        Err(error) => {
            let why = format!(
                "The answer could not go into the sync folder: {}. Show a new code.",
                error.user_message().trim_end_matches('.')
            );
            end(offer, &dir, &why);
        }
    }
    Ok(shown(offer))
}

/// Writes the answer of `offer` with its key into `dir`, the last message
/// of the handshake `state`, and returns what the handshake turned into.
fn answer(offer: &Offer, dir: &Path, mut state: HandshakeState) -> Result<TransportState> {
    let mut payload = Zeroizing::new(offer.folder.secret().to_vec());
    payload.extend_from_slice(&offer.folder.generation().to_be_bytes());
    let mut message = vec![0; MESSAGE_BYTES];
    let len = state
        .write_message(&payload, &mut message)
        .map_err(noise_error)?;
    super::super::create_dir(dir)?;
    put_file(dir, &format!("{}.{ANSWER}", offer.taken.id), |out| {
        out.write_all(&message[..len])
            .map_err(|error| VaultimeError::Backup(format!("could not write the answer: {error}")))
    })?;
    state.into_transport_mode().map_err(noise_error)
}

/// Ends the code this PC shows, and takes back its answer from the folder
/// it was shown for.
pub fn cancel_offer(db: &Database) {
    if let Some(offer) = lock(&OFFERS).remove(&place(db)) {
        remove_all(&offer.dir, &offer.taken.id);
    }
}

fn remove_all(dir: &Path, id: &str) {
    for kind in [REQUEST, ANSWER, TAKEN] {
        for file in files_of(dir, id, kind) {
            remove(&file);
        }
    }
}

/// Takes the code `typed` on a PC without the key: a request goes into the
/// folder for each folder and generation the key files there name, as which
/// one the other PC holds shows only once it answers.
pub fn take_code(db: &Database, typed: &str) -> Result<JoinStep> {
    super::one_step(db, || take_code_now(db, typed))
}

/// `take_code` as the only step, see `super::one_step`.
fn take_code_now(db: &Database, typed: &str) -> Result<JoinStep> {
    super::picked_answers(db)?;
    let code = TypedCode::parse(typed).ok_or_else(|| {
        VaultimeError::Invalid(
            concat!(
                "That code has a typo. Type it again as the other ",
                any_device!(),
                " shows it."
            )
            .into(),
        )
    })?;
    let root = root(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    let files = key::key_files(&root).files;
    if files.is_empty() {
        return Err(VaultimeError::Invalid(
            "The sync folder holds no key file yet. Its sync service may still bring it.".into(),
        ));
    }
    cancel_code(db);
    let dir = root.join(SYNC_JOIN_DIR);
    super::super::create_dir(&dir)?;
    let taken = taken(&code);
    let mut requests = Vec::new();
    let mut bound = HashSet::new();
    for file in &files {
        if !bound.insert((file.folder.clone(), file.generation)) {
            continue;
        }
        let prologue = prologue(&file.folder, file.generation);
        let mut state = builder(&taken.psk, prologue.as_bytes())?
            .build_initiator()
            .map_err(noise_error)?;
        let mut message = vec![0; MESSAGE_BYTES];
        let len = state
            .write_message(&[], &mut message)
            .map_err(noise_error)?;
        let prefix = requests_of(&taken.id, file.generation);
        let others = bound
            .iter()
            .filter(|(_, generation)| *generation == file.generation)
            .count()
            - 1;
        let name = if others == 0 {
            format!("{prefix}.{REQUEST}")
        } else {
            format!("{prefix}-{others}.{REQUEST}")
        };
        put_file(&dir, &name, |out| {
            out.write_all(&message[..len]).map_err(|error| {
                VaultimeError::Backup(format!("could not write the request: {error}"))
            })
        })?;
        requests.push((name, Box::new(state), file.folder.clone(), file.generation));
    }
    lock(&JOINING).insert(
        place(db),
        Joining {
            taken,
            dir,
            made: Instant::now(),
            requests,
            opened: None,
        },
    );
    Ok(JoinStep::Waiting)
}

/// Looks for the answer to the code this PC took, as the page does every
/// few seconds while it waits, in the folder it was taken for. Once it
/// opens and its key matches the key file it names, the key is kept, the
/// requests go and this PC's word that it kept the key goes into the folder
/// for the other PC. Then `copy` puts a backup of this PC there, whose
/// problem the section says, see `super::first_copy`, as the key is kept
/// either way. An answer that does not open ends the code, and a key the
/// store does not keep fails, which the page may ask again.
pub fn look_for_answer(db: &Database, copy: impl FnOnce() -> Result<()>) -> Result<JoinStep> {
    super::one_step(db, || look_for_answer_now(db, copy))
}

/// `look_for_answer` as the only step, see `super::one_step`.
fn look_for_answer_now(db: &Database, copy: impl FnOnce() -> Result<()>) -> Result<JoinStep> {
    super::picked_answers(db)?;
    let (picked, root) = picked_and_root(db)?;
    let mut joining = lock(&JOINING);
    let Some(waiting) = joining.get_mut(&place(db)) else {
        return Ok(JoinStep::Ended("No code was typed.".into()));
    };
    let dir = waiting.dir.clone();
    if waiting.opened.is_none() {
        let answer = files_of(&dir, &waiting.taken.id, ANSWER)
            .into_iter()
            .find_map(|file| fs::read(file).ok());
        let Some(answer) = answer else {
            if waiting.made.elapsed() < SYNC_JOIN_CODE {
                return Ok(JoinStep::Waiting);
            }
            drop(joining);
            cancel_code(db);
            return Ok(JoinStep::Ended(
                concat!(
                    "No answer came. Show a new code on the other ",
                    any_device!(),
                    " and try again."
                )
                .into(),
            ));
        };
        let files = key::key_files(&root).files;
        let mut opened = None;
        for (at, (_, state, folder, generation)) in waiting.requests.iter_mut().enumerate() {
            let mut payload = Zeroizing::new(vec![0; MESSAGE_BYTES]);
            let Ok(len) = state.read_message(&answer, &mut payload) else {
                continue;
            };
            let Some((secret, stated)) = payload[..len].split_at_checked(BACKUP_KEY_BYTES) else {
                continue;
            };
            let stated = u32::from_be_bytes(stated.try_into().unwrap_or_default());
            let Ok(secret) = <[u8; BACKUP_KEY_BYTES]>::try_from(secret) else {
                continue;
            };
            let key = FolderKey::from_parts(folder, stated, Zeroizing::new(secret));
            // The key the code brought must be the one a key file in the folder names.
            if stated == *generation
                && files.iter().any(|file| {
                    file.folder == *folder
                        && file.generation == stated
                        && file.key_check == key.check_hex()
                })
            {
                opened = Some((at, key));
                break;
            }
        }
        let Some((at, key)) = opened else {
            drop(joining);
            cancel_code(db);
            return Ok(JoinStep::Ended(
                concat!(
                    "The answer did not open with the code. Show a new code on the other ",
                    any_device!(),
                    " and try again."
                )
                .into(),
            ));
        };
        let (_, state, _, _) = waiting.requests.swap_remove(at);
        let transport = state.into_transport_mode().map_err(noise_error)?;
        waiting.opened = Some((key, Box::new(transport)));
    }
    let key = waiting
        .opened
        .as_ref()
        .map(|(key, _)| key.clone())
        .ok_or_else(|| VaultimeError::Invalid("No answer opened.".into()))?;
    drop(joining);
    if let Some(ended) = keep_answered(db, key, &picked, &root)? {
        return Ok(ended);
    }
    if let Some(mut waiting) = lock(&JOINING).remove(&place(db)) {
        remove_all(&dir, &waiting.taken.id);
        if let Some((_, transport)) = waiting.opened.as_mut() {
            let mut word = vec![0; MESSAGE_BYTES];
            let written = transport
                .write_message(&[], &mut word)
                .map_err(noise_error)
                .and_then(|len| {
                    put_file(&dir, &format!("{}.{TAKEN}", waiting.taken.id), |out| {
                        out.write_all(&word[..len]).map_err(|error| {
                            VaultimeError::Backup(format!("could not write the word: {error}"))
                        })
                    })
                });
            if let Err(error) = written {
                warn!("the word that the key of the sync folder was kept did not go in: {error}");
            }
        }
    }
    super::first_copy(&picked, copy);
    Ok(JoinStep::Done)
}

/// The sync folder as picked and the folder backups go in, read once, so a
/// key is kept for that folder only, see `key::take_at`.
fn picked_and_root(db: &Database) -> Result<(PathBuf, PathBuf)> {
    let picked =
        super::picked(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    let root = super::root_in(&picked);
    Ok((picked, root))
}

/// Keeps `key`, which the answer brought, for the sync folder as picked at
/// `picked` with its folder `root`, see `key::take_at`, before the requests
/// go, so the other PC never hears of a key this one did not keep, and a
/// store that refuses it may be asked again. Asked again, the folder may
/// have changed, so the key counts only while a key file there names it,
/// else the code ends and says why.
fn keep_answered(
    db: &Database,
    key: FolderKey,
    picked: &Path,
    root: &Path,
) -> Result<Option<JoinStep>> {
    let named = key::key_files(root)
        .files
        .iter()
        .any(|file| file.folder == key.folder() && file.key_check == key.check_hex());
    if !named {
        cancel_code(db);
        return Ok(Some(JoinStep::Ended(
            concat!(
                "The sync folder changed meanwhile. Show a new code on the other ",
                any_device!(),
                " and try again."
            )
            .into(),
        )));
    }
    key::take_at(db, key, picked, root, Reading::Player)?;
    Ok(None)
}

/// Stops waiting for an answer, and takes back the requests from the
/// folder the code was taken for.
pub fn cancel_code(db: &Database) {
    if let Some(joining) = lock(&JOINING).remove(&place(db)) {
        remove_all(&joining.dir, &joining.taken.id);
    }
}

/// Deletes the join files older than `SYNC_JOIN_STALE`, which a PC that
/// went away before it finished left, at any PC's look.
pub(super) fn sweep(root: &Path) {
    let dir = root.join(SYNC_JOIN_DIR);
    let stale = |path: &Path| {
        fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= SYNC_JOIN_STALE)
    };
    for entry in fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) && stale(&entry.path()) {
            remove(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::sealed::tests::encrypted;
    use std::time::Duration;

    use super::super::tests::sync_folder;
    use super::*;
    use crate::backup::testing::Pc;

    fn waiting_pcs() -> (Pc, Pc, PathBuf) {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, _) = encrypted(&laptop);
        sync_folder(&desktop, &laptop.context.app_dir.join("Dropbox"));
        (laptop, desktop, root)
    }

    fn step(db: &Database) -> JoinStep {
        look_at_offer(db).unwrap().unwrap().step
    }

    /// A code the laptop shows, which the desktop typed and the laptop let in.
    fn answered() -> (Pc, Pc, PathBuf) {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        let_in(&laptop.db).unwrap();
        (laptop, desktop, root)
    }

    fn holds_key(pc: &Pc) -> bool {
        matches!(
            key::held(&pc.db, Reading::Player).unwrap(),
            key::Held::Keys(_)
        )
    }

    #[test]
    fn joins_once_let_in() {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        assert_eq!(step(&laptop.db), JoinStep::Waiting);

        desktop.act();
        assert!(take_code(&desktop.db, "ABCD").is_err(), "a typo fails here");
        take_code(&desktop.db, &offered.code.to_lowercase()).unwrap();
        assert_eq!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Waiting
        );

        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        desktop.act();
        assert_eq!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Waiting,
            "no answer before the player lets it in"
        );
        laptop.act();
        assert_eq!(let_in(&laptop.db).unwrap().step, JoinStep::Answered);
        assert_eq!(
            step(&laptop.db),
            JoinStep::Answered,
            "the answer stays while the request does"
        );

        desktop.act();
        assert_eq!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Done
        );
        assert!(holds_key(&desktop));
        assert!(matches!(
            key::access(&desktop.db, &root, Reading::Player).unwrap(),
            Access::Open(_)
        ));
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Done);
        assert_eq!(
            fs::read_dir(root.join(SYNC_JOIN_DIR)).unwrap().count(),
            0,
            "nothing of the join stays"
        );
    }

    #[test]
    fn second_let_in_keeps_answer() {
        let (laptop, _, _) = answered();
        laptop.act();
        assert_eq!(let_in(&laptop.db).unwrap().step, JoinStep::Answered);
        assert_eq!(step(&laptop.db), JoinStep::Answered);
    }

    #[test]
    fn lost_key_ends_code() {
        let (laptop, desktop, _) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        // The keyring lost the key while the player looked at the request.
        key::tests::clear_store(&laptop.db);
        let ended = let_in(&laptop.db).unwrap().step;
        assert!(
            matches!(&ended, JoinStep::Ended(why) if why.contains("has no key")),
            "{ended:?}"
        );
        // A second click says the same.
        assert_eq!(let_in(&laptop.db).unwrap().step, ended);
    }

    #[test]
    fn locked_keyring_keeps_code() {
        let (laptop, desktop, _) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        // The keyring locked since this run read the key.
        key::forget_held(&laptop.db);
        crate::secure_storage::forget_held();
        crate::secure_storage::lock_quietly(true);
        let locked = crate::secure_storage::quietly(|| let_in(&laptop.db));
        crate::secure_storage::lock_quietly(false);
        assert!(
            matches!(locked, Err(VaultimeError::Locked(_))),
            "{locked:?}"
        );
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        assert_eq!(let_in(&laptop.db).unwrap().step, JoinStep::Answered);
    }

    #[test]
    fn newer_folder_ends_code() {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        // A newer Vaultime encrypted the folder meanwhile.
        let keys = root.join(crate::constants::SYNC_KEYS_DIR);
        fs::write(keys.join("newer.json"), r#"{"vaultime_sync_folder":99}"#).unwrap();
        let ended = let_in(&laptop.db).unwrap().step;
        assert!(
            matches!(&ended, JoinStep::Ended(why) if why.contains("newer Vaultime")),
            "{ended:?}"
        );
    }

    #[test]
    fn changed_key_ends_code() {
        let (laptop, desktop, _) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        // The key changed while the player looked at the request.
        super::super::picking::change_key(&laptop.db, false, || Ok(())).unwrap();
        let ended = let_in(&laptop.db).unwrap().step;
        assert!(matches!(ended, JoinStep::Ended(why) if why.contains("changed since")));
        desktop.act();
        assert_eq!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Waiting
        );
    }

    #[test]
    fn let_in_hands_on_newest() {
        let (laptop, desktop) = (Pc::new("laptop"), Pc::new("desktop"));
        let (picked, _) = super::super::picking::tests::shared(&laptop, &desktop);
        let root = super::super::root_in(&picked);
        let keys = root.join(crate::constants::SYNC_KEYS_DIR);
        let newest = |pc: &Pc| match key::access(&pc.db, &root, Reading::Player).unwrap() {
            Access::Open(ring) => ring.newest().clone(),
            _ => panic!("the folder is not open"),
        };
        // Both changed the key at once.
        laptop.act();
        let laptops = super::super::picking::change_key(&laptop.db, false, || Ok(())).unwrap();
        super::super::picking::confirm_recovery_key(&laptop.db, &laptops.check).unwrap();
        let name = newest(&laptop).file_name();
        let aside = laptop.context.app_dir.join("aside.json");
        fs::rename(keys.join(&name), &aside).unwrap();
        desktop.act();
        let desktops = super::super::picking::change_key(&desktop.db, false, || Ok(())).unwrap();
        fs::rename(&aside, keys.join(&name)).unwrap();
        // The laptop shows a code, a tablet takes it, and the laptop took the
        // desktop's key with its recovery key before it lets the tablet in.
        let tablet = Pc::new("tablet");
        sync_folder(&tablet, &picked);
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        tablet.act();
        take_code(&tablet.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        super::super::picking::open_with_recovery(&laptop.db, &desktops.key, || Ok(())).unwrap();
        assert_eq!(newest(&laptop).check_hex(), desktops.check);
        assert_eq!(let_in(&laptop.db).unwrap().step, JoinStep::Answered);
        tablet.act();
        assert_eq!(
            look_for_answer(&tablet.db, || Ok(())).unwrap(),
            JoinStep::Done
        );
        assert_eq!(newest(&tablet).check_hex(), desktops.check);
    }

    #[test]
    fn done_only_on_word() {
        let (laptop, desktop, _) = answered();
        // The desktop gives up, which takes its requests away.
        desktop.act();
        cancel_code(&desktop.db);
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Answered);
        let aged = Instant::now().checked_sub(SYNC_JOIN_CODE).unwrap();
        if let Some(Offer {
            stage: Stage::Answered(_, answered),
            ..
        }) = lock(&OFFERS).get_mut(&place(&laptop.db))
        {
            *answered = aged;
        }
        assert!(matches!(step(&laptop.db), JoinStep::Ended(why) if why.contains("No word came")));
    }

    #[test]
    fn refused_store_not_done() {
        let (laptop, desktop, _) = answered();
        desktop.act();
        crate::secure_storage::fail_next(1, false);
        assert!(look_for_answer(&desktop.db, || Ok(())).is_err());
        assert!(!holds_key(&desktop));
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Answered);

        // Asked again, the store takes it.
        desktop.act();
        assert_eq!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Done
        );
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Done);
    }

    #[test]
    fn retry_checks_folder_again() {
        let (_laptop, desktop, _) = answered();
        desktop.act();
        crate::secure_storage::fail_next(1, false);
        assert!(look_for_answer(&desktop.db, || Ok(())).is_err());
        // Another folder is picked before the store is asked again.
        sync_folder(&desktop, &desktop.context.app_dir.join("Nas"));
        assert!(matches!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Ended(why) if why.contains("changed meanwhile")
        ));
        assert!(!holds_key(&desktop));
    }

    #[test]
    fn garbled_answer_ends_code() {
        let (_laptop, desktop, _) = answered();
        desktop.act();
        for entry in fs::read_dir(root(&desktop.db).unwrap().join(SYNC_JOIN_DIR)).unwrap() {
            let path = entry.unwrap().path();
            if path.to_string_lossy().ends_with(&format!(".{ANSWER}")) {
                fs::write(path, b"not an answer").unwrap();
            }
        }
        assert!(matches!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Ended(why) if why.contains("did not open")
        ));
        assert!(!holds_key(&desktop));
    }

    #[test]
    fn failed_copy_still_done() {
        let (laptop, desktop, _) = answered();
        desktop.act();
        let failed = || Err(VaultimeError::Backup("the disk is full".into()));
        assert_eq!(
            look_for_answer(&desktop.db, failed).unwrap(),
            JoinStep::Done
        );
        assert!(holds_key(&desktop));
        let problem = super::super::publish_problem(&desktop.db).unwrap_or_default();
        assert!(problem.contains("disk is full"), "{problem}");
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Done);
    }

    #[test]
    fn cancel_cleans_its_own_folder() {
        // Each side ends its code after it picked another folder, and takes
        // the files out of the folder the code was for.
        let (_laptop, desktop, root) = answered();
        desktop.act();
        sync_folder(&desktop, &desktop.context.app_dir.join("Nas"));
        cancel_code(&desktop.db);
        assert_eq!(fs::read_dir(root.join(SYNC_JOIN_DIR)).unwrap().count(), 0);
        let (laptop, _desktop, root) = answered();
        laptop.act();
        sync_folder(&laptop, &laptop.context.app_dir.join("Nas"));
        cancel_offer(&laptop.db);
        assert_eq!(fs::read_dir(root.join(SYNC_JOIN_DIR)).unwrap().count(), 0);
    }

    #[test]
    fn failed_answer_ends_code() {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        // The answer's file cannot be written.
        let id = lock(&OFFERS)[&place(&laptop.db)].taken.id.clone();
        let partial = format!(".{id}.{ANSWER}{}", crate::backup::PARTIAL);
        fs::create_dir_all(root.join(SYNC_JOIN_DIR).join(partial)).unwrap();
        let ended = let_in(&laptop.db).unwrap().step;
        assert!(
            matches!(&ended, JoinStep::Ended(why) if why.contains("could not go into")),
            "{ended:?}"
        );
    }

    #[test]
    fn five_bad_requests_end_code() {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        let id = taken(&TypedCode::parse(&offered.code).unwrap()).id;
        let dir = root.join(SYNC_JOIN_DIR);
        fs::create_dir_all(&dir).unwrap();
        // Another code's request never shows here.
        desktop.act();
        take_code(&desktop.db, &TypedCode::new().unwrap().shown()).unwrap();
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Waiting);
        for attempt in 0..PAIRING_CODE_TRIES {
            fs::write(
                dir.join(format!("{id}-1 ({attempt}).{REQUEST}")),
                [attempt as u8; 48],
            )
            .unwrap();
            let now = step(&laptop.db);
            assert_eq!(
                matches!(now, JoinStep::Ended(_)),
                attempt + 1 == PAIRING_CODE_TRIES,
                "{attempt}: {now:?}"
            );
        }
        assert!(files_of(&dir, &id, REQUEST).is_empty());
        assert!(matches!(
            let_in(&laptop.db).unwrap().step,
            JoinStep::Ended(_)
        ));
    }

    #[test]
    fn other_generation_keeps_code() {
        let (laptop, desktop, root) = waiting_pcs();
        // Someone who can write to the folder adds one of a later key.
        let keys = root.join(crate::constants::SYNC_KEYS_DIR);
        let file = key::key_files(&root).files.remove(0);
        let mut json = serde_json::to_value(&file).unwrap();
        json["generation"] = 2.into();
        json["previous"] = serde_json::json!({"key": "01", "by": "01", "check": "00"});
        let name = format!("{:06}-{}.json", 2, file.key_check);
        fs::write(keys.join(name), serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(key::key_files(&root).files.len(), 2);

        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        let id = taken(&TypedCode::parse(&offered.code).unwrap()).id;
        let dir = root.join(SYNC_JOIN_DIR);
        assert_eq!(files_of(&dir, &id, REQUEST).len(), 2);
        assert_eq!(files_of(&dir, &requests_of(&id, 1), REQUEST).len(), 1);
        laptop.act();
        assert_eq!(step(&laptop.db), JoinStep::Asking);
        let_in(&laptop.db).unwrap();
        desktop.act();
        assert_eq!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Done
        );
        assert!(holds_key(&desktop));
    }

    #[test]
    fn two_good_requests_end_code() {
        let (laptop, desktop, root) = waiting_pcs();
        let attic = Pc::new("attic");
        sync_folder(&attic, &laptop.context.app_dir.join("Dropbox"));
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        // The attic writes the same name, so a sync service keeps both.
        let id = taken(&TypedCode::parse(&offered.code).unwrap()).id;
        let dir = root.join(SYNC_JOIN_DIR);
        let first = dir.join(format!("{id}-1.{REQUEST}"));
        let kept = fs::read(&first).unwrap();
        attic.act();
        take_code(&attic.db, &offered.code).unwrap();
        fs::write(
            dir.join(format!("{id}-1 (conflicted copy).{REQUEST}")),
            kept,
        )
        .unwrap();
        laptop.act();
        assert!(matches!(step(&laptop.db), JoinStep::Ended(why) if why.contains("More than one")));
        desktop.act();
        assert!(matches!(
            look_for_answer(&desktop.db, || Ok(())).unwrap(),
            JoinStep::Waiting
        ));
        assert!(!holds_key(&desktop));
    }

    #[test]
    fn code_expires_and_files_go() {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        let aged = Instant::now().checked_sub(SYNC_JOIN_CODE).unwrap();
        lock(&OFFERS).get_mut(&place(&laptop.db)).unwrap().made = aged;
        lock(&JOINING).get_mut(&place(&desktop.db)).unwrap().made = aged;
        laptop.act();
        assert!(matches!(step(&laptop.db), JoinStep::Ended(why) if why.contains("ran out")));
        desktop.act();
        assert!(
            matches!(look_for_answer(&desktop.db, || Ok(())).unwrap(), JoinStep::Ended(why) if why.contains("No answer came"))
        );

        // One a PC left behind goes after a day, a fresh one stays.
        let dir = root.join(SYNC_JOIN_DIR);
        let left = dir.join(format!("{}.{REQUEST}", "0".repeat(32)));
        fs::write(&left, b"left").unwrap();
        let fresh = dir.join(format!("{}.{REQUEST}", "1".repeat(32)));
        fs::write(&fresh, b"fresh").unwrap();
        let old = SystemTime::now() - SYNC_JOIN_STALE - Duration::from_secs(1);
        fs::File::options()
            .write(true)
            .open(&left)
            .unwrap()
            .set_modified(old)
            .unwrap();
        sweep(&root);
        assert!(!left.exists() && fresh.exists());
    }

    #[test]
    fn leaked_code_opens_no_answer() {
        let (laptop, desktop, root) = waiting_pcs();
        laptop.act();
        let offered = offer(&laptop.db).unwrap();
        desktop.act();
        take_code(&desktop.db, &offered.code).unwrap();
        laptop.act();
        step(&laptop.db);
        let_in(&laptop.db).unwrap();
        let id = taken(&TypedCode::parse(&offered.code).unwrap()).id;
        let dir = root.join(SYNC_JOIN_DIR);
        let request = fs::read(dir.join(format!("{id}-1.{REQUEST}"))).unwrap();
        let answer = fs::read(dir.join(format!("{id}.{ANSWER}"))).unwrap();

        // Whoever holds both files and the code still lacks both one-time keys.
        let file = key::key_files(&root).files.remove(0);
        let leaked = taken(&TypedCode::parse(&offered.code).unwrap());
        let prologue = prologue(&file.folder, file.generation);
        let mut replayed = builder(&leaked.psk, prologue.as_bytes())
            .unwrap()
            .build_initiator()
            .unwrap();
        let mut message = vec![0; MESSAGE_BYTES];
        replayed.write_message(&[], &mut message).unwrap();
        let mut payload = vec![0; MESSAGE_BYTES];
        assert!(replayed.read_message(&answer, &mut payload).is_err());
        let mut responder = builder(&leaked.psk, prologue.as_bytes())
            .unwrap()
            .build_responder()
            .unwrap();
        responder.read_message(&request, &mut payload).unwrap();
        assert!(responder.read_message(&answer, &mut payload).is_err());
        let held = match key::held(&laptop.db, Reading::Player).unwrap() {
            key::Held::Keys(keys) => keys[0].secret().to_vec(),
            _ => Vec::new(),
        };
        assert!(
            !answer
                .windows(held.len())
                .any(|window| window == held.as_slice())
        );
    }
}
