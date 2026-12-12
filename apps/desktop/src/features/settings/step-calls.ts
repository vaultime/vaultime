// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useRef, useState } from "react";

/** A call of a core step on the sync folder that the page waits for, see `useStepCalls`. */
export interface StepCall<T> {
  done: Promise<T>;
  /** Stops waiting for the call where it did not answer yet, which then counts as a step the core runs. */
  leave: () => void;
}

/**
 * Starts `call`, a core step on the sync folder, counted while the page
 * waits for it, and timed for the slow notice unless `timed` is false, as
 * for a call that waits for the account's server, whose requests end by
 * themselves.
 */
export type StartStep = <T>(call: () => Promise<T>, timed?: boolean) => StepCall<T>;

/**
 * The calls of core steps on the sync folder that the section and its
 * dialogs wait for, so the section locks its buttons while one is in flight
 * (`running`) and times a slow step only while one that waits for the
 * folder is (`timed`), never while a folder picker, a keyring prompt or the
 * account's server waits: a step that reads the key as the player reads it
 * first, see `keyringFirst`, and for the account's server the section asks
 * the core while one is in flight (`untimed`). One its part let go of unanswered, as a dialog
 * that closed, counts on as a step the core runs, which `onLeft` hands to
 * the section's look at the core with whether it was timed.
 */
export function useStepCalls(onLeft: (timed: boolean) => void): {
  running: boolean;
  timed: boolean;
  untimed: boolean;
  start: StartStep;
} {
  // Each call in flight, and whether it is timed.
  const inFlight = useRef(new Map<number, boolean>());
  const next = useRef(0);
  const [running, setRunning] = useState(false);
  const [timed, setTimed] = useState(false);
  const [untimed, setUntimed] = useState(false);
  const start = useCallback<StartStep>(
    (call, timedCall = true) => {
      const id = next.current++;
      const counted = () => {
        const kinds = [...inFlight.current.values()];
        setRunning(kinds.length > 0);
        setTimed(kinds.some(Boolean));
        setUntimed(kinds.some((kind) => !kind));
      };
      const settle = () => {
        const waited = inFlight.current.delete(id);
        counted();
        return waited;
      };
      inFlight.current.set(id, timedCall);
      counted();
      const done = call().finally(settle);
      return {
        done,
        leave: () => {
          if (settle()) onLeft(timedCall);
        },
      };
    },
    [onLeft],
  );
  return { running, timed, untimed, start };
}

/**
 * `start` for a part that may go before its calls answer, as a dialog: each
 * call it leaves unanswered when it goes counts on as a step the core runs.
 */
export function useOwnSteps(start: StartStep): <T>(call: () => Promise<T>) => Promise<T> {
  const pending = useRef(new Set<() => void>());
  useEffect(() => {
    const left = pending.current;
    return () => {
      left.forEach((leave) => leave());
      left.clear();
    };
  }, []);
  return useCallback(
    <T,>(call: () => Promise<T>) => {
      const { done, leave } = start(call);
      pending.current.add(leave);
      return done.finally(() => pending.current.delete(leave));
    },
    [start],
  );
}
