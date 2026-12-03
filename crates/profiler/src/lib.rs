// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

#![forbid(unsafe_code)]

//! Startup and performance landmarks, silent unless --profile.
//!
//! Profiling is process-global because the landmarks cross crate
//! boundaries during startup. The macros branch before evaluating their
//! formatting arguments, so a disabled landmark costs one atomic load.

use std::{
    fmt,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Enable profiler output for the current process.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// Whether profiler landmarks are enabled for this process.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Emit one profiler record to stderr. Call sites use the `profile!` and
/// `profile_mark!` macros so that disabled formatting stays free.
#[doc(hidden)]
pub fn emit(arguments: fmt::Arguments<'_>) {
    if enabled() {
        eprintln!("{}", record(arguments));
    }
}

fn record(arguments: fmt::Arguments<'_>) -> String {
    format!("[PROFILE] {arguments}")
}

/// A monotonic clock for a related group of landmarks.
#[derive(Clone, Copy, Debug)]
pub struct ProfileScope {
    started_at: Instant,
}

impl ProfileScope {
    /// Start a scope only when profiling is enabled.
    pub fn start() -> Option<Self> {
        enabled().then(|| Self {
            started_at: Instant::now(),
        })
    }

    /// Milliseconds since the scope started.
    pub fn elapsed_ms(self) -> f64 {
        self.started_at.elapsed().as_secs_f64() * 1000.0
    }
}

/// Emit a profiler record without elapsed time.
#[macro_export]
macro_rules! profile {
    ($($argument:tt)*) => {{
        if $crate::enabled() {
            $crate::emit(format_args!($($argument)*));
        }
    }};
}

/// Emit a profiler record stamped with the time elapsed in an
/// `Option<ProfileScope>`; nothing when the scope is `None`.
#[macro_export]
macro_rules! profile_mark {
    ($scope:expr, $($argument:tt)*) => {{
        if let Some(scope) = ($scope).as_ref() {
            $crate::emit(format_args!(
                "{:>8.1}ms {}",
                scope.elapsed_ms(),
                format_args!($($argument)*)
            ));
        }
    }};
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    static ARGUMENT_EVALUATED: AtomicBool = AtomicBool::new(false);

    fn mark_argument_evaluated() -> &'static str {
        ARGUMENT_EVALUATED.store(true, Ordering::Relaxed);
        "evaluated"
    }

    // A single test owns the process-global switch, so no two tests race
    // on it.
    #[test]
    fn landmarks_are_free_when_disabled_and_prefixed_when_enabled() {
        assert!(ProfileScope::start().is_none());
        profile!("silent {}", mark_argument_evaluated());
        profile_mark!(
            ProfileScope::start(),
            "silent {}",
            mark_argument_evaluated()
        );
        assert!(!ARGUMENT_EVALUATED.load(Ordering::Relaxed));

        enable();
        assert!(ProfileScope::start().is_some());
        assert_eq!(record(format_args!("first idle")), "[PROFILE] first idle");
    }
}
