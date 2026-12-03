// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { ImageIcon } from "lucide-react";
import { formatClockTime } from "@/lib/time";
import type { SessionScreenshots } from "@/lib/types";
import { numberWords } from "@/lib/words";

/**
 * The Steam screenshots of a session in small, oldest first, each opening
 * the viewer. Three share a line, smaller where the line is narrow.
 */
export function ScreenshotStrip({
  screenshots,
  onOpen,
}: {
  screenshots: SessionScreenshots;
  onOpen: (index: number) => void;
}) {
  const more = screenshots.total - screenshots.shots.length;
  return (
    <div className="mt-2.5 flex flex-wrap items-center gap-2">
      <ul aria-label="Screenshots from this session" className="grid w-full max-w-[18.5rem] grid-cols-3 gap-2">
        {screenshots.shots.map((shot, index) => (
          <li key={shot.file}>
            <button
              type="button"
              aria-label={`Screenshot from ${formatClockTime(new Date(shot.taken_at_ms))}`}
              onClick={() => onOpen(index)}
              // The picture keeps to the corners itself, as a button that clips would clip the box that takes a touch.
              className="block w-full cursor-pointer rounded-md border border-glint/5 transition-[border-color] hover:border-hairline-strong focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
            >
              {shot.thumbnail ? (
                <img src={shot.thumbnail} alt="" className="aspect-video w-full rounded-[calc(var(--radius-md)-1px)] object-cover" />
              ) : (
                <span className="flex aspect-video w-full items-center justify-center rounded-[calc(var(--radius-md)-1px)] bg-raised text-faint">
                  <ImageIcon className="size-4" aria-hidden="true" />
                </span>
              )}
            </button>
          </li>
        ))}
      </ul>
      {more > 0 && <span className="text-xs text-faint">and {numberWords(more)} more</span>}
    </div>
  );
}
