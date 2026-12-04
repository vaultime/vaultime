// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The documents plugin of the Android app. Android's file picker hands
//! over a `content://` address, never a path, so the core writes and reads
//! files in a folder of the app's cache, and the Kotlin side copies them to
//! or from the document the player picked.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime, State, Wry};

use crate::assets::is_plain_name;
use crate::backup::BACKUP_MANIFEST_FILE;
use crate::constants::{DOCUMENTS_CACHE_DIR, OPENED_DOCUMENT_MAX_BYTES};
use crate::error::{Result, VaultimeError};

/// The name a staged file takes when the page offers none that fits.
const UNNAMED: &str = "document";

/// The Kotlin side of the plugin.
pub(crate) struct Documents(PluginHandle<Wry>);

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("documents")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(Documents(
                api.register_android_plugin("org.vaultime.app", "DocumentsPlugin")?,
            ));
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

/// A staged file and the document the player picked.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Copy<'a> {
    uri: &'a str,
    path: &'a Path,
    max_bytes: u64,
}

/// What the Kotlin side answers after a copy.
#[derive(Deserialize)]
struct Copied {
    #[serde(default)]
    name: Option<String>,
}

/// A file the page picked to open, staged for the core.
#[derive(Serialize)]
pub struct OpenedDocument {
    path: String,
    name: String,
}

impl Documents {
    fn copy(&self, command: &str, uri: &str, path: &Path) -> Result<Option<String>> {
        let copy = Copy {
            uri,
            path,
            max_bytes: OPENED_DOCUMENT_MAX_BYTES,
        };
        self.0
            .run_mobile_plugin::<Copied>(command, copy)
            .map(|copied| copied.name)
            .map_err(|error| VaultimeError::Invalid(error.to_string()))
    }
}

/// The folder staged files live in, which every start clears.
fn documents_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    app.path()
        .app_cache_dir()
        .map(|cache| cache.join(DOCUMENTS_CACHE_DIR))
        .map_err(|error| VaultimeError::Invalid(format!("no cache folder: {error}")))
}

/// Clears the files an earlier run left staged.
pub(crate) fn sweep<R: Runtime>(app: &AppHandle<R>) {
    if let Ok(dir) = documents_dir(app)
        && dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        log::warn!("could not clear {}: {error}", dir.display());
    }
}

/// A new file named `name` in a folder of its own among the staged files.
fn stage<R: Runtime>(app: &AppHandle<R>, name: &str) -> Result<PathBuf> {
    let folder = documents_dir(app)?.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&folder)
        .map_err(|error| VaultimeError::Invalid(format!("could not stage the file: {error}")))?;
    Ok(folder.join(if is_plain_name(name) { name } else { UNNAMED }))
}

/// The folder of the staged file at `path`, never a path outside the staged
/// files, so the page cannot hand out other files of the app.
fn staged_folder<R: Runtime>(app: &AppHandle<R>, path: &str) -> Result<PathBuf> {
    let root = documents_dir(app)?;
    let path = Path::new(path);
    let staged = path.strip_prefix(&root).is_ok_and(|rest| {
        rest.components().count() == 2
            && rest
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
    });
    match path.parent() {
        Some(folder) if staged => Ok(folder.to_path_buf()),
        _ => Err(VaultimeError::Invalid(
            "this is not a file Vaultime staged".into(),
        )),
    }
}

fn discard(folder: &Path) {
    if let Err(error) = fs::remove_dir_all(folder) {
        log::warn!("could not remove {}: {error}", folder.display());
    }
}

/// A fresh file in the cache for the core to write, named `name`.
#[tauri::command(async)]
pub fn stage_document(app: AppHandle, name: String) -> Result<String> {
    Ok(stage(&app, &name)?.to_string_lossy().into_owned())
}

/// Copies the staged file at `path` into the document at `uri` the player
/// picked to save to, removes it, and says the document's name.
#[tauri::command(async)]
pub fn save_document(
    app: AppHandle,
    documents: State<'_, Documents>,
    uri: String,
    path: String,
) -> Result<String> {
    let folder = staged_folder(&app, &path)?;
    let path = Path::new(&path);
    let saved = documents.copy("saveTo", &uri, path);
    discard(&folder);
    let fallback = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    Ok(saved?.or(fallback).unwrap_or_else(|| UNNAMED.into()))
}

/// Copies the document at `uri` the player picked to open into a staged
/// file for the core.
#[tauri::command(async)]
pub fn open_document(
    app: AppHandle,
    documents: State<'_, Documents>,
    uri: String,
) -> Result<OpenedDocument> {
    let path = stage(&app, UNNAMED)?;
    match documents.copy("openFrom", &uri, &path) {
        Ok(name) => {
            let name = name.unwrap_or_else(|| UNNAMED.into());
            // Under the document's own name, which the history of backups
            // shows, though never as the manifest of a backup folder.
            let named = path.with_file_name(&name);
            let path = if is_plain_name(&name)
                && name != BACKUP_MANIFEST_FILE
                && fs::rename(&path, &named).is_ok()
            {
                named
            } else {
                path
            };
            Ok(OpenedDocument {
                path: path.to_string_lossy().into_owned(),
                name,
            })
        }
        Err(error) => {
            if let Some(folder) = path.parent() {
                discard(folder);
            }
            Err(error)
        }
    }
}

/// Removes a staged file once the core is done with it.
#[tauri::command(async)]
pub fn discard_document(app: AppHandle, path: String) -> Result<()> {
    discard(&staged_folder(&app, &path)?);
    Ok(())
}

/// Removes the document at `uri` the player picked to save to while it is
/// still empty, so a save that failed leaves no file named like one.
#[tauri::command(async)]
pub fn remove_unsaved_document(documents: State<'_, Documents>, uri: String) -> Result<()> {
    #[derive(Serialize)]
    struct Picked<'a> {
        uri: &'a str,
    }
    documents
        .0
        .run_mobile_plugin::<IgnoredAny>("removeUnsaved", Picked { uri: &uri })
        .map(|_| ())
        .map_err(|error| VaultimeError::Invalid(error.to_string()))
}
