// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { ArrowRight } from "lucide-react";
import { HowPlayCounts } from "@/components/layout/FirstPlay";
import {
  TintedButton,
  TintedHeader,
  TintedOverline,
  TintedSentence,
  TintedTitle,
} from "@/components/layout/Tinted";
import { MarkSeal } from "@/components/marks/MarkSeal";
import { SealLine } from "@/components/marks/SealLine";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { LastPlayed } from "@/features/library/components/LastPlayed";
import type { GameSummary } from "@/features/library/library-context";
import { BRAND_TINT } from "@/lib/game-tint";
import { heroMark } from "@/lib/marks";
import { CAN, DEVICE, PHONE } from "@/lib/platform";
import { libraryPlaytime } from "@/lib/sentences";
import type { GameMilestones } from "@/lib/types";
import { numberWords } from "@/lib/words";

/** The seal beside the header's mark, a little larger than those under the journal's lines, as its words are. */
const HERO_SEAL_PX = 34;

type HeroProps =
  | { kind: "game"; summary: GameSummary; playing: Playing; weekRuntimeMs: number; marks?: GameMilestones }
  | { kind: "welcome"; onDiscover: () => void; onAdd: () => void }
  | { kind: "unplayed"; gameCount: number; onDiscover: () => void; onAdd: () => void };

/** Whether the game of the hero runs now, was just played on a phone whose read holds it back, or neither. */
export type Playing = "now" | "just" | null;

/** The top of the library: the game you play right now or last, in its own colors. */
export function LibraryHero(props: HeroProps) {
  if (props.kind === "welcome") {
    return (
      <TintedHeader tint={BRAND_TINT}>
        <TintedOverline tint={BRAND_TINT}>Welcome to Vaultime</TintedOverline>
        <TintedTitle tint={BRAND_TINT} text="Start your library" />
        <TintedSentence tint={BRAND_TINT}>
          {PHONE
            ? `Pick your games among the apps on this ${DEVICE}.`
            : "Find the games your launchers installed, or add any game by hand."}{" "}
          Vaultime keeps time for everything you play, on this {DEVICE}.
        </TintedSentence>
        <div className="mt-7 flex flex-wrap gap-3">
          <TintedButton tint={BRAND_TINT} solid onClick={props.onDiscover}>
            Discover games
          </TintedButton>
          {CAN.useFiles && (
            <TintedButton tint={BRAND_TINT} onClick={props.onAdd}>
              Add a game
            </TintedButton>
          )}
        </div>
      </TintedHeader>
    );
  }

  if (props.kind === "unplayed") {
    return (
      <TintedHeader tint={BRAND_TINT}>
        {/* A phone sees no game run, it counts them from the usage history. */}
        <TintedOverline tint={BRAND_TINT}>
          {CAN.trackLive ? "Watching" : "Counting"} {numberWords(props.gameCount)} game{props.gameCount === 1 ? "" : "s"}
        </TintedOverline>
        <TintedTitle tint={BRAND_TINT} text="Nothing played yet" />
        <TintedSentence tint={BRAND_TINT}>
          <HowPlayCounts />
        </TintedSentence>
        <div className="mt-7 flex flex-wrap gap-3">
          <TintedButton tint={BRAND_TINT} solid onClick={props.onDiscover}>
            Discover more games
          </TintedButton>
          {CAN.useFiles && (
            <TintedButton tint={BRAND_TINT} onClick={props.onAdd}>
              Add a game
            </TintedButton>
          )}
        </div>
      </TintedHeader>
    );
  }

  const { summary, playing, weekRuntimeMs, marks } = props;
  const { game, cover, art, tint } = summary;
  const mark = heroMark(marks);

  return (
    <TintedHeader tint={tint} backdrop={cover}>
      <div className="flex items-end gap-12">
        <div className="min-w-0 flex-1">
          <TintedOverline tint={tint}>
            {playing && <span className="size-2 rounded-full bg-accent ring-3 ring-accent/25" />}
            {playing === "now" ? "Playing now" : playing === "just" ? "Just played" : <LastPlayed at={summary.lastPlayedAt} sentence />}
          </TintedOverline>
          <TintedTitle tint={tint} text={game.title} />
          <TintedSentence tint={tint}>
            <PhraseText phrase={libraryPlaytime(summary.totalMs, weekRuntimeMs)} />
          </TintedSentence>
          {mark && (
            <SealLine
              sealPx={HERO_SEAL_PX}
              seal={<MarkSeal of={mark.seal} color={tint.ink} size={HERO_SEAL_PX} />}
              className="mt-4 max-w-[calc(560px*var(--body-growth))] gap-3 font-prose text-lead leading-snug text-pretty"
              style={{ color: tint.soft }}
            >
              {mark.text}
            </SealLine>
          )}
          <div className="mt-7 flex flex-wrap gap-3">
            <TintedButton tint={tint} solid to={`/library/${game.id}`}>
              Open game
              <ArrowRight className="size-4" strokeWidth={1.8} />
            </TintedButton>
            <TintedButton tint={tint} to="/journal">
              Read the journal
            </TintedButton>
          </div>
        </div>
        <Cover
          title={game.title}
          src={art ?? cover}
          variant="card"
          className="hidden h-[220px] w-[165px] p-3.5 text-2xl shadow-2xl shadow-scrim/40 lg:flex xl:h-[288px] xl:w-[216px]"
        />
      </div>
    </TintedHeader>
  );
}
