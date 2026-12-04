// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Days as this computer's clock and time zone count them: today, and a
//! watch that says when it may have become another day.
//!
//! The watch is one timer on the real-time clock (`timerfd`), set for the
//! next local midnight. GLib's timeouts count only the time the computer
//! is awake, so one set at 23:00 for an hour, then suspended overnight,
//! would fire at 09:00 after an 08:00 resume. This one fires on resume
//! once midnight has passed, and wakes too when the clock is set (by hand,
//! or by NTP stepping it). Each time, it is set again for the next
//! midnight: nothing polls.

use std::os::fd::{AsFd, OwnedFd};

use gtk::{glib, prelude::*};
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};

use crate::source::{CivilDateTime, LocalDateTime};

/// The start of today on the wall clock, by this computer's clock and
/// time zone.
pub fn today() -> LocalDateTime {
    glib::DateTime::now_local().map_or(LocalDateTime(0), |now| {
        LocalDateTime::from_civil(CivilDateTime {
            year: now.year(),
            month: now.month() as u32,
            day: now.day_of_month() as u32,
            hour: 0,
            minute: 0,
            second: 0,
        })
    })
}

/// The first midnight after `now`, in its time zone, in Unix seconds. A
/// zone whose clocks skip midnight starts the day when they resume.
fn next_midnight(now: &glib::DateTime) -> Option<i64> {
    let tomorrow = now.add_days(1).ok()?;
    let midnight = glib::DateTime::new(
        &now.timezone(),
        tomorrow.year(),
        tomorrow.month(),
        tomorrow.day_of_month(),
        0,
        0,
        0.0,
    )
    .ok()?;
    Some(midnight.to_unix())
}

/// Sets `timer` for the next local midnight, and to wake if the clock is
/// set before then.
fn set_for_next_midnight(timer: impl AsFd) -> std::io::Result<()> {
    let midnight = glib::DateTime::now_local()
        .ok()
        .as_ref()
        .and_then(next_midnight)
        .ok_or_else(|| std::io::Error::other("no next midnight"))?;
    let at = Itimerspec {
        it_interval: Timespec::default(),
        it_value: Timespec {
            tv_sec: midnight,
            tv_nsec: 0,
        },
    };
    timerfd_settime(
        timer,
        TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET,
        &at,
    )?;
    Ok(())
}

/// Calls its function whenever the day may have changed, until dropped.
pub struct DayWatch(glib::JoinHandle<()>);

impl DayWatch {
    /// Calls `changed` at each local midnight, on resume once one has
    /// passed, and when the clock is set.
    pub fn new(changed: impl Fn() + 'static) -> std::io::Result<Self> {
        // Blocking: GIO waits for it to be readable before reading.
        let timer = timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC)?;
        set_for_next_midnight(&timer)?;
        Ok(Self::watch(timer, changed))
    }

    /// Calls `changed` each time `timer`, already set, wakes, and sets it
    /// again for the next midnight.
    fn watch(timer: OwnedFd, changed: impl Fn() + 'static) -> Self {
        let timer = gio_unix::InputStream::take_fd(timer);
        Self(glib::spawn_future_local(async move {
            loop {
                // How many times it expired, or an error if the clock was
                // set: either way, the day may have changed.
                let _ = timer.read_bytes_future(8, glib::Priority::DEFAULT).await;
                if set_for_next_midnight(&timer).is_err() {
                    break;
                }
                changed();
            }
        }))
    }
}

impl Drop for DayWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc, time::Duration};

    use super::*;

    fn at(offset_hours: i32, (year, month, day): (i32, i32, i32), hour: i32) -> glib::DateTime {
        let zone = glib::TimeZone::from_offset(offset_hours * 3600);
        glib::DateTime::new(&zone, year, month, day, hour, 0, 0.0).expect("a time")
    }

    #[test]
    fn the_next_midnight_is_in_the_zone_of_now() {
        // 2026-12-05 00:00 at UTC+1 is 2026-12-04 23:00 UTC.
        let midnight = at(0, (2026, 12, 4), 23).to_unix();
        assert_eq!(next_midnight(&at(1, (2026, 12, 4), 15)), Some(midnight));
        assert_eq!(next_midnight(&at(1, (2026, 12, 4), 23)), Some(midnight));
        // At midnight itself, the next one.
        assert_eq!(next_midnight(&at(1, (2026, 12, 4), 0)), Some(midnight));
        // Over the end of a month, a year and a leap day.
        assert_eq!(
            next_midnight(&at(0, (2026, 12, 31), 12)),
            Some(at(0, (2027, 1, 1), 0).to_unix())
        );
        assert_eq!(
            next_midnight(&at(0, (2028, 2, 28), 12)),
            Some(at(0, (2028, 2, 29), 0).to_unix())
        );
    }

    #[gtk::test]
    fn a_watch_wakes_once_its_time_has_passed() {
        // A timer set for a second ago, as after a resume past midnight.
        let timer = timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC).expect("timer");
        let now = glib::DateTime::now_utc().expect("now").to_unix();
        let past = Itimerspec {
            it_interval: Timespec::default(),
            it_value: Timespec {
                tv_sec: now - 1,
                tv_nsec: 0,
            },
        };
        timerfd_settime(&timer, TimerfdTimerFlags::ABSTIME, &past).expect("set");
        let woken = Rc::new(Cell::new(0));
        let watch = DayWatch::watch(timer, {
            let woken = Rc::clone(&woken);
            move || woken.set(woken.get() + 1)
        });

        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_millis(200);
        while std::time::Instant::now() < deadline {
            context.iteration(false);
        }

        // Once: it is set for the next midnight since.
        assert_eq!(woken.get(), 1);
        drop(watch);
    }
}
