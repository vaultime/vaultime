// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type RefObject, useEffect, useRef, useState } from "react";
import { newAttempt } from "@/lib/pairing";
import { allowServer, pairingCancelJoin } from "@/lib/tauri";

/**
 * One tap on Pair. Its id names its join and its cancel in the core, and
 * its signal fires once the dialog closed or another tap began.
 */
export interface Attempt {
  id: string;
  signal: AbortSignal;
}

interface Live {
  attempt: Attempt;
  abort: AbortController;
  /** Whether its join went to the core, which a cancel then names. */
  joined: boolean;
  /** The answer of Android it waits for, which the next tap takes over for the same address. */
  asking?: { at: string; answer: Promise<boolean> };
}

/** `work`'s value while `attempt` runs. Once its signal fired it throws, so nothing after it runs. */
export async function within<T>(attempt: Attempt, work: Promise<T>): Promise<T> {
  try {
    const value = await work;
    attempt.signal.throwIfAborted();
    return value;
  } catch (error) {
    attempt.signal.throwIfAborted();
    throw error;
  }
}

/** Ends the attempt in `live`, and cancels its join in the core if one went. */
function end(live: RefObject<Live | null>): Live | null {
  const ended = live.current;
  if (!ended) return null;
  live.current = null;
  ended.abort.abort();
  if (ended.joined) void pairingCancelJoin(ended.attempt.id).catch(() => {});
  return ended;
}

/**
 * Runs one attempt at a time. A new one ends the one before, as does
 * closing the dialog. `running` holds while an attempt has not come to its
 * end.
 */
export function useAttempts() {
  const live = useRef<Live | null>(null);
  const [running, setRunning] = useState(false);

  // Closing the dialog ends the attempt that runs.
  useEffect(() => () => void end(live), []);

  /** What runs of `attempt`, which has to be the attempt that runs. */
  function current(attempt: Attempt): Live {
    attempt.signal.throwIfAborted();
    const running = live.current;
    if (running?.attempt !== attempt) throw new Error("That pairing attempt ended.");
    return running;
  }

  return {
    running,
    /** Starts an attempt in place of the one that runs. */
    begin(): Attempt {
      const before = end(live);
      const abort = new AbortController();
      const attempt = { id: newAttempt(), signal: abort.signal };
      live.current = { attempt, abort, joined: false, asking: before?.asking };
      setRunning(true);
      return attempt;
    },
    /** Notes that `attempt` came to its end, unless another took its place. */
    finish(attempt: Attempt) {
      if (live.current?.attempt !== attempt) return;
      live.current = null;
      setRunning(false);
    },
    /**
     * Asks Android to let Vaultime reach `at` in the network at home for
     * `attempt`, or takes over the answer the attempt before waits for, so
     * a second tap never asks twice.
     */
    async ask(attempt: Attempt, at: string): Promise<boolean> {
      const runs = current(attempt);
      let asking = runs.asking;
      if (asking?.at !== at) {
        const asked = { at, answer: allowServer(`http://${at}`) };
        const settled = () => {
          if (live.current?.asking === asked) live.current.asking = undefined;
        };
        asked.answer.then(settled, settled);
        runs.asking = asked;
        asking = asked;
      }
      return asking.answer;
    },
    /** Sends the join of `attempt`, whose cancel then names it. */
    async join<T>(attempt: Attempt, send: (id: string) => Promise<T>): Promise<T> {
      current(attempt).joined = true;
      return send(attempt.id);
    },
  };
}
