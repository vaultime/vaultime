// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// ?clock=2026-12-03T20-30 sets the preview's clock to that local time, from
// where it runs on, so the sample data and the pages agree on the day, as a
// layout check of the journal on the third day of a month needs. A dash
// stands for the colon, which a file name of a screenshot may not hold. The
// mock imports it before anything else, as the sample data reads the clock
// once.

import { DEMO } from "@/lib/demo";

const asked = DEMO ? null : new URLSearchParams(window.location.search).get("clock");
const target = asked ? new Date(asked.replace(/T(\d\d)-(\d\d)$/, "T$1:$2")).getTime() : Number.NaN;

if (Number.isFinite(target)) {
  const RealDate = Date;
  const offset = target - RealDate.now();
  class ShiftedDate extends RealDate {
    constructor(...args: ConstructorParameters<DateConstructor> | []) {
      if (args.length === 0) super(RealDate.now() + offset);
      else super(...(args as ConstructorParameters<DateConstructor>));
    }

    static now(): number {
      return RealDate.now() + offset;
    }
  }
  globalThis.Date = ShiftedDate as DateConstructor;
}
