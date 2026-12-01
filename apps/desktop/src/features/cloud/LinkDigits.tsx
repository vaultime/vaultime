// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/** The digits a PC and a phone both show while the phone joins, in two groups to compare. */
export function LinkDigits({ digits }: { digits: string }) {
  const half = Math.ceil(digits.length / 2);
  return (
    <p
      className="rounded-lg border border-hairline bg-ink/40 px-4 py-3 text-center font-mono text-2xl tracking-widest tabular-nums"
      aria-label={`Digits ${digits.split("").join(" ")}`}
    >
      {digits.slice(0, half)} {digits.slice(half)}
    </p>
  );
}
