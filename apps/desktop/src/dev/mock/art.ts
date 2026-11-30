// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Sample art the preview draws on canvases, for the cover crop and the covers.

import type { ArtworkSource, CropRect } from "@/lib/types";

// Cover crop on a game page. ?cover=add picks a wide sample logo, see-through
// unless ?art=photo picks an opaque landscape, and ?cover=adjust frames the
// cover in use (with ?mock=covers). ?save=1 then presses "Use as cover".
// Saving draws the crop the way the core cuts it.
export interface MockArt {
  image: CanvasImageSource;
  width: number;
  height: number;
  source: ArtworkSource;
}

export function canvas(width: number, height: number) {
  const element = document.createElement("canvas");
  element.width = width;
  element.height = height;
  return { element, context: element.getContext("2d")! };
}

export function sampleArt(photo: boolean): MockArt {
  const { element, context } = canvas(1600, photo ? 900 : 520);
  if (photo) {
    const sky = context.createLinearGradient(0, 0, 0, 900);
    sky.addColorStop(0, "#2b3f6b");
    sky.addColorStop(0.6, "#d9825b");
    context.fillStyle = sky;
    context.fillRect(0, 0, 1600, 900);
    context.fillStyle = "#f4d58d";
    context.beginPath();
    context.arc(1050, 520, 90, 0, Math.PI * 2);
    context.fill();
    context.fillStyle = "#1d2236";
    context.beginPath();
    context.moveTo(0, 900);
    context.lineTo(0, 600);
    context.lineTo(380, 380);
    context.lineTo(720, 640);
    context.lineTo(1100, 420);
    context.lineTo(1600, 700);
    context.lineTo(1600, 900);
    context.fill();
  } else {
    context.fillStyle = "#e8d6a6";
    context.font = "600 210px Georgia, serif";
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText("ELDEN RING", 800, 270);
    context.fillRect(260, 420, 1080, 6);
  }
  return mockArt(element, element.width, element.height, photo);
}

export function mockArt(image: CanvasImageSource, width: number, height: number, opaque: boolean, crop: CropRect | null = null): MockArt {
  const preview = canvas(width, height);
  preview.context.drawImage(image, 0, 0, width, height);
  const backdrop = canvas(90, 120);
  if (opaque) {
    const scale = Math.max(90 / width, 120 / height);
    backdrop.context.filter = "blur(3px) brightness(0.45)";
    backdrop.context.drawImage(image, (90 - width * scale) / 2, (120 - height * scale) / 2, width * scale, height * scale);
  } else {
    backdrop.context.fillStyle = "#26200f";
    backdrop.context.fillRect(0, 0, 90, 120);
  }
  return {
    image,
    width,
    height,
    source: {
      preview_data_url: preview.element.toDataURL(opaque ? "image/jpeg" : "image/png"),
      backdrop_data_url: backdrop.element.toDataURL("image/jpeg"),
      width,
      height,
      from_original: true,
      crop,
    },
  };
}

export function drawCover(art: MockArt, crop: CropRect): string {
  const { element, context } = canvas(360, 480);
  const backdrop = new Image();
  backdrop.src = art.source.backdrop_data_url;
  context.imageSmoothingQuality = "high";
  context.drawImage(backdrop, 0, 0, 360, 480);
  const scale = 360 / (crop.width * art.width);
  context.drawImage(art.image, -crop.x * art.width * scale, -crop.y * art.height * scale, art.width * scale, art.height * scale);
  return element.toDataURL("image/jpeg");
}

/** A plain poster with a word on it, for sample covers. */
export function posterArt(ground: string, ink: string, word: string): MockArt {
  const { element, context } = canvas(600, 900);
  context.fillStyle = ground;
  context.fillRect(0, 0, 600, 900);
  context.fillStyle = ink;
  context.font = "700 96px system-ui, sans-serif";
  context.textAlign = "center";
  context.fillText(word, 300, 760);
  return mockArt(element, 600, 900, true);
}

/** A sample image as the core sends it, the thumbnail the image itself. */
export function shownAt(src: string) {
  return { image_url: src, thumb_url: src };
}
