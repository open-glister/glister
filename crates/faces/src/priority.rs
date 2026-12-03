// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Idle CPU and I/O priority for the face worker process.
//!
//! The workspace denies `unsafe_code`; this module is an audited exception
//! that wraps two Linux syscalls without a safe wrapper in `std`:
//! `sched_setscheduler(SCHED_IDLE)` (the thread runs only when a CPU has
//! nothing else to do) and `ioprio_set` (idle I/O class, absent from glibc).
//! Both are always allowed for one's own threads, without privileges.
//!
//! Both apply to the calling thread and are inherited by the threads and
//! processes it creates afterwards (ONNX Runtime's, glycin's sandboxed
//! loaders): call [`make_current_thread_idle`] before spawning any.

#![allow(unsafe_code)]

use std::io;

/// Switches the calling thread to `SCHED_IDLE` and the idle I/O class.
pub fn make_current_thread_idle() -> io::Result<()> {
    let parameters = libc::sched_param { sched_priority: 0 };
    // SAFETY: `pid` 0 targets the calling thread; `parameters` is a valid,
    // initialised `sched_param` that outlives the call. SCHED_IDLE requires
    // a static priority of 0.
    if unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &parameters) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // <linux/ioprio.h>: IOPRIO_WHO_PROCESS = 1 (who 0: the calling
    // thread), class shift 13, IOPRIO_CLASS_IDLE = 3 (no data level).
    const IOPRIO_WHO_PROCESS: libc::c_long = 1;
    const IOPRIO_CLASS_IDLE: libc::c_long = 3 << 13;
    // SAFETY: plain integer arguments; no pointer crosses the boundary.
    if unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0,
            IOPRIO_CLASS_IDLE,
        )
    } == -1
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::make_current_thread_idle;

    #[test]
    fn idle_priority_applies_and_is_inherited() {
        std::thread::spawn(|| {
            make_current_thread_idle().expect("unprivileged threads may idle themselves");
            // SAFETY: `pid` 0 reads the calling thread's own policy.
            let own = unsafe { libc::sched_getscheduler(0) };
            assert_eq!(own, libc::SCHED_IDLE);
            let child = std::thread::spawn(|| {
                // SAFETY: as above.
                unsafe { libc::sched_getscheduler(0) }
            });
            assert_eq!(child.join().expect("no panic"), libc::SCHED_IDLE);
            // SAFETY: integer arguments only (IOPRIO_WHO_PROCESS, self).
            let io = unsafe {
                libc::syscall(libc::SYS_ioprio_get, 1 as libc::c_long, 0 as libc::c_long)
            };
            assert_eq!(io >> 13, 3, "idle I/O class");
        })
        .join()
        .expect("no panic");
    }
}
