// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Play read after the fact from a phone's usage history, which records when
//! apps came to the front and left it. The phone hands the history over as
//! it is, and what makes a session is decided here, so it runs and is
//! tested on every platform.

mod clock;
pub(crate) mod copies;
mod events;
pub mod games;
mod import;
pub mod journal;
mod phone;
mod stretches;
#[cfg(test)]
mod tests;

pub use clock::{ClockLog, PhoneClock};
pub use events::RawUsageEvent;
#[cfg(test)]
pub(crate) use events::testing;
#[cfg(test)]
pub(crate) use import::older;
pub use import::{
    CORRECTS_FIELD, ClockGuess, GuessedPlay, PHONE_ID_FIELD, READ_START, ReadStart, TIMELINE_FIELD,
    USAGE_SOURCE, UsageRead, WaitingPlay, clock_guess, hide_clock_guess, read, read_start,
    read_until, reread_from,
};
pub use phone::phone_id;
