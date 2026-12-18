// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Check, ChevronDown } from "lucide-react";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { compareTitles } from "@/lib/game-sort";
import type { Game } from "@/lib/types";

/** Which game of this PC a game counts as, or none: for a game of another PC, or another install here. */
export function GameLinkPicker({
  games,
  value,
  suggested,
  suggestedBecause,
  onChange,
  label,
}: {
  /** Games of this PC to pick from, none of them linked to another. */
  games: Game[];
  value: string | null;
  suggested?: string | null;
  suggestedBecause?: "launcher" | "title" | null;
  onChange: (gameId: string | null) => void;
  /** What a screen reader hears before the choice, like the game a row is about. */
  label?: string;
}) {
  const sorted = [...games].sort((a, b) => compareTitles(a.title, b.title));
  const chosen = games.find((game) => game.id === value);
  const shown = chosen ? `Same as ${chosen.title}` : "Its own game";
  const hint = suggestedBecause === "launcher" ? "same launcher id" : "same title";
  const ordered = suggested
    ? [...sorted.filter((game) => game.id === suggested), ...sorted.filter((game) => game.id !== suggested)]
    : sorted;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        aria-label={label ? `${label}: ${shown}` : undefined}
        className="inline-flex min-h-[34px] max-w-[min(100%,calc(16rem*var(--body-growth)))] min-w-0 items-center gap-2 rounded-lg border border-rule px-3 py-1 text-left text-ui text-text transition-colors hover:bg-glint/5 focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none">
        {/* Wraps, as the choice reads nowhere else in full. */}
        <span className="min-w-0 [overflow-wrap:anywhere]">{shown}</span>
        <ChevronDown className="size-3.5 shrink-0 opacity-70" />
      </DropdownMenuTrigger>
      <DropdownMenuContent className="max-h-72 w-auto min-w-56 overflow-y-auto">
        <DropdownMenuItem onClick={() => onChange(null)}>
          Its own game
          {value === null && <Check className="ml-auto size-4 text-accent" />}
        </DropdownMenuItem>
        {ordered.map((game) => (
          <DropdownMenuItem key={game.id} onClick={() => onChange(game.id)}>
            <span className="truncate">Same as {game.title}</span>
            {game.id === suggested && <span className="text-xs text-faint">{hint}</span>}
            {game.id === value && <Check className="ml-auto size-4 shrink-0 text-accent" />}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
