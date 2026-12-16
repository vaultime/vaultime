// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The documents plugin of the Android app. Android's file picker hands
//! over a `content://` address, never a path, so the core writes and reads
//! files in a folder of the app's cache, and the Kotlin side copies them to
//! or from the document the player picked.

use std::fs;
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime, Wry};

use crate::assets::is_plain_name;
use crate::commands::on_blocking_pool;
use crate::constants::DOCUMENTS_CACHE_DIR;
use crate::error::{Result, VaultimeError};
use crate::picked::{DocumentCopy, UNNAMED, staged_in, staged_name};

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

/// What the Kotlin side answers after a copy.
#[derive(Deserialize)]
struct Copied {
    #[serde(default)]
    name: Option<String>,
    /// The picture became a PNG.
    #[serde(default)]
    png: bool,
}

/// A file the page picked to open, staged for the core.
#[derive(Serialize)]
pub struct OpenedDocument {
    path: String,
    name: String,
}

impl Documents {
    fn copy(&self, command: &str, copy: DocumentCopy) -> Result<Copied> {
        self.0
            .run_mobile_plugin::<Copied>(command, copy)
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
pub(crate) fn staged_folder<R: Runtime>(app: &AppHandle<R>, path: &str) -> Result<PathBuf> {
    staged_in(&documents_dir(app)?, Path::new(path))
        .ok_or_else(|| VaultimeError::Invalid("this is not a file Vaultime staged".into()))
}

fn discard(folder: &Path) {
    if let Err(error) = fs::remove_dir_all(folder) {
        log::warn!("could not remove {}: {error}", folder.display());
    }
}

/// A fresh file in the cache for the core to write, named `name`.
#[tauri::command]
pub async fn stage_document(app: AppHandle, name: String) -> Result<String> {
    on_blocking_pool(move || Ok(stage(&app, &name)?.to_string_lossy().into_owned())).await
}

/// Copies the staged file at `path` into the document at `uri` the player
/// picked to save to, removes it, and says the document's name.
#[tauri::command]
pub async fn save_document(app: AppHandle, uri: String, path: String) -> Result<String> {
    on_blocking_pool(move || {
        let documents = app.state::<Documents>();
        let folder = staged_folder(&app, &path)?;
        let path = Path::new(&path);
        let saved = documents.copy("saveTo", DocumentCopy::file(&uri, path));
        discard(&folder);
        let fallback = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        Ok(saved?.name.or(fallback).unwrap_or_else(|| UNNAMED.into()))
    })
    .await
}

/// Copies the document at `uri` the player picked to open into a staged
/// file for the core. A `picture` comes as the core reads one: no larger
/// than it reads, and a photo it cannot read, like HEIC, turned into PNG.
#[tauri::command]
pub async fn open_document(app: AppHandle, uri: String, picture: bool) -> Result<OpenedDocument> {
    on_blocking_pool(move || {
        let documents = app.state::<Documents>();
        let path = stage(&app, UNNAMED)?;
        let copied = if picture {
            documents.copy("openPictureFrom", DocumentCopy::picture(&uri, &path))
        } else {
            documents.copy("openFrom", DocumentCopy::file(&uri, &path))
        };
        match copied {
            Ok(copied) => {
                let name = copied.name.unwrap_or_else(|| UNNAMED.into());
                // Under the document's own name, which the history of backups
                // shows, while the page keeps the name the player picked.
                let named = path.with_file_name(staged_name(&name, copied.png));
                let path = if named == path || fs::rename(&path, &named).is_err() {
                    path
                } else {
                    named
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
    })
    .await
}

/// Removes a staged file once the core is done with it.
#[tauri::command]
pub async fn discard_document(app: AppHandle, path: String) -> Result<()> {
    on_blocking_pool(move || {
        discard(&staged_folder(&app, &path)?);
        Ok(())
    })
    .await
}

/// Removes the document at `uri` the player picked to save to while it is
/// still empty, so a save that failed leaves no file named like one.
#[tauri::command]
pub async fn remove_unsaved_document(app: AppHandle, uri: String) -> Result<()> {
    on_blocking_pool(move || {
        #[derive(Serialize)]
        struct Picked<'a> {
            uri: &'a str,
        }
        let documents = app.state::<Documents>();
        documents
            .0
            .run_mobile_plugin::<IgnoredAny>("removeUnsaved", Picked { uri: &uri })
            .map(|_| ())
            .map_err(|error| VaultimeError::Invalid(error.to_string()))
    })
    .await
}
