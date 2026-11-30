// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useId } from "react";
import { cn } from "@/lib/utils";

/** Clock hands at five past eleven form a V inside a rounded vault frame. The
 * view box ends at the outer edge of the frame, so the mark has no margin. A
 * ring cut out of the hands around the pivot sets it apart from them, even
 * where the accent is a grey close to the text color. */
export function LogoMark({
  className,
  pivotClassName = "fill-accent",
}: {
  className?: string;
  pivotClassName?: string;
}) {
  // React's ids carry colons, which url() does not take.
  const gap = `pivot-gap-${useId().replace(/[^\w-]/g, "")}`;
  return (
    <svg viewBox="4.75 4.75 54.5 54.5" fill="none" aria-hidden="true" className={className}>
      {/* A mask keeps what it draws white and cuts what it draws black. */}
      <mask id={gap} maskUnits="userSpaceOnUse" x="0" y="0" width="64" height="64">
        <rect width="64" height="64" fill="white" />
        <circle cx="32" cy="32.5" r="5" fill="black" />
      </mask>
      <g mask={`url(#${gap})`}>
        <rect x="7" y="7" width="50" height="50" rx="15" stroke="currentColor" strokeWidth="4.5" />
        <path
          d="M25.5 21.3L32 32.5L41 17"
          stroke="currentColor"
          strokeWidth="6.5"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path d="M32 44.5v3.5" stroke="currentColor" strokeWidth="4.5" strokeLinecap="round" />
      </g>
      <circle cx="32" cy="32.5" r="3.4" className={pivotClassName} />
    </svg>
  );
}

/** In the accent, with the pivot in the text color, as the icons of the window show it. */
export function Logo({ className }: { className?: string }) {
  return (
    <span className={cn("inline-flex items-center gap-2 text-accent transition-colors duration-500", className)}>
      <LogoMark className="size-[22px] shrink-0" pivotClassName="fill-text" />
      <span
        className="font-wordmark text-[19.5px] leading-none"
        data-layout-allow="near-miss, tiny-text -- the word is drawn as part of the logo, so it keeps its size as a phone's text grows, and the mark, wider than the icons beside the labels, lines up with them, so the word starts a little after the labels"
      >
        Vaultime
      </span>
    </span>
  );
}
