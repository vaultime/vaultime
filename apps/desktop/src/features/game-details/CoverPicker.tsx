// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { Crop, ImagePlus, Loader2, RefreshCw, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { CoverCropDialog, type CropTarget } from "@/features/game-details/CoverCropDialog";
import { ARTWORK_DIALOG_EXTENSIONS, PLAYER_ARTWORK_SOURCE } from "@/lib/constants";
import { CAN, DEVICE, type OpenedFile, PHONE, openFile } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { GameAssetView } from "@/lib/types";
import { cn, describeError } from "@/lib/utils";
import { AsideSection } from "./Aside";

/** What the picker offers for a cover: on a phone any image, as Android names it. */
const IMAGE_FILES = [{ name: "Images", extensions: PHONE ? ["image/*"] : ARTWORK_DIALOG_EXTENSIONS }];

/** The last part of a path, on Windows or Linux. */
function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/** The game's cover images: the one in use, the ones to pick from, and adding or framing one. */
export function CoverPicker({
  gameId,
  gameTitle,
  assets,
  onChanged,
  scannable = true,
  foreign = false,
}: {
  gameId: string;
  gameTitle: string;
  assets: GameAssetView[];
  onChanged: (assets: GameAssetView[]) => void;
  /** False for a game with no folder on this PC, like one of another PC or a phone's app. */
  scannable?: boolean;
  /** A game of another PC, whose images came with its sessions. */
  foreign?: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cropTarget, setCropTarget] = useState<CropTarget | null>(null);
  // An image picked on a phone is a copy in the cache until its frame is saved.
  const opened = useRef<OpenedFile | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  // The delete button that asked, and the buttons under the images, which take the focus after.
  const asker = useRef<HTMLElement | null>(null);
  const buttons = useRef<HTMLDivElement>(null);
  const withPreview = assets.filter((asset) => asset.thumb_url);
  const inUse = withPreview.find((asset) => asset.is_preferred);
  const added = withPreview.filter((asset) => asset.source === PLAYER_ARTWORK_SOURCE);
  const found = withPreview.filter((asset) => asset.source !== PLAYER_ARTWORK_SOURCE);
  const toDelete = withPreview.find((asset) => asset.id === deleting);

  async function run(task: () => Promise<GameAssetView[] | null>, failure: string) {
    try {
      setBusy(true);
      setError(null);
      const next = await task();
      if (next) onChanged(next);
    } catch (taskError) {
      setError(`${failure}: ${describeError(taskError)}`);
    } finally {
      setBusy(false);
    }
  }

  const rescan = () => run(() => api.scanGameAssets(gameId), "The scan failed");
  const choose = (assetId: string) =>
    run(async () => {
      await api.setPreferredGameAsset(gameId, assetId);
      return api.listGameAssets(gameId);
    }, "Could not use that image");
  const release = () => {
    void opened.current?.release();
    opened.current = null;
  };
  const addImage = () =>
    run(async () => {
      const file = await openFile({ title: "Choose a cover image", filters: IMAGE_FILES });
      if (!file) return null;
      release();
      opened.current = file;
      const source = await api.openArtworkFile(file.path).catch((openError: unknown) => {
        release();
        throw openError;
      });
      setCropTarget({
        source,
        label: fileName(file.name),
        save: (crop) => api.importGameAsset(gameId, file.path, crop),
      });
      return null;
    }, "Could not open the image");
  const adjust = (asset: GameAssetView) =>
    run(async () => {
      const source = await api.openGameAssetSource(gameId, asset.id);
      setCropTarget({
        source,
        label: source.from_original ? fileName(asset.file_path) : "The cover as it is now",
        save: (crop) => api.cropGameAsset(gameId, asset.id, crop),
      });
      return null;
    }, "Could not open the cover");
  const askDelete = (assetId: string) => {
    asker.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setDeleting(assetId);
  };
  const closeConfirm = () => {
    flushSync(() => setDeleting(null));
    (asker.current?.isConnected ? asker.current : buttons.current?.querySelector("button"))?.focus();
  };
  const remove = async (asset: GameAssetView) => {
    let removed = false;
    await run(async () => {
      const next = await api.deleteGameAsset(gameId, asset.id);
      removed = true;
      return next;
    }, "Could not delete the image");
    if (removed) closeConfirm();
  };

  return (
    <AsideSection title="Cover">
      {withPreview.length === 0 ? (
        <p className="text-ui text-faint">
          {!CAN.saveFiles
            ? "No artwork yet."
            : scannable
              ? "No artwork yet. Scan the game folder or add an image."
              : "No artwork yet. Add an image."}
        </p>
      ) : (
        <div className="flex flex-col gap-4">
          <CoverGroup
            title="Added by you"
            empty={CAN.saveFiles ? "None yet. Add an image to frame it yourself." : "None yet."}
            noun="your image"
            assets={added}
            busy={busy}
            deleting={deleting}
            onChoose={choose}
            onDelete={askDelete}
          />
          <CoverGroup
            title={foreign ? "Came with its sessions" : `Found on this ${DEVICE}`}
            empty={
              foreign ? "None came along." : scannable ? "Nothing found. Scan the folder to look again." : "Nothing found."
            }
            noun="found image"
            assets={found}
            busy={busy}
            deleting={deleting}
            onChoose={choose}
            onDelete={askDelete}
          />
        </div>
      )}
      {toDelete && (
        <DeleteCoverConfirm
          asset={toDelete}
          scannable={scannable}
          busy={busy}
          onDelete={() => void remove(toDelete)}
          onKeep={closeConfirm}
        />
      )}
      <div ref={buttons} className="mt-3 flex flex-wrap gap-2">
        {scannable && (
          <Button variant="outline" size="sm" onClick={rescan} disabled={busy}>
            {busy ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
            Scan folder
          </Button>
        )}
        {CAN.saveFiles && (
          <Button variant="outline" size="sm" onClick={addImage} disabled={busy}>
            <ImagePlus className="size-3.5" />
            Add image
          </Button>
        )}
        {inUse && (
          <Button variant="outline" size="sm" onClick={() => adjust(inUse)} disabled={busy}>
            <Crop className="size-3.5" />
            Adjust
          </Button>
        )}
      </div>
      {error && (
        <p role="alert" className="mt-2.5 text-ui text-amber">
          {error}
        </p>
      )}
      <CoverCropDialog
        gameTitle={gameTitle}
        target={cropTarget}
        onClose={() => {
          setCropTarget(null);
          release();
        }}
        onSaved={onChanged}
      />
    </AsideSection>
  );
}

/** One group of cover images, each with a button to use it and one to delete it. */
function CoverGroup({
  title,
  empty,
  noun,
  assets,
  busy,
  deleting,
  onChoose,
  onDelete,
}: {
  title: string;
  empty: string;
  /** How the buttons name an image, like "your image 2". */
  noun: string;
  assets: GameAssetView[];
  busy: boolean;
  deleting: string | null;
  onChoose: (assetId: string) => void;
  onDelete: (assetId: string) => void;
}) {
  return (
    <div>
      <div className="mb-2 flex items-baseline gap-2 text-ui">
        <span className="text-soft">{title}</span>
        <span className="text-faint tabular-nums">{assets.length}</span>
      </div>
      {assets.length === 0 ? (
        <p className="text-ui text-faint">{empty}</p>
      ) : (
        <div className="flex flex-wrap gap-2.5">
          {assets.map((asset, index) => {
            const name = `${noun} ${index + 1}`;
            const marked = asset.id === deleting;
            return (
              <div key={asset.id} className="group relative">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onChoose(asset.id)}
                  aria-pressed={asset.is_preferred}
                  aria-label={`Use ${name}${asset.is_preferred ? ", in use" : ""}`}
                  className={cn(
                    "block h-24 w-[72px] overflow-hidden rounded-[5px] border transition focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:outline-none",
                    asset.is_preferred ? "border-2 border-text" : "border-rule opacity-70 hover:opacity-100",
                    marked && "border-destructive opacity-100",
                  )}
                >
                  <img src={asset.thumb_url ?? undefined} alt="" className="size-full object-cover" />
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onDelete(asset.id)}
                  aria-label={`Delete ${name}`}
                  className={cn(
                    "absolute -top-1.5 -right-1.5 flex size-5 items-center justify-center rounded-full border border-hairline-strong bg-surface text-soft opacity-0 transition group-hover:opacity-100 hover:text-destructive focus-visible:opacity-100 pointer-coarse:opacity-100 focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:outline-none",
                    marked && "border-destructive text-destructive opacity-100",
                  )}
                >
                  <X className="size-3" />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

/** Asks before an image goes, in the section rather than a dialog. */
function DeleteCoverConfirm({
  asset,
  scannable,
  busy,
  onDelete,
  onKeep,
}: {
  asset: GameAssetView;
  scannable: boolean;
  busy: boolean;
  onDelete: () => void;
  onKeep: () => void;
}) {
  const keep = useRef<HTMLButtonElement>(null);
  // The safe answer has the focus, so Enter keeps the image.
  useEffect(() => keep.current?.focus(), [asset.id]);
  const found = scannable && asset.source !== PLAYER_ARTWORK_SOURCE;

  return (
    // eslint-disable-next-line jsx-a11y-x/no-noninteractive-element-interactions -- Escape on either button keeps the image
    <div
      role="group"
      aria-label="Delete this image?"
      className="mt-3 border-t border-rule pt-3"
      onKeyDown={(event) => {
        if (event.key === "Escape") onKeep();
      }}
    >
      <p className="text-ui leading-relaxed text-soft">
        Delete this image from Vaultime? The file it came from stays where it is.
        {asset.is_preferred && " The next image becomes the cover."}
        {found && " Scan folder finds it again."}
      </p>
      <div className="mt-2.5 flex gap-2">
        <Button variant="destructive" size="sm" onClick={onDelete} disabled={busy}>
          <Trash2 className="size-3.5" />
          Delete
        </Button>
        <Button ref={keep} variant="ghost" size="sm" onClick={onKeep} disabled={busy}>
          Keep it
        </Button>
      </div>
    </div>
  );
}

