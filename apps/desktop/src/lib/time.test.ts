// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it, vi } from "vitest";
import { HOUR_MS, MINUTE_MS, SECOND_MS } from "@/lib/constants";
import { at } from "@/test/sessions";
import {
  UI_LOCALE,
  clockPercent,
  compareTimes,
  formatCalendarDay,
  formatClock,
  formatClockTime,
  formatDate,
  formatDayPart,
  formatDayRange,
  formatHoursMinutes,
  formatHoursShort,
  formatMomentOnDay,
  formatMonthAndYear,
  isNearDay,
  formatNearDay,
  formatRelativeDay,
  formatSessionStart,
  formatSpanOnDay,
  fromLocalInput,
  isoWeekNumber,
  isoWeekYear,
  parseVaultimeDate,
  startOfDay,
  startOfWeek,
  toDayKey,
  toLocalInput,
  weekdayOf,
} from "./time";

describe("formatCalendarDay", () => {
  it("adds year for other years", () => {
    const today = new Date(2026, 10, 17, 12, 0);
    expect(formatCalendarDay(at(2026, 3, 4, 20, 0), today)).toBe(
      formatDate(new Date(2026, 2, 4), { month: "short", day: "numeric" }),
    );
    expect(formatCalendarDay(at(2025, 11, 20, 20, 0), today)).toContain("2025");
  });
});

// Tuesday evening, local time.
const now = new Date(2026, 8, 29, 21, 30);

describe("test setup", () => {
  it("runs in project time zone", () => {
    const canonical = new Intl.DateTimeFormat("en", { timeZone: import.meta.env.TZ }).resolvedOptions().timeZone;
    expect(Intl.DateTimeFormat().resolvedOptions().timeZone).toBe(canonical);
  });
});

describe("UI_LOCALE", () => {
  it("keeps English with user region", () => {
    expect(UI_LOCALE).toBe("en-DE");
  });
});

describe("formatDayRange", () => {
  it("names shared month once", () => {
    // The years show where the caller asks for them.
    expect(formatDayRange(new Date(2026, 2, 3), new Date(2026, 2, 14))).toBe("3 to 14 March");
    expect(formatDayRange(new Date(2026, 1, 27), new Date(2026, 2, 2))).toBe("27 February to 2 March");
    expect(formatDayRange(new Date(2025, 11, 29), new Date(2026, 0, 2))).toBe("29 December to 2 January");
    expect(formatDayRange(new Date(2024, 2, 3), new Date(2024, 2, 14), true)).toBe("3 to 14 March 2024");
    expect(formatDayRange(new Date(2024, 1, 27), new Date(2024, 2, 2), true)).toBe("27 February to 2 March 2024");
    expect(formatDayRange(new Date(2025, 11, 29), new Date(2026, 0, 2), true)).toBe(
      "29 December 2025 to 2 January 2026",
    );
  });

  it("puts month first where usual", async () => {
    // A region like the United States writes the month first.
    vi.resetModules();
    Object.defineProperty(globalThis, "navigator", { value: { language: "en-US" }, configurable: true });
    try {
      const { formatDayRange: inTheUs } = await import("./time");
      expect(inTheUs(new Date(2026, 2, 3), new Date(2026, 2, 14))).toBe("March 3 to 14");
      expect(inTheUs(new Date(2024, 2, 3), new Date(2024, 2, 14), true)).toBe("March 3 to 14, 2024");
      expect(inTheUs(new Date(2026, 1, 27), new Date(2026, 2, 2))).toBe("February 27 to March 2");
    } finally {
      Object.defineProperty(globalThis, "navigator", { value: { language: "de-DE" }, configurable: true });
      vi.resetModules();
    }
  });
});

describe("formatMonthAndYear", () => {
  it("names month with its year", () => {
    expect(formatMonthAndYear(new Date(2026, 2, 14))).toBe("March 2026");
    expect(formatMonthAndYear(new Date(2025, 11, 31, 23, 59))).toBe("December 2025");
  });
});

describe("parseVaultimeDate", () => {
  it("reads zoneless timestamps as UTC", () => {
    expect(parseVaultimeDate("2026-09-29T20:00:00").toISOString()).toBe("2026-09-29T20:00:00.000Z");
  });

  it("bare date is local day", () => {
    const day = parseVaultimeDate("2026-09-29");
    expect([day.getFullYear(), day.getMonth(), day.getDate(), day.getHours()]).toEqual([2026, 8, 29, 0]);
  });

  it("keeps an explicit offset", () => {
    expect(parseVaultimeDate("2026-09-29T22:00:00+02:00").toISOString()).toBe("2026-09-29T20:00:00.000Z");
  });
});

describe("durations", () => {
  it("formats hours and minutes", () => {
    expect(formatHoursMinutes(38 * MINUTE_MS)).toBe("38m");
    expect(formatHoursMinutes(4 * HOUR_MS + 5 * MINUTE_MS)).toBe("4h 05m");
  });

  it("rounds down to whole hours", () => {
    // This is the short form lists show.
    expect(formatHoursShort(40 * MINUTE_MS)).toBe("40m");
    expect(formatHoursShort(142 * HOUR_MS + 59 * MINUTE_MS)).toBe("142h");
  });

  it("formats a stopwatch", () => {
    expect(formatClock(HOUR_MS + 24 * MINUTE_MS + 10 * SECOND_MS)).toBe("01:24:10");
    expect(formatClock(-5)).toBe("00:00:00");
  });
});

describe("formatRelativeDay", () => {
  it("counts minutes and hours today", () => {
    expect(formatRelativeDay(at(2026, 9, 29, 21, 29), now)).toBe("Just now");
    expect(formatRelativeDay(at(2026, 9, 29, 21, 18), now)).toBe("12 min ago");
    expect(formatRelativeDay(at(2026, 9, 29, 20, 20), now)).toBe("An hour ago");
    expect(formatRelativeDay(at(2026, 9, 29, 8, 0), now)).toBe("13 hours ago");
  });

  it("names recent days and older months", () => {
    expect(formatRelativeDay(at(2026, 9, 28, 23, 0), now)).toBe("Yesterday");
    expect(formatRelativeDay(at(2026, 9, 26, 12, 0), now)).toBe("Saturday");
    expect(formatRelativeDay(at(2026, 8, 3, 12, 0), now)).toBe("In August");
    expect(formatRelativeDay(at(2025, 8, 3, 12, 0), now)).toBe("In August 2025");
  });
});

describe("formatDayPart", () => {
  it("names the part of the day", () => {
    expect(formatDayPart(at(2026, 9, 29, 9, 0), now)).toBe("This morning");
    expect(formatDayPart(at(2026, 9, 28, 19, 0), now)).toBe("Yesterday evening");
    expect(formatDayPart(at(2026, 9, 26, 15, 0), now)).toBe("Saturday afternoon");
  });

  it("small hours are last night", () => {
    expect(formatDayPart(at(2026, 9, 29, 1, 30), now)).toBe("Last night");
    expect(formatDayPart(at(2026, 9, 29, 23, 0), new Date(2026, 8, 29, 23, 30))).toBe("Tonight");
  });
});

describe("formatSessionStart", () => {
  it("uses day and 24-hour clock", () => {
    expect(formatSessionStart(at(2026, 9, 29, 20, 5), now)).toBe("Today 20:05");
    expect(formatSessionStart(at(2026, 9, 28, 22, 10), now)).toBe("Yesterday 22:10");
    expect(formatSessionStart(at(2026, 9, 16, 21, 40), now)).toMatch(/^16 Sept? 21:40$/);
  });
});

describe("weeks", () => {
  it("starts on Monday", () => {
    expect(startOfWeek(new Date(2026, 9, 4, 12, 0))).toEqual(new Date(2026, 8, 28));
    expect(startOfWeek(new Date(2026, 8, 28, 0, 0))).toEqual(new Date(2026, 8, 28));
    expect(weekdayOf(new Date(2026, 8, 28))).toBe(0);
    expect(weekdayOf(new Date(2026, 8, 27))).toBe(6);
  });

  it("numbers weeks like ISO 8601", () => {
    expect(isoWeekNumber(new Date(2026, 8, 29))).toBe(40);
    expect(isoWeekNumber(new Date(2026, 0, 1))).toBe(1);
    // 1 January 2027 is a Friday, so it still belongs to the last week of 2026.
    expect(isoWeekNumber(new Date(2027, 0, 1))).toBe(53);
    expect(isoWeekNumber(new Date(2027, 0, 4))).toBe(1);
  });

  it("names year of week number", () => {
    expect(isoWeekYear(new Date(2027, 0, 1))).toBe(2026);
    expect(isoWeekYear(new Date(2028, 11, 31))).toBe(2028);
    // Monday 30 December 2024 starts the first week of 2025.
    expect(isoWeekYear(new Date(2024, 11, 30))).toBe(2025);
  });
});

// Daylight saving ends on 25 October 2026 in Berlin, on 1 November in Los
// Angeles, and starts on 27 September in Auckland. Other zones do not switch.
describe("daylight saving", () => {
  it("keeps whole days across a switch", () => {
    expect(formatRelativeDay(at(2026, 10, 25, 12, 0), new Date(2026, 9, 26, 10, 0))).toBe("Yesterday");
    expect(formatRelativeDay(at(2026, 10, 31, 12, 0), new Date(2026, 10, 2, 10, 0))).toBe("Saturday");
    expect(startOfWeek(new Date(2026, 9, 28, 12, 0))).toEqual(new Date(2026, 9, 26));
    expect(startOfDay(new Date(2026, 9, 25, 23, 0), 1)).toEqual(new Date(2026, 9, 26));
    expect(startOfDay(new Date(2026, 9, 26, 0, 30), -1)).toEqual(new Date(2026, 9, 25));
    expect(isoWeekNumber(new Date(2026, 9, 25, 23, 0))).toBe(43);
    expect(isoWeekNumber(new Date(2026, 9, 26, 0, 30))).toBe(44);
    expect(toDayKey(new Date(2026, 9, 25, 23, 30))).toBe("2026-10-25");
    expect(toDayKey(startOfDay(new Date(2026, 9, 25, 23, 30), 1))).toBe("2026-10-26");
  });

  it("places strip by clock time", () => {
    // The day has 25 hours as the clocks go back.
    const day = new Date(2026, 9, 25);
    expect(clockPercent(new Date(2026, 9, 25, 6, 0), day)).toBe(25);
    expect(clockPercent(new Date(2026, 9, 25, 23, 0), day)).toBeCloseTo((23 / 24) * 100);
    expect(clockPercent(new Date(2026, 9, 24, 23, 0), day)).toBe(0);
    expect(clockPercent(new Date(2026, 9, 26, 0, 30), day)).toBe(100);
  });
});

describe("formatClockTime", () => {
  it("keeps time and period together", () => {
    // A space before PM never breaks the line.
    // Chromium writes a plain space before PM, where Node writes a narrow no-break space.
    // `format` is a getter that hands out a function, which TypeScript takes for a method.
    const prototype = Intl.DateTimeFormat.prototype as unknown as { format: unknown };
    const format = vi.spyOn(prototype, "format", "get").mockReturnValue(() => "03:14 PM");
    try {
      expect(formatClockTime(new Date(2026, 9, 17, 15, 14))).toBe("03:14\u00a0PM");
      expect(formatSpanOnDay(new Date(2026, 9, 17, 15, 14), new Date(2026, 9, 17, 16, 49), new Date(2026, 9, 17))).toBe(
        "03:14\u00a0PM to 03:14\u00a0PM",
      );
    } finally {
      format.mockRestore();
    }
  });
});

describe("isNearDay", () => {
  it("holds for a week either way", () => {
    const day = new Date(2026, 9, 14, 12, 0);
    expect(isNearDay(new Date(2026, 9, 8, 0, 5), day)).toBe(true);
    expect(isNearDay(new Date(2026, 9, 7, 23, 55), day)).toBe(false);
    expect(isNearDay(new Date(2026, 9, 20, 23, 55), day)).toBe(true);
    expect(isNearDay(new Date(2026, 9, 21, 0, 5), day)).toBe(false);
  });
});

describe("formatMomentOnDay", () => {
  it("names other day only", () => {
    // A moment on the same day shows its time alone.
    const tuesday = new Date(2026, 9, 13, 23, 40);
    expect(formatMomentOnDay(tuesday, new Date(2026, 9, 13, 9, 0))).toBe("23:40");
    expect(formatMomentOnDay(tuesday, new Date(2026, 9, 14, 0, 30))).toBe("Tue 23:40");
  });
});

describe("formatSpanOnDay", () => {
  const saturday = new Date(2026, 9, 17);
  const sunday = new Date(2026, 9, 18);
  const start = new Date(2026, 9, 17, 22, 40);
  const end = new Date(2026, 9, 18, 2, 15);

  it("names other day past midnight", () => {
    expect(formatSpanOnDay(start, end, saturday)).toBe("22:40 to Sun 02:15");
    expect(formatSpanOnDay(start, end, sunday)).toBe("Sat 22:40 to 02:15");
  });

  it("keeps same-day session plain", () => {
    expect(formatSpanOnDay(new Date(2026, 9, 17, 20, 0), new Date(2026, 9, 17, 21, 5), saturday)).toBe(
      "20:00 to 21:05",
    );
    expect(formatSpanOnDay(new Date(2026, 9, 17, 23, 0), sunday, saturday)).toBe("23:00 to midnight");
  });

  it("ran-through day reads since start", () => {
    // The session began before the day and ended after it.
    const wednesday = new Date(2026, 9, 14, 19, 0);
    const friday = new Date(2026, 9, 16, 1, 0);
    expect(formatSpanOnDay(wednesday, friday, new Date(2026, 9, 15))).toBe("since Wed 19:00");
    expect(formatSpanOnDay(wednesday, friday, new Date(2026, 9, 16))).toBe("Wed 19:00 to 01:00");
  });

  it("runs a live session to now", () => {
    expect(formatSpanOnDay(start, null, saturday)).toBe("22:40 to now");
    expect(formatSpanOnDay(start, null, sunday)).toBe("Sat 22:40 to now");
  });

  it("names far day by date", () => {
    // The day is more than a week away.
    expect(formatNearDay(new Date(2026, 9, 3), new Date(2026, 9, 12))).toBe("3 Oct");
    expect(formatNearDay(new Date(2026, 9, 11), new Date(2026, 9, 12))).toBe("Sun");
  });

  it("counts days across clock change", () => {
    // The clocks go back in the night.
    expect(formatSpanOnDay(new Date(2026, 9, 24, 23, 0), new Date(2026, 9, 25, 2, 30), new Date(2026, 9, 25))).toBe(
      "Sat 23:00 to 02:30",
    );
  });
});

describe("datetime-local values", () => {
  it("round trip in local time", () => {
    const moment = new Date(2026, 2, 29, 2, 30);
    expect(toLocalInput(new Date(2026, 8, 30, 20, 5))).toBe("2026-09-30T20:05");
    expect(fromLocalInput(toLocalInput(moment))?.getTime()).toBe(new Date(2026, 2, 29, 2, 30).getTime());
  });

  it("refuse broken values", () => {
    expect(fromLocalInput("")).toBeNull();
    expect(fromLocalInput("30.09.2026 20:05")).toBeNull();
  });
});

describe("compareTimes", () => {
  it("orders stored times by moment", () => {
    const times = ["2026-10-02T18:00:00.000Z", "2026-09-30T23:59:59.999Z", "2026-10-02T09:30:00.000Z"];
    expect([...times].sort(compareTimes)).toEqual([times[1], times[2], times[0]]);
    expect(compareTimes(times[0], times[0])).toBe(0);
  });
});
