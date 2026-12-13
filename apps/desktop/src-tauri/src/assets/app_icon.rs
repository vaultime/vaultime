// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Covers of phone games made from their app icons, the first art a phone
//! game has.

use std::fs;
use std::path::Path;

use image::imageops::{self, FilterType};
use image::{DynamicImage, RgbaImage};
use sha2::{Digest, Sha256};

use super::AssetManager;
use crate::constants::{
    APP_ICON_SOURCE, COVER_HEIGHT_PX, COVER_WIDTH_PX, ICON_COVER_DIM_PERCENT, ICON_COVER_ICON_PX,
    ICON_COVER_WASH_PX,
};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};

/// A cover made from a square app icon: the icon in the middle of a wash of
/// its own colors, dimmed so the icon stands out.
pub fn icon_cover(icon: &DynamicImage) -> RgbaImage {
    let wash_height = (ICON_COVER_WASH_PX * COVER_HEIGHT_PX / COVER_WIDTH_PX).max(1);
    let mut cover = icon
        .resize_exact(ICON_COVER_WASH_PX, wash_height, FilterType::Triangle)
        .resize_exact(COVER_WIDTH_PX, COVER_HEIGHT_PX, FilterType::Triangle)
        .to_rgba8();
    for pixel in cover.pixels_mut() {
        // Clear parts of the icon wash to black, the rest is dimmed.
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            let lit = u32::from(*channel) * alpha / 255 * ICON_COVER_DIM_PERCENT / 100;
            *channel = u8::try_from(lit).unwrap_or(u8::MAX);
        }
        pixel[3] = u8::MAX;
    }
    let mark = icon
        .resize(ICON_COVER_ICON_PX, ICON_COVER_ICON_PX, FilterType::Lanczos3)
        .to_rgba8();
    let x = (COVER_WIDTH_PX - mark.width()) / 2;
    let y = (COVER_HEIGHT_PX - mark.height()) / 2;
    imageops::overlay(&mut cover, &mark, i64::from(x), i64::from(y));
    cover
}

/// Makes a cover from the app icon `png` of the game of `package`, keeps it
/// in `folder` as the file the art came from and adds it as a cover of the
/// game.
pub fn add_icon_cover(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
    folder: &Path,
    package: &str,
    png: &[u8],
) -> Result<()> {
    let icon = image::load_from_memory(png)
        .map_err(|error| VaultimeError::Asset(format!("the app icon does not read: {error}")))?;
    let cover = DynamicImage::ImageRgba8(icon_cover(&icon));
    fs::create_dir_all(folder).map_err(|error| {
        VaultimeError::Asset(format!("could not create {}: {error}", folder.display()))
    })?;
    let path = folder.join(format!("{}.png", file_name(package)));
    cover
        .save(&path)
        .map_err(|error| VaultimeError::Asset(format!("the cover does not save: {error}")))?;
    super::add_cover(
        db,
        asset_manager,
        game_id,
        &path.to_string_lossy(),
        None,
        APP_ICON_SOURCE,
    )
}

/// The package as a file name, as Android names them, or its hash for one
/// that holds anything else.
fn file_name(package: &str) -> String {
    let plain = !package.is_empty()
        && package
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == '.' || char == '_')
        && super::is_plain_name(package);
    if plain {
        package.to_owned()
    } else {
        crate::hex::encode(&Sha256::digest(package.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn icon_centered_on_dimmed_wash() {
        // The wash around the icon takes the icon's own colors.
        let icon =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(192, 192, Rgba([200, 40, 80, 255])));
        let cover = icon_cover(&icon);
        assert_eq!(cover.dimensions(), (COVER_WIDTH_PX, COVER_HEIGHT_PX));
        let middle = cover.get_pixel(COVER_WIDTH_PX / 2, COVER_HEIGHT_PX / 2);
        assert_eq!(middle.0, [200, 40, 80, 255]);
        let corner = cover.get_pixel(2, 2);
        assert!(
            corner[0] < 200 && corner[0] > 0 && corner[3] == 255,
            "{corner:?}"
        );
    }

    #[test]
    fn package_names_become_file_names() {
        // A name that could leave the folder or is empty becomes a hash.
        assert_eq!(file_name("com.example.game"), "com.example.game");
        assert_eq!(file_name("../escape").len(), 64);
        assert_eq!(file_name("").len(), 64);
    }
}
