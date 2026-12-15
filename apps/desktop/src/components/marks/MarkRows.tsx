// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { PhraseText } from "@/components/media/PhraseText";
import { lineMarkPhrase, sealOf, type LineMark } from "@/lib/marks";
import { MarkSeal } from "./MarkSeal";
import { SealLine } from "./SealLine";

/** The seal under a line, a little smaller than its cover, large enough for three figures. */
const ROW_SEAL_PX = 28;

/**
 * The marks under a line of the journal or a game's page, a list inside the
 * session's entry, each a seal and a sentence in the line's voice with the
 * game's title in its color. Nothing for a line without marks.
 */
export function MarkRows({ marks, title, color }: { marks: LineMark[]; title: string; color: string }) {
  if (marks.length === 0) return null;
  return (
    <ul aria-label="Marks" className="mt-2.5 flex flex-col gap-2">
      {marks.map((mark) => (
        <SealLine
          key={mark.kind}
          as="li"
          sealPx={ROW_SEAL_PX}
          seal={<MarkSeal of={sealOf(mark)} color={color} size={ROW_SEAL_PX} />}
          className="gap-2.5 font-prose text-lead leading-snug text-pretty text-soft"
        >
          <PhraseText phrase={lineMarkPhrase(mark, title)} emColor={color} />
        </SealLine>
      ))}
    </ul>
  );
}
