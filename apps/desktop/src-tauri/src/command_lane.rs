// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Runs every command of the core, those the app's own invoke handler
//! takes, on a thread of its own, the command lane, in the order they reach
//! the core. Tauri runs a command that is not async where it calls the
//! invoke handler, on a desktop the window's thread, which runs the window
//! and the tray too, so a change that waited for the database, which a
//! merge or a backup may hold for seconds, froze the window. The invoke
//! handler, which Tauri calls on that thread in the order the page's
//! messages come, now only hands each one to the lane. The lane runs a
//! command that is not async right there and starts an async one from
//! there, as the window's thread did, so every order of the core's commands
//! the page may rely on stays: a command sent once another answered, or in
//! a later event of the page, never overtakes it, and one that comes after
//! a command that is not async starts once that one finished. Calls sent
//! together may reach the core in either order, as they did before. The
//! commands of plugins go to their own handlers outside the lane. A command
//! that changes the window makes the change on the window's thread and
//! waits for it, see `main_thread::run_waiting`. Nothing on the window's
//! thread waits for the lane but a quit, which waits once for the commands
//! sent before it and for their work on the blocking pool, at most
//! `COMMAND_LANE_QUIT_WAIT_SECS` in all, so a change still waiting for the
//! database is stored before Vaultime ends (`wait_at_quit`), and from then
//! on a wait for the window's thread gives up at once. The lane answers
//! every command sent after that quit with an error, and the blocking pool
//! the work that would start after it, so none runs beside the quit's last
//! steps, which a quit off the window's thread leaves the page free to
//! send, and none is cut off unanswered as the process ends. A command that
//! is not async and panics on the lane is answered with an error and the
//! lane goes on, as is one whose work panics on the blocking pool, see
//! `commands::on_blocking_pool`, while a panic on the window's thread is
//! not caught here, and a command sent to a lane that ended is answered
//! with an error at once, so the page never waits for an answer that cannot
//! come. A command that held the lane past `COMMAND_LANE_WARN_MS`, and so
//! every command after it, goes into the log by its name and time, never
//! with its arguments or answer, which can hold keys and notes, and time
//! the PC slept never counts. Android runs these commands on the webview's
//! thread for requests, not on the one that draws, so the phone has no
//! lane.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::warn;
use tauri::ipc::{Invoke, InvokeResolver};
use tauri::{AppHandle, Manager, Runtime};

use crate::constants::{COMMAND_LANE_QUIT_WAIT_SECS, COMMAND_LANE_WARN_MS};
use crate::main_thread::{Reading, past};

/// What the lane carries: a job with a name for the log, which can be
/// answered once it failed.
pub(crate) trait Job: Send + 'static {
    /// What answers the job once it failed, taken before it runs, as
    /// running it takes the job.
    type Answer;

    /// The name the log gives the job, never what it carries.
    fn name(&self) -> String;

    /// What answers the job once it failed.
    fn answer(&self) -> Self::Answer;

    /// Answers a job that failed with `why`.
    fn fail(answer: Self::Answer, why: String);
}

/// What goes down the lane: a job, or the mark of a quit.
enum Item<J> {
    Job(J),
    /// Answered once every job sent before it finished, after which the
    /// lane answers every job with an error.
    Close(SyncSender<()>),
}

/// Where jobs go to the lane. Its thread ends once this is dropped.
pub(crate) struct Lane<J> {
    items: Sender<Item<J>>,
}

impl<J: Job> Lane<J> {
    /// Starts the lane, which runs each job with `run` in the order they
    /// were sent. `run` gives the error that answers a job it did not take.
    pub(crate) fn start(
        run: impl FnMut(J) -> Result<(), String> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (items, taken) = mpsc::channel();
        std::thread::Builder::new()
            .name("vaultime-commands".into())
            .spawn(move || work(&taken, run))?;
        Ok(Self { items })
    }

    /// Hands `job` to the lane without waiting, or answers it at once when
    /// the lane ended.
    pub(crate) fn send(&self, job: J) {
        if let Err(SendError(Item::Job(job))) = self.items.send(Item::Job(job)) {
            let why = format!(
                "the command {} could not run, as Vaultime's lane of commands ended",
                job.name()
            );
            J::fail(job.answer(), why);
        }
    }

    /// Closes the lane to the jobs sent from now on, which it answers with
    /// an error, and waits until every job sent before finished, at most
    /// `wait`. False when the wait ran out. A lane that ended holds nothing
    /// to wait for.
    pub(crate) fn close(&self, wait: Duration) -> bool {
        let (reached, mark) = mpsc::sync_channel(1);
        if self.items.send(Item::Close(reached)).is_err() {
            return true;
        }
        !matches!(mark.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
    }
}

/// Runs the jobs in the order they come until no one can send more, and
/// answers those after a close with an error.
fn work<J: Job>(taken: &Receiver<Item<J>>, mut run: impl FnMut(J) -> Result<(), String>) {
    let mut closed = false;
    while let Ok(item) = taken.recv() {
        match item {
            Item::Job(job) if closed => {
                let why = format!("the command {} did not run, as Vaultime quits", job.name());
                J::fail(job.answer(), why);
            }
            // Whatever one job does, the lane goes on with the next.
            Item::Job(job) => {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    take(job, &mut run, COMMAND_LANE_WARN_MS)
                }));
            }
            // The wait may have run out and gone.
            Item::Close(reached) => {
                closed = true;
                let _ = reached.try_send(());
            }
        }
    }
}

/// Runs `job`, and answers it with an error when `run` did not take it or
/// it panicked, which the panic hook logs with this thread's name. Notes a
/// job that held the lane past `warn_ms` and returns how long it did.
fn take<J: Job>(
    job: J,
    run: &mut impl FnMut(J) -> Result<(), String>,
    warn_ms: u64,
) -> Option<u64> {
    let name = job.name();
    let answer = job.answer();
    let start = Reading::now();
    let failed = if let Ok(taken) = catch_unwind(AssertUnwindSafe(|| run(job))) {
        taken.err()
    } else {
        warn!("the command {name} panicked, so the page got an error");
        Some(format!(
            "the command {name} stopped on an error, see Vaultime's log"
        ))
    };
    if let Some(why) = failed {
        J::fail(answer, why);
    }
    let held = past(start.until(&Reading::now()), warn_ms);
    if let Some(held) = held {
        warn!("the command {name} held the page's later commands for {held} ms");
    }
    held
}

impl<R: Runtime> Job for Invoke<R> {
    type Answer = InvokeResolver<R>;

    fn name(&self) -> String {
        self.message.command().to_owned()
    }

    fn answer(&self) -> InvokeResolver<R> {
        self.resolver.clone()
    }

    fn fail(answer: InvokeResolver<R>, why: String) {
        answer.reject(why);
    }
}

/// Lets a quit close the lane and wait for the commands sent before it,
/// once in a run. Held while Vaultime runs.
pub struct QuitWait {
    close: Box<dyn Fn(Duration) -> bool + Send + Sync>,
    /// Whether a quit waited already, held while one waits, so a second
    /// quit meanwhile waits for that one and no more.
    waited: Mutex<bool>,
}

impl QuitWait {
    fn new(close: impl Fn(Duration) -> bool + Send + Sync + 'static) -> Self {
        Self {
            close: Box::new(close),
            waited: Mutex::new(false),
        }
    }

    /// Closes the lane and waits for it, at most `wait`, the first time
    /// only: whether it got through then, none later.
    fn once(&self, wait: Duration) -> Option<bool> {
        let mut waited = self.waited.lock().unwrap_or_else(PoisonError::into_inner);
        if *waited {
            return None;
        }
        *waited = true;
        Some((self.close)(wait))
    }
}

/// Waits for the lane with `lane`, then for the work of the commands on the
/// blocking pool with `pool`, at most `wait` for both. Once the lane is
/// through it handed every async command before to Tauri, which tells
/// neither when a worker begins one nor when it ends, so the pool takes
/// work that begins a moment later too, see `commands::wait_at_quit`. The
/// pool closes also when the lane's wait ran out, so no work starts beside
/// the quit's last steps. True when both got through.
fn in_turn(
    wait: Duration,
    lane: impl FnOnce(Duration) -> bool,
    pool: impl FnOnce(Duration) -> bool,
) -> bool {
    let deadline = Instant::now() + wait;
    let lane = lane(wait);
    let pool = pool(deadline.saturating_duration_since(Instant::now()));
    lane && pool
}

/// Waits at a quit for the commands of the core sent before it and for
/// their work on the blocking pool, at most `COMMAND_LANE_QUIT_WAIT_SECS`
/// in all, so a change still waiting for the database is stored before
/// Vaultime ends, and answers every later one with an error. Every way of
/// quitting calls it, and only the first wait counts. From the start of the
/// quit a wait for the window's thread gives up at once, as this may wait
/// on that thread.
pub fn wait_at_quit<R: Runtime>(app: &AppHandle<R>) {
    crate::main_thread::note_quit();
    let Some(quit) = app.try_state::<QuitWait>() else {
        return;
    };
    if quit.once(Duration::from_secs(COMMAND_LANE_QUIT_WAIT_SECS)) == Some(false) {
        warn!(
            "a command of the page still waited after {COMMAND_LANE_QUIT_WAIT_SECS} s, so Vaultime quits without it"
        );
    }
}

/// The invoke handler of a desktop, which hands each command to the lane,
/// where `commands`, the handler of every command of the core, runs it.
/// Tauri calls it on the window's thread, so it never waits. Comes with
/// what lets a quit wait for the lane.
pub fn invoke_handler<R: Runtime>(
    commands: impl Fn(Invoke<R>) -> bool + Send + 'static,
) -> std::io::Result<(impl Fn(Invoke<R>) -> bool + Send + Sync + 'static, QuitWait)> {
    let lane = Arc::new(Lane::start(move |invoke: Invoke<R>| {
        let command = invoke.message.command().to_owned();
        if commands(invoke) {
            Ok(())
        } else {
            // Tauri's own answer to a command no handler knows.
            Err(format!("Command {command} not found"))
        }
    })?);
    let closed = Arc::clone(&lane);
    let quit = QuitWait::new(move |wait| {
        in_turn(
            wait,
            |wait| closed.close(wait),
            crate::commands::wait_at_quit,
        )
    });
    Ok((
        move |invoke| {
            lane.send(invoke);
            true
        },
        quit,
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::thread::ThreadId;
    use std::time::Duration;

    use super::*;

    /// How long a test waits for the lane before it fails.
    const TEST_WAIT: Duration = Duration::from_secs(10);

    /// What a step of the tests did.
    #[derive(Debug, PartialEq)]
    enum Done {
        Ran(u32, ThreadId, Option<String>),
        Failed(u32, String),
    }

    /// A job of the tests, numbered, which reports what it did.
    struct Step {
        id: u32,
        done: Sender<Done>,
    }

    impl Job for Step {
        type Answer = (u32, Sender<Done>);

        fn name(&self) -> String {
            format!("step{}", self.id)
        }

        fn answer(&self) -> Self::Answer {
            (self.id, self.done.clone())
        }

        fn fail((id, done): Self::Answer, why: String) {
            let _ = done.send(Done::Failed(id, why));
        }
    }

    /// A lane whose steps run `act` first, and what they report.
    fn lane(act: impl Fn(u32) + Send + 'static) -> (Lane<Step>, Sender<Done>, Receiver<Done>) {
        let (done, reports) = mpsc::channel();
        let lane = Lane::start(move |step: Step| {
            act(step.id);
            let thread = std::thread::current();
            let name = thread.name().map(str::to_owned);
            let _ = step.done.send(Done::Ran(step.id, thread.id(), name));
            Ok(())
        })
        .unwrap();
        (lane, done, reports)
    }

    fn next(reports: &Receiver<Done>) -> Done {
        reports.recv_timeout(TEST_WAIT).unwrap()
    }

    #[test]
    fn keeps_order() {
        // The first step takes longest, so a later one would pass it if
        // they ran side by side.
        let (lane, done, reports) = lane(|id| {
            if id == 0 {
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        for id in 0..50 {
            lane.send(Step {
                id,
                done: done.clone(),
            });
        }
        let order: Vec<u32> = (0..50)
            .map(|_| match next(&reports) {
                Done::Ran(id, ..) => id,
                failed @ Done::Failed(..) => panic!("{failed:?}"),
            })
            .collect();
        assert_eq!(order, (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn runs_off_calling_thread() {
        let (lane, done, reports) = lane(|_| {});
        lane.send(Step { id: 1, done });
        let Done::Ran(1, thread, name) = next(&reports) else {
            panic!("the step did not run");
        };
        assert_ne!(thread, std::thread::current().id());
        // The panic hook names the thread in the log.
        assert_eq!(name.as_deref(), Some("vaultime-commands"));
    }

    #[test]
    fn panic_leaves_lane_running() {
        let (lane, done, reports) = lane(|id| assert_ne!(id, 2, "step 2 fails"));
        for id in 1..=3 {
            lane.send(Step {
                id,
                done: done.clone(),
            });
        }
        assert!(matches!(next(&reports), Done::Ran(1, ..)));
        assert_eq!(
            next(&reports),
            Done::Failed(
                2,
                "the command step2 stopped on an error, see Vaultime's log".into()
            )
        );
        assert!(matches!(next(&reports), Done::Ran(3, ..)));
    }

    #[test]
    fn refused_job_gets_its_error() {
        let (done, reports) = mpsc::channel();
        let lane =
            Lane::start(|step: Step| Err(format!("Command step{} not found", step.id))).unwrap();
        lane.send(Step { id: 4, done });
        assert_eq!(
            next(&reports),
            Done::Failed(4, "Command step4 not found".into())
        );
    }

    #[test]
    fn notes_slow_command() {
        let (done, _reports) = mpsc::channel();
        let mut run = |step: Step| {
            if step.id == 1 {
                std::thread::sleep(Duration::from_millis(60));
            }
            Ok(())
        };
        let step = |id| Step {
            id,
            done: done.clone(),
        };
        // Windows reads its clocks to about 16 ms.
        assert!(take(step(1), &mut run, 20).is_some_and(|held| held > 20));
        assert_eq!(take(step(2), &mut run, 1_000), None);
    }

    #[test]
    fn ended_lane_answers_at_once() {
        let (items, taken) = mpsc::channel();
        drop(taken);
        let lane = Lane { items };
        let (done, reports) = mpsc::channel();
        lane.send(Step { id: 5, done });
        // Answered before the send returned, not by a thread.
        assert_eq!(
            reports.try_recv().unwrap(),
            Done::Failed(
                5,
                "the command step5 could not run, as Vaultime's lane of commands ended".into()
            )
        );
        // Nothing is left to wait for.
        assert!(lane.close(Duration::ZERO));
    }

    #[test]
    fn close_waits_for_earlier_jobs() {
        let (lane, done, reports) = lane(|id| {
            if id == 1 {
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        lane.send(Step {
            id: 1,
            done: done.clone(),
        });
        assert!(lane.close(TEST_WAIT));
        assert!(matches!(reports.try_recv(), Ok(Done::Ran(1, ..))));
        // A later job gets its error and never runs.
        lane.send(Step { id: 2, done });
        assert_eq!(
            next(&reports),
            Done::Failed(2, "the command step2 did not run, as Vaultime quits".into())
        );
    }

    #[test]
    fn close_gives_up_after_wait() {
        let (release, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (lane, done, reports) = lane(move |_| {
            let _ = held.lock().unwrap().recv();
        });
        lane.send(Step { id: 1, done });
        assert!(!lane.close(Duration::from_millis(20)));
        release.send(()).unwrap();
        assert!(lane.close(TEST_WAIT));
        assert!(matches!(next(&reports), Done::Ran(1, ..)));
    }

    #[test]
    fn quit_waits_lane_then_pool() {
        let order = std::cell::RefCell::new(Vec::new());
        let lane = |wait| {
            order.borrow_mut().push(("lane", wait));
            true
        };
        let pool = |left| {
            order.borrow_mut().push(("pool", left));
            true
        };
        assert!(in_turn(TEST_WAIT, lane, pool));
        let order = order.into_inner();
        assert_eq!(order[0], ("lane", TEST_WAIT));
        assert!(order[1].0 == "pool" && order[1].1 <= TEST_WAIT);
        // The pool closes with no time left once the lane's wait ran out.
        let mut left = None;
        let lane = |wait| {
            std::thread::sleep(wait);
            false
        };
        assert!(!in_turn(Duration::from_millis(20), lane, |wait| {
            left = Some(wait);
            true
        }));
        assert_eq!(left, Some(Duration::ZERO));
    }

    #[test]
    fn second_quit_waits_no_more() {
        let closes = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&closes);
        let quit = QuitWait::new(move |_| {
            *counted.lock().unwrap() += 1;
            false
        });
        assert_eq!(quit.once(Duration::ZERO), Some(false));
        assert_eq!(quit.once(Duration::ZERO), None);
        assert_eq!(*closes.lock().unwrap(), 1);
    }

    #[test]
    fn desktop_handler_takes_lane() {
        // Every source file that registers an invoke handler, read without
        // whitespace, so a change of layout keeps the check.
        let registers = concat!(".invoke", "_handler(");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut folders = vec![src.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if let Ok(code) = fs::read_to_string(&path) {
                    let code: String = code.split_whitespace().collect();
                    if code.contains(registers) {
                        found.push((path, code));
                    }
                }
            }
        }
        let [(path, lib)] = found.as_slice() else {
            panic!("one file registers the invoke handler, not {}", found.len());
        };
        assert_eq!(*path, src.join("lib.rs"));
        assert_eq!(lib.matches(registers).count(), 1);
        assert!(lib.contains(concat!(".invoke", "_handler(commands)")));
        // The plain handler only for a phone, the lane for a desktop, whose
        // quits wait for it.
        assert_eq!(lib.matches("command_handler()").count(), 3);
        assert!(lib.contains(
            "#[cfg(desktop)]let(commands,quit_wait)=command_lane::invoke_handler(command_handler())"
        ));
        assert!(lib.contains("#[cfg(mobile)]letcommands=command_handler();"));
        assert!(lib.contains("#[cfg(desktop)]app.manage(quit_wait);"));
    }
}
