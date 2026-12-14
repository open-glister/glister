// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Frame timing under --profile, from the window's frame clock. While the
//! window draws frame after frame, scrolling or animating, it prints one
//! line per second: the frame rate, the longest interval between two
//! frames, and the time GTK spent laying out and painting. Nothing while
//! the window sits idle, but for a lone frame slow enough to be seen.
//!
//! Each frame clock cycle runs the phases it was asked for in order,
//! update, layout, paint, between a `before-paint` and an `after-paint`
//! it always runs. The recorder's handlers run after GTK's own for each
//! phase, so the time from one handler to the next is what GTK spent in
//! the later phase. Paint covers building the render nodes and handing
//! them to the GPU renderer; the GPU's own work shows in the frame rate,
//! which the frame clock holds back while the previous frame is not
//! presented yet.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::prelude::*;

/// A pause this long between two frames ends a run of drawing.
const RUN_PAUSE: Duration = Duration::from_millis(250);

/// How much of a run one line covers.
const SUMMARY_SPAN: Duration = Duration::from_secs(1);

/// A lone frame whose layout and paint take this long gets a line.
const SLOW_LONE_FRAME: Duration = Duration::from_millis(8);

/// The frames of a run of drawing since its last line.
struct FrameSpan {
    started_at: Instant,
    frames: u32,
    /// Intervals from a frame to the next that end in the span: one fewer
    /// than frames for the run's first span, which starts at its first
    /// frame; as many as frames for the next ones, which start at the
    /// frame before.
    intervals: u32,
    max_interval: Duration,
    layout_total: Duration,
    layout_max: Duration,
    paint_total: Duration,
    paint_max: Duration,
}

impl FrameSpan {
    fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            frames: 0,
            intervals: 0,
            max_interval: Duration::ZERO,
            layout_total: Duration::ZERO,
            layout_max: Duration::ZERO,
            paint_total: Duration::ZERO,
            paint_max: Duration::ZERO,
        }
    }

    fn add(&mut self, interval: Option<Duration>, layout: Duration, paint: Duration) {
        self.frames += 1;
        if let Some(interval) = interval {
            self.intervals += 1;
            self.max_interval = self.max_interval.max(interval);
        }
        self.layout_total += layout;
        self.layout_max = self.layout_max.max(layout);
        self.paint_total += paint;
        self.paint_max = self.paint_max.max(paint);
    }

    fn is_worth_reporting(&self) -> bool {
        self.frames > 1 || self.layout_max + self.paint_max >= SLOW_LONE_FRAME
    }

    fn fps(&self, ended_at: Instant) -> f64 {
        let elapsed = ended_at - self.started_at;
        if elapsed.is_zero() {
            0.0
        } else {
            f64::from(self.intervals) / elapsed.as_secs_f64()
        }
    }

    /// Print the span's line; its frame rate.
    fn report(&self, ended_at: Instant) -> f64 {
        let frames = self.frames.max(1);
        let elapsed = ended_at - self.started_at;
        let fps = self.fps(ended_at);
        glister_profiler::profile!(
            "frames: {} in {:.0}ms, {fps:.1} fps, interval max {:.1}ms, layout avg {:.2} max {:.2}ms, paint avg {:.2} max {:.2}ms",
            self.frames,
            ms(elapsed),
            ms(self.max_interval),
            ms(self.layout_total / frames),
            ms(self.layout_max),
            ms(self.paint_total / frames),
            ms(self.paint_max),
        );
        fps
    }
}

/// When the phases of the cycle under way ended.
struct CyclePhases {
    started: Instant,
    update_done: Option<Instant>,
    layout_done: Option<Instant>,
    paint_done: Option<Instant>,
}

#[derive(Default)]
struct FrameRecorder {
    cycle: Option<CyclePhases>,
    last_paint_done: Option<Instant>,
    span: Option<FrameSpan>,
}

impl FrameRecorder {
    fn cycle_started(&mut self, now: Instant) {
        self.cycle = Some(CyclePhases {
            started: now,
            update_done: None,
            layout_done: None,
            paint_done: None,
        });
    }

    fn phase_done(&mut self, phase: fn(&mut CyclePhases) -> &mut Option<Instant>, now: Instant) {
        if let Some(cycle) = self.cycle.as_mut() {
            *phase(cycle) = Some(now);
        }
    }

    /// Record the cycle that just ended, if it drew a frame. The frame
    /// rate of the line this printed, if any.
    fn cycle_ended(&mut self) -> Option<f64> {
        let cycle = self.cycle.take()?;
        let paint_done = cycle.paint_done?;
        let mut reported = None;
        let update_done = cycle.update_done.unwrap_or(cycle.started);
        let layout_done = cycle.layout_done.unwrap_or(update_done);
        let previous_paint_done = self.last_paint_done.replace(paint_done);
        let interval = previous_paint_done.map(|previous| paint_done.duration_since(previous));
        let continues_run = interval.is_some_and(|interval| interval < RUN_PAUSE);
        if !continues_run
            && let (Some(span), Some(ended_at)) = (
                self.span.take().filter(FrameSpan::is_worth_reporting),
                previous_paint_done,
            )
        {
            reported = Some(span.report(ended_at));
        }
        let span = self.span.get_or_insert_with(|| FrameSpan::new(paint_done));
        span.add(
            interval.filter(|_| continues_run),
            layout_done - update_done,
            paint_done - layout_done,
        );
        if paint_done - span.started_at >= SUMMARY_SPAN {
            reported = Some(span.report(paint_done));
            self.span = Some(FrameSpan::new(paint_done));
        }
        reported
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Under --profile, reports `what` with the time from `started` to the
/// end of the next frame `widget`'s window paints.
pub fn next_paint(widget: &impl IsA<gtk::Widget>, started: Instant, what: String) {
    if !glister_profiler::enabled() {
        return;
    }
    let Some(clock) = widget.frame_clock() else {
        return;
    };
    let handler: Rc<RefCell<Option<gtk::glib::SignalHandlerId>>> = Rc::default();
    let own = Rc::clone(&handler);
    handler.replace(Some(clock.connect_after_paint(move |clock| {
        glister_profiler::profile!(
            "{what} after {:.1}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        if let Some(handler) = own.take() {
            clock.disconnect(handler);
        }
    })));
}

/// Record the frame timing of `window`, a window, once it is realized. A no-op
/// unless profiling is enabled.
pub fn install(window: &impl IsA<gtk::Widget>) {
    if !glister_profiler::enabled() {
        return;
    }
    window.connect_realize(|window| {
        let Some(frame_clock) = window.frame_clock() else {
            return;
        };
        let recorder = Rc::new(RefCell::new(FrameRecorder::default()));
        let on_before_paint = recorder.clone();
        frame_clock.connect_before_paint(move |_| {
            on_before_paint.borrow_mut().cycle_started(Instant::now());
        });
        let on_update = recorder.clone();
        frame_clock.connect_update(move |_| {
            on_update
                .borrow_mut()
                .phase_done(|cycle| &mut cycle.update_done, Instant::now());
        });
        let on_layout = recorder.clone();
        frame_clock.connect_layout(move |_| {
            on_layout
                .borrow_mut()
                .phase_done(|cycle| &mut cycle.layout_done, Instant::now());
        });
        let on_paint = recorder.clone();
        frame_clock.connect_paint(move |_| {
            on_paint
                .borrow_mut()
                .phase_done(|cycle| &mut cycle.paint_done, Instant::now());
        });
        frame_clock.connect_after_paint(move |_| {
            recorder.borrow_mut().cycle_ended();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_rate_reads_the_same_in_every_line() {
        let interval = Duration::from_secs(1) / 90;
        let start = Instant::now();
        let mut recorder = FrameRecorder::default();
        let mut rates = Vec::new();
        for frame in 0..400 {
            let paint_done = start + interval * frame;
            recorder.cycle_started(paint_done);
            recorder.phase_done(|cycle| &mut cycle.paint_done, paint_done);
            rates.extend(recorder.cycle_ended());
        }
        assert!(rates.len() >= 3, "{rates:?}");
        for rate in rates {
            assert!((rate - 90.0).abs() < 0.01, "{rate}");
        }
    }
}
