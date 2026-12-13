// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's video playback: a video shown outside a slideshow plays
//! at once, with its sound, under minimal controls (play or pause, a seek
//! bar between the elapsed and total times, mute).
//!
//! GStreamer's `playbin` reads the file and picks each decoder by rank,
//! so VA-API hardware decoders are used when installed; nothing forces
//! them. Frames go to `gtk4paintablesink` (gst-plugins-rs), whose
//! paintable the [`PictureView`] draws in place of the poster from the
//! first frame on: until then, the poster shows. The sink takes DMA-BUF
//! frames, so hardware-decoded frames reach the GPU without a copy where
//! the display allows it, and it applies the rotation phones record.
//!
//! The GTK thread never calls into the pipeline once it runs: the sink
//! waits for the GTK thread during some state changes, while the
//! pipeline's own locks are held, so a query from the GTK thread then
//! would wait forever. State changes, seeks, mute and the position
//! queries run on a thread of the player's own, in order, which reports
//! the position back; the bus is watched from the GTK thread, which does
//! not block. Dropping the player stops its pipeline (`NULL`) on that
//! thread, then lets go of it on the GTK thread, where the sink was made.
//!
//! The timeline's tiles play their videos through the same player
//! ([`preview`]): looping from the start, and without sound, as the
//! pipeline has no audio sink (`playbin` still decodes the audio stream
//! it finds, then drops it).
//!
//! Edit, on a video, trims it, under the controls: a strip of the video's
//! frames from end to end ([`TrimStrip`]), whose two handles are dragged
//! to the start and the end while the video follows them, and a row that
//! sets either at the position shown. Trim… hands them over
//! ([`VideoPlayback::connect_trim`]); the main window asks before the file
//! is written again ([`crate::source::VideoEdit::Trim`]).
//!
//! A Motion Photo's clip plays through it too ([`clip`]), once, with its
//! sound, from its bytes inside the photo: `playbin` reads them from an
//! `appsrc` that reads that range of the file, on GStreamer's streaming
//! thread, in place. Nothing is copied or extracted, and the photo is
//! only read.

use std::{
    cell::{Cell, RefCell},
    fs::File,
    ops,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, OnceLock, PoisonError, mpsc},
    time::{Duration, Instant},
};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gtk::{gdk, glib, prelude::*};

use crate::{
    format, frame_profile,
    header::set_icon_label,
    hover_preview::Playing,
    notifications::Notifications,
    picture_view::PictureView,
    source::{EmbeddedVideo, LibrarySource, LocalFuture},
    trim_strip::{self, TrimStrip},
};

/// How often the elapsed time and the seek bar follow the video.
const TICK: Duration = Duration::from_millis(200);

/// How much of an embedded video is read at once when `playbin` pushes
/// it rather than pulls it, which says how much it wants.
const CHUNK: u32 = 256 * 1024;

/// The seek bar's width.
const SEEK_WIDTH: i32 = 360;

/// GStreamer initialised and the player's plugins loaded, once per
/// process, on a thread of their own: the first time takes tens of
/// milliseconds (the registry, then the GTK 4 sink's library), too long
/// for the GTK thread.
async fn gstreamer() -> Result<(), String> {
    static LOADED: OnceLock<Result<(), String>> = OnceLock::new();
    if let Some(loaded) = LOADED.get() {
        return loaded.clone();
    }
    let (done, loaded) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("glister-video-load".to_owned())
        .spawn(move || {
            let _ = done.send_blocking(LOADED.get_or_init(load).clone());
        })
        .map_err(|error| error.to_string())?;
    loaded
        .recv()
        .await
        .map_err(|_| "GStreamer could not be loaded".to_owned())?
}

fn load() -> Result<(), String> {
    gst::init().map_err(|error| error.to_string())?;
    for (element, package) in [
        ("playbin", "gstreamer1.0-plugins-base"),
        ("gtk4paintablesink", "gstreamer1.0-gtk4"),
    ] {
        gst::ElementFactory::find(element)
            .and_then(|factory| factory.load().ok())
            .ok_or_else(|| format!("GStreamer's {element} ({package}) is not installed"))?;
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Every pipeline started, for tests to follow.
    static PIPELINES: RefCell<Vec<glib::WeakRef<gst::Element>>> = RefCell::default();
}

/// The pipelines started on this thread, in order, while they live: for
/// tests.
#[cfg(test)]
pub fn pipelines() -> Vec<glib::WeakRef<gst::Element>> {
    PIPELINES.with(|pipelines| pipelines.borrow().clone())
}

/// What a player plays.
#[derive(Clone, Copy)]
enum Media<'a> {
    /// A video file.
    File(&'a Path),
    /// A video inside another file.
    Embedded(&'a EmbeddedVideo),
}

/// What a player does with a video's sound.
#[derive(Clone, Copy)]
enum Sound {
    /// Plays it, muted or not; the mute button switches it.
    Played { muted: bool },
    /// Never plays it: the pipeline has no audio sink.
    Skipped,
}

/// What the player's thread does, in order.
enum Step {
    State(gst::State),
    Seek(gst::ClockTime),
    Mute(bool),
}

/// What the player's thread reports after each step, and every [`TICK`]
/// while the video can move.
struct Progress {
    position: Option<Duration>,
    duration: Option<Duration>,
    /// The video decoder `playbin` picked, reported once, for --profile.
    decoder: Option<String>,
}

/// What the pipeline's bus tells the controls.
enum Event {
    Ended,
    Failed(String),
}

/// One video's pipeline.
struct Player {
    paintable: gdk::Paintable,
    steps: mpsc::Sender<Step>,
    _watch: gst::bus::BusWatchGuard,
    /// Hands the thread's reports to the controls.
    following: glib::JoinHandle<()>,
}

impl Player {
    /// A pipeline for `media`, its frames in its paintable, `playing` or
    /// paused on its first frame, with its `sound`; `looping`, it starts
    /// over at its end instead of ending. `event` gets what its bus says
    /// and `progress` what its thread reports, on the GTK thread.
    /// GStreamer must be loaded ([`gstreamer`]).
    fn start(
        media: Media<'_>,
        playing: bool,
        sound: Sound,
        looping: bool,
        event: impl Fn(Event) + 'static,
        progress: impl Fn(Progress) + 'static,
    ) -> Result<Self, String> {
        let uri = match media {
            Media::File(path) => {
                let path = std::path::absolute(path).map_err(|error| error.to_string())?;
                glib::filename_to_uri(path, None).map_err(|error| error.to_string())?
            }
            Media::Embedded(_) => "appsrc://".into(),
        };
        let sink = gst::ElementFactory::make("gtk4paintablesink")
            .build()
            .map_err(|error| error.to_string())?;
        // Made on the GTK thread, as the sink requires.
        let paintable = sink.property::<gdk::Paintable>("paintable");
        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", uri.as_str())
            .property("video-sink", &sink)
            .build()
            .map_err(|error| error.to_string())?;
        if let Media::Embedded(video) = media {
            let video = video.clone();
            // Emitted as `playbin` makes its source, on the player's
            // thread.
            playbin.connect("source-setup", false, move |values| {
                if let Some(source) = values
                    .get(1)
                    .and_then(|value| value.get::<gst::Element>().ok())
                    .and_then(|source| source.downcast::<gst_app::AppSrc>().ok())
                {
                    feed(&source, &video);
                }
                None
            });
        }
        match sound {
            Sound::Played { muted } => playbin.set_property("mute", muted),
            Sound::Skipped => without_sound(&playbin)?,
        }
        let bus = playbin.bus().ok_or("a pipeline without a bus")?;
        let (steps, received) = mpsc::channel();
        let restart = steps.clone();
        let watch = bus
            .add_watch_local(move |_, message| {
                match message.view() {
                    gst::MessageView::Eos(_) if looping => {
                        let _ = restart.send(Step::Seek(gst::ClockTime::ZERO));
                    }
                    gst::MessageView::Eos(_) => event(Event::Ended),
                    gst::MessageView::Error(failure) => {
                        event(Event::Failed(failure.error().to_string()));
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .map_err(|error| error.to_string())?;
        #[cfg(test)]
        PIPELINES.with(|pipelines| pipelines.borrow_mut().push(playbin.downgrade()));
        let (report, reports) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("glister-video".to_owned())
            .spawn(move || run(playbin, &received, &report))
            .map_err(|error| error.to_string())?;
        let following = glib::spawn_future_local(async move {
            while let Ok(report) = reports.recv().await {
                progress(report);
            }
        });
        let player = Self {
            paintable,
            steps,
            _watch: watch,
            following,
        };
        player.step(Step::State(if playing {
            gst::State::Playing
        } else {
            gst::State::Paused
        }));
        Ok(player)
    }

    fn step(&self, step: Step) {
        // The thread lives as long as the player.
        let _ = self.steps.send(step);
    }
}

/// Has `source` give `video`'s bytes, as `playbin` asks for them, in
/// order or not: they are read from the file on the thread that asks, and
/// an error reading them stops the pipeline.
fn feed(source: &gst_app::AppSrc, video: &EmbeddedVideo) {
    source.set_stream_type(gst_app::AppStreamType::RandomAccess);
    source.set_size(i64::try_from(video.length).unwrap_or(i64::MAX));
    let range = Arc::new(Mutex::new(Range {
        video: video.clone(),
        file: None,
        position: 0,
    }));
    let seek = Arc::clone(&range);
    source.set_callbacks(
        gst_app::AppSrcCallbacks::builder()
            .need_data(move |source, wanted| {
                // `u32::MAX`: as much as there is.
                let wanted = if wanted == u32::MAX { CHUNK } else { wanted };
                // A range is whole between reads: one that panicked
                // left it as it was.
                let read = range
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .read(wanted);
                match read {
                    Ok(Some(bytes)) => {
                        let _ = source.push_buffer(gst::Buffer::from_mut_slice(bytes));
                    }
                    Ok(None) => {
                        let _ = source.end_of_stream();
                    }
                    Err(error) => {
                        gst::element_error!(
                            source,
                            gst::ResourceError::Read,
                            ("Cannot read the video: {error}")
                        );
                    }
                }
            })
            .seek_data(move |_, offset| {
                seek.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .seek(offset)
            })
            .build(),
    );
}

/// Where an embedded video's bytes are read.
struct Range {
    video: EmbeddedVideo,
    /// Opened at the first read, on the streaming thread.
    file: Option<File>,
    /// From the video's start.
    position: u64,
}

impl Range {
    /// The next `wanted` bytes, fewer at the video's end or where the file
    /// ends first, or `None` past them.
    fn read(&mut self, wanted: u32) -> std::io::Result<Option<Vec<u8>>> {
        let left = self.video.length.saturating_sub(self.position);
        let wanted = u64::from(wanted).min(left);
        if wanted == 0 {
            return Ok(None);
        }
        let file = match &mut self.file {
            Some(file) => file,
            empty => empty.insert(File::open(&self.video.file)?),
        };
        let mut bytes = vec![0; wanted as usize];
        let mut filled = 0;
        while filled < bytes.len() {
            let at = self.video.offset + self.position + filled as u64;
            match file.read_at(&mut bytes[filled..], at)? {
                // The file ends before the video does: it was cut.
                0 => break,
                read => filled += read,
            }
        }
        if filled == 0 {
            return Ok(None);
        }
        bytes.truncate(filled);
        self.position += filled as u64;
        Ok(Some(bytes))
    }

    /// Reads on from `position`, if it is in the video.
    fn seek(&mut self, position: u64) -> bool {
        let inside = position <= self.video.length;
        if inside {
            self.position = position;
        }
        inside
    }
}

/// Takes the audio and subtitle streams out of what `playbin` plays: it
/// then makes no audio sink.
fn without_sound(playbin: &gst::Element) -> Result<(), String> {
    let flags = playbin.property_value("flags");
    let video_only = glib::FlagsClass::with_type(flags.type_())
        .and_then(|class| {
            class
                .builder_with_value(flags)?
                .unset_by_nick("audio")
                .unset_by_nick("text")
                .build()
        })
        .ok_or("playbin without its flags")?;
    playbin.set_property_from_value("flags", &video_only);
    Ok(())
}

/// Runs `then` once `paintable` holds its first frame.
pub fn on_first_frame(paintable: &gdk::Paintable, then: impl FnOnce() + 'static) {
    let then = Cell::new(Some(then));
    let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
    let own = Rc::clone(&handler);
    handler.set(Some(paintable.connect_invalidate_contents(
        move |paintable| {
            if paintable.intrinsic_width() <= 0 {
                return;
            }
            if let Some(handler) = own.take() {
                paintable.disconnect(handler);
            }
            if let Some(then) = then.take() {
                then();
            }
        },
    )));
}

/// Plays the video `file` for a tile of the timeline: without sound,
/// looping, its frames in the paintable of what it returns, from the
/// first one on; dropping that stops and lets go of its pipeline.
/// Loads GStreamer first if need be, off the GTK thread.
pub fn preview(file: PathBuf) -> LocalFuture<Result<Playing, String>> {
    Box::pin(async move {
        gstreamer().await?;
        let player = Player::start(
            Media::File(&file),
            true,
            Sound::Skipped,
            true,
            |_| {},
            |_| {},
        )?;
        Ok(Playing {
            paintable: player.paintable.clone(),
            pipeline: Box::new(player),
        })
    })
}

/// Plays `video`, a Motion Photo's clip, once, with its sound, its frames
/// in the paintable of what it returns, from the first one on; dropping
/// that stops and lets go of its pipeline. `ended` gets `None` once it
/// played to its end, or why it stopped, on the GTK thread. Loads
/// GStreamer first if need be, off the GTK thread.
pub fn clip(
    video: EmbeddedVideo,
    ended: impl Fn(Option<String>) + 'static,
) -> LocalFuture<Result<Playing, String>> {
    Box::pin(async move {
        gstreamer().await?;
        let player = Player::start(
            Media::Embedded(&video),
            true,
            Sound::Played { muted: false },
            false,
            move |event| match event {
                Event::Ended => ended(None),
                Event::Failed(error) => ended(Some(error)),
            },
            |_| {},
        )?;
        Ok(Playing {
            paintable: player.paintable.clone(),
            pipeline: Box::new(player),
        })
    })
}

impl Drop for Player {
    fn drop(&mut self) {
        // The thread stops the pipeline once the steps end.
        self.following.abort();
    }
}

/// The player's thread: runs `received` steps on `pipeline` in order and
/// reports its position after each, and every [`TICK`] while it can move:
/// a pipeline paused on its frame is left alone until the next step. Once
/// the player is gone, stops the pipeline and hands it back to the GTK
/// thread.
fn run(
    pipeline: gst::Element,
    received: &mpsc::Receiver<Step>,
    report: &async_channel::Sender<Progress>,
) {
    let time =
        |value: Option<gst::ClockTime>| value.map(|time| Duration::from_nanos(time.nseconds()));
    let mut decoder_told = !glister_profiler::enabled();
    // A step received while looking for a later seek.
    let mut ahead = None;
    let mut playing = false;
    // Paused on its frame, and said so: nothing changes before a step.
    let mut at_rest = false;
    loop {
        let step = match ahead.take() {
            Some(step) => Ok(step),
            None if at_rest => received
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            None => received.recv_timeout(TICK),
        };
        match step {
            Ok(Step::State(state)) => {
                playing = state == gst::State::Playing;
                let _ = pipeline.set_state(state);
            }
            Ok(Step::Seek(mut position)) => {
                // Of seeks that came faster than they are made (a handle
                // dragged), only the last one is.
                loop {
                    match received.try_recv() {
                        Ok(Step::Seek(later)) => position = later,
                        Ok(other) => {
                            ahead = Some(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let _ = pipeline
                    .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, position);
            }
            Ok(Step::Mute(muted)) => pipeline.set_property("mute", muted),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        // Read before the position, so that the last report is of the
        // frame the pipeline rests on.
        at_rest = !playing
            && pipeline.state(gst::ClockTime::ZERO).0 == Ok(gst::StateChangeSuccess::Success);
        let position = time(pipeline.query_position::<gst::ClockTime>());
        let decoder = if decoder_told || position.is_none() {
            None
        } else {
            decoder_told = true;
            Some(decoder(&pipeline).unwrap_or_else(|| "no video decoder".to_owned()))
        };
        let _ = report.try_send(Progress {
            position,
            duration: time(pipeline.query_duration::<gst::ClockTime>()),
            decoder,
        });
    }
    let _ = pipeline.set_state(gst::State::Null);
    glib::MainContext::default().invoke(move || drop(pipeline));
}

/// The video decoder `pipeline` holds, if any.
fn decoder(pipeline: &gst::Element) -> Option<String> {
    pipeline
        .downcast_ref::<gst::Bin>()?
        .iterate_recurse()
        .into_iter()
        .flatten()
        .filter_map(|element| element.factory())
        .find(|factory| {
            factory
                .metadata(gst::ELEMENT_METADATA_KLASS)
                .is_some_and(|klass| klass.contains("Decoder") && klass.contains("Video"))
        })
        .map(|factory| factory.name().to_string())
}

/// The video open in the viewer.
struct Open {
    item: crate::source::ItemId,
    /// Asking the library for the file.
    finding: Option<glib::JoinHandle<()>>,
    player: Option<Player>,
    playing: bool,
    /// It played to its end: playing starts it over.
    ended: bool,
    /// Its first frame is shown.
    shown: bool,
    /// Where it is, as last reported.
    position: Duration,
    /// Its duration, as the library knows it until the pipeline does.
    duration: Duration,
    /// When it was opened, for --profile.
    opened: Instant,
    /// Its file, once found.
    file: Option<PathBuf>,
    /// What a trim keeps, while the trim row is shown.
    trim: Option<ops::Range<Duration>>,
    /// Filling the trim strip with its frames, while the row is shown.
    strip: Option<glib::JoinHandle<()>>,
}

/// What hears a video trimmed: the video, the file it was trimmed on and
/// what it keeps.
type Trimmed = Rc<dyn Fn(crate::source::ItemId, PathBuf, ops::Range<Duration>)>;

/// What a video is trimmed with: the strip of its frames, over a row.
struct TrimRow {
    widget: gtk::Box,
    strip: TrimStrip,
    start: gtk::Button,
    end: gtk::Button,
    cancel: gtk::Button,
    trim: gtk::Button,
}

impl TrimRow {
    fn new() -> Self {
        let button = |tooltip: &str| {
            let button = gtk::Button::new();
            button.set_tooltip_text(Some(tooltip));
            // The picture keeps the focus, and with it Space and the
            // arrows.
            button.set_focus_on_click(false);
            button
        };
        let start = button("Start here");
        let end = button("End here");
        let cancel = button("Close without trimming");
        cancel.set_label("Cancel");
        cancel.add_css_class("flat");
        let trim = button("Trim the video to what is kept");
        trim.set_label("Trim…");
        trim.add_css_class("suggested-action");
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for part in [
            start.upcast_ref::<gtk::Widget>(),
            end.upcast_ref(),
            spacer.upcast_ref(),
            cancel.upcast_ref(),
            trim.upcast_ref(),
        ] {
            row.append(part);
        }
        let strip = TrimStrip::default();
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.add_css_class("video-trim");
        widget.append(&strip);
        widget.append(&row);
        widget.set_visible(false);
        Self {
            widget,
            strip,
            start,
            end,
            cancel,
            trim,
        }
    }
}

/// The controls, and the video they play.
pub struct VideoPlayback {
    /// The controls' pane, to lay over the viewer's picture.
    pub widget: gtk::Box,
    play: gtk::Button,
    elapsed: gtk::Label,
    seek: gtk::Scale,
    total: gtk::Label,
    mute: gtk::ToggleButton,
    trim_row: TrimRow,
    /// Hears what a trim keeps of which video.
    trimmed: RefCell<Option<Trimmed>>,
    source: Rc<dyn LibrarySource>,
    picture: PictureView,
    notifications: Notifications,
    open: RefCell<Option<Open>>,
    /// Whether the controls are shown while a video is open: they come
    /// and go with the viewer's header.
    revealed: Cell<bool>,
}

fn control(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    set_icon_label(&button, tooltip);
    button.add_css_class("flat");
    button.add_css_class("circular");
    // The picture keeps the focus, and with it Space and the arrows.
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

fn time_label() -> gtk::Label {
    let label = gtk::Label::new(Some("0:00"));
    label.add_css_class("numeric");
    label
}

impl VideoPlayback {
    /// Controls that play the videos of `source` over `picture`, telling
    /// failures through `notifications`.
    pub fn new(
        source: Rc<dyn LibrarySource>,
        picture: &PictureView,
        notifications: &Notifications,
    ) -> Rc<Self> {
        let play = control("media-playback-pause-symbolic", "Pause (Space)");
        let elapsed = time_label();
        let seek = gtk::Scale::new(gtk::Orientation::Horizontal, None::<&gtk::Adjustment>);
        seek.set_draw_value(false);
        seek.set_size_request(SEEK_WIDTH, -1);
        seek.set_valign(gtk::Align::Center);
        seek.set_focus_on_click(false);
        seek.set_can_focus(false);
        seek.set_tooltip_text(Some("Seek"));
        let total = time_label();
        let mute = gtk::ToggleButton::new();
        mute.set_icon_name("audio-volume-high-symbolic");
        set_icon_label(&mute, "Mute");
        mute.add_css_class("flat");
        mute.add_css_class("circular");
        mute.set_focus_on_click(false);
        mute.set_can_focus(false);
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for part in [
            play.upcast_ref::<gtk::Widget>(),
            elapsed.upcast_ref(),
            seek.upcast_ref(),
            total.upcast_ref(),
            mute.upcast_ref(),
        ] {
            bar.append(part);
        }
        let trim_row = TrimRow::new();
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        widget.add_css_class("video-controls");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_visible(false);
        widget.append(&bar);
        widget.append(&trim_row.widget);
        let playback = Rc::new(Self {
            widget,
            play,
            elapsed,
            seek,
            total,
            mute,
            trim_row,
            trimmed: RefCell::default(),
            source,
            picture: picture.clone(),
            notifications: notifications.clone(),
            open: RefCell::default(),
            revealed: Cell::new(false),
        });
        let weak = Rc::downgrade(&playback);
        playback.play.connect_clicked(move |_| {
            if let Some(playback) = weak.upgrade() {
                playback.toggle();
            }
        });
        let weak = Rc::downgrade(&playback);
        playback.seek.connect_change_value(move |_, _, seconds| {
            if let Some(playback) = weak.upgrade() {
                playback.seek_to(Duration::from_secs_f64(seconds.max(0.0)));
            }
            glib::Propagation::Proceed
        });
        playback.connect_trim_row();
        let weak = Rc::downgrade(&playback);
        playback.mute.connect_toggled(move |mute| {
            let muted = mute.is_active();
            let (icon, tooltip) = if muted {
                ("audio-volume-muted-symbolic", "Unmute")
            } else {
                ("audio-volume-high-symbolic", "Mute")
            };
            mute.set_icon_name(icon);
            set_icon_label(mute, tooltip);
            if let Some(playback) = weak.upgrade()
                && let Some(open) = playback.open.borrow().as_ref()
                && let Some(player) = &open.player
            {
                player.step(Step::Mute(muted));
            }
        });
        playback
    }

    /// Plays the video `item`, `duration` long, from the file `file` will
    /// give, unless it is the one open; until its first frame, the
    /// picture shows its poster. Call it once the picture shows the item.
    pub fn open(
        self: &Rc<Self>,
        item: crate::source::ItemId,
        file: crate::source::LocalFuture<Option<PathBuf>>,
        duration: Duration,
    ) {
        if let Some(open) = self.open.borrow().as_ref().filter(|open| open.item == item) {
            // Shown again: its frames replace the poster again.
            if let Some(player) = open.player.as_ref().filter(|_| open.shown) {
                self.picture.set_video(Some(&player.paintable));
            }
            return;
        }
        self.stop();
        let weak = Rc::downgrade(self);
        let finding = glib::spawn_future_local(async move {
            let file = file.await;
            let loaded = gstreamer().await;
            if let Some(playback) = weak.upgrade() {
                playback.found(item, file, loaded);
            }
        });
        self.open.replace(Some(Open {
            item,
            finding: Some(finding),
            player: None,
            playing: true,
            ended: false,
            shown: false,
            position: Duration::ZERO,
            duration,
            opened: Instant::now(),
            file: None,
            trim: None,
            strip: None,
        }));
        self.show_state();
        self.show_times(Duration::ZERO, duration);
        self.widget.set_visible(self.revealed.get());
    }

    /// The library found the file of `item`, or has none, and GStreamer
    /// is `loaded`, or cannot be.
    fn found(
        self: &Rc<Self>,
        item: crate::source::ItemId,
        file: Option<PathBuf>,
        loaded: Result<(), String>,
    ) {
        let playing = {
            let mut open = self.open.borrow_mut();
            let Some(open) = open.as_mut().filter(|open| open.item == item) else {
                return;
            };
            open.finding = None;
            open.file.clone_from(&file);
            open.playing
        };
        let Some(file) = file else {
            self.stop();
            return;
        };
        let started = loaded.and_then(|()| {
            let (weak, also) = (Rc::downgrade(self), Rc::downgrade(self));
            Player::start(
                Media::File(&file),
                playing,
                Sound::Played {
                    muted: self.mute.is_active(),
                },
                false,
                move |event| {
                    if let Some(playback) = weak.upgrade() {
                        playback.event(item, event);
                    }
                },
                move |progress| {
                    if let Some(playback) = also.upgrade() {
                        playback.progressed(item, progress);
                    }
                },
            )
        });
        let player = match started {
            Ok(player) => player,
            Err(error) => {
                self.stop();
                self.notifications
                    .show(&format!("Cannot play this video: {error}"));
                return;
            }
        };
        // The first frame replaces the poster.
        let weak = Rc::downgrade(self);
        on_first_frame(&player.paintable, move || {
            if let Some(playback) = weak.upgrade() {
                playback.first_frame(item);
            }
        });
        if let Some(open) = self.open.borrow_mut().as_mut() {
            open.player = Some(player);
        }
    }

    /// The first frame of `item` is decoded: the picture shows the video.
    fn first_frame(&self, item: crate::source::ItemId) {
        let mut open = self.open.borrow_mut();
        let Some(open) = open.as_mut().filter(|open| open.item == item) else {
            return;
        };
        let Some(player) = &open.player else {
            return;
        };
        open.shown = true;
        self.picture.set_video(Some(&player.paintable));
        frame_profile::next_paint(
            &self.picture,
            open.opened,
            "viewer: video opened, first frame".to_owned(),
        );
    }

    /// The pipeline of `item` reported where it is.
    fn progressed(&self, item: crate::source::ItemId, progress: Progress) {
        let (position, duration) = {
            let mut open = self.open.borrow_mut();
            let Some(open) = open.as_mut().filter(|open| open.item == item) else {
                return;
            };
            if let Some(decoder) = progress.decoder {
                glister_profiler::profile!("viewer: video decoded by {decoder}");
            }
            open.position = progress.position.unwrap_or(open.position);
            open.duration = progress.duration.unwrap_or(open.duration);
            (open.position, open.duration)
        };
        self.show_times(position, duration);
    }

    fn event(&self, item: crate::source::ItemId, event: Event) {
        if self
            .open
            .borrow()
            .as_ref()
            .is_none_or(|open| open.item != item)
        {
            return;
        }
        match event {
            Event::Ended => {
                if let Some(open) = self.open.borrow_mut().as_mut() {
                    open.playing = false;
                    open.ended = true;
                    if let Some(player) = &open.player {
                        player.step(Step::State(gst::State::Paused));
                    }
                }
                self.show_state();
            }
            Event::Failed(error) => {
                self.stop();
                self.notifications
                    .show(&format!("Cannot play this video: {error}"));
            }
        }
    }

    /// Stops the video open, if any: its pipeline stops, and the picture
    /// shows its poster again.
    pub fn stop(&self) {
        let open = self.open.take();
        self.widget.set_visible(false);
        self.show_trim();
        let Some(open) = open else {
            return;
        };
        for filling in [open.finding, open.strip].into_iter().flatten() {
            filling.abort();
        }
        if open.shown {
            self.picture.set_video(None);
        }
        // Dropping the player stops its pipeline.
        drop(open.player);
    }

    /// Plays or pauses the video open, from the start once it ended.
    /// Whether one is open.
    pub fn toggle(&self) -> bool {
        {
            let mut open = self.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return false;
            };
            open.playing = !open.playing;
            if let Some(player) = &open.player {
                if open.playing && open.ended {
                    player.step(Step::Seek(gst::ClockTime::ZERO));
                }
                player.step(Step::State(if open.playing {
                    gst::State::Playing
                } else {
                    gst::State::Paused
                }));
            }
            open.ended = false;
        }
        self.show_state();
        true
    }

    /// Shows the controls with the viewer's header while a video is open,
    /// or hides them with it.
    pub fn reveal(&self, shown: bool) {
        self.revealed.set(shown);
        self.widget
            .set_visible(shown && self.open.borrow().is_some());
    }

    fn seek_to(&self, position: Duration) {
        let duration = {
            let mut open = self.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            if let Some(player) = &open.player {
                open.ended = false;
                open.position = position;
                player.step(Step::Seek(gst::ClockTime::from_nseconds(
                    position.as_nanos() as u64,
                )));
            }
            open.duration
        };
        self.show_times(position, duration);
    }

    /// Sets what hears the video trimmed: the video, the file it was
    /// trimmed on and what it keeps.
    pub fn connect_trim(
        &self,
        trimmed: impl Fn(crate::source::ItemId, PathBuf, ops::Range<Duration>) + 'static,
    ) {
        self.trimmed.replace(Some(Rc::new(trimmed)));
    }

    /// Shows the trim row under the video open, keeping it whole, or
    /// closes it. Whether a video is open.
    pub fn toggle_trim(self: &Rc<Self>) -> bool {
        let item = {
            let mut open = self.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return false;
            };
            if open.trim.is_some() {
                None
            } else {
                open.trim = Some(Duration::ZERO..open.duration);
                Some(open.item)
            }
        };
        match item {
            Some(item) => self.fill_strip(item),
            None => self.end_trim(),
        }
        self.show_trim();
        true
    }

    /// Fills the trim strip with the frames of `item`, the video open,
    /// as the library decodes them.
    fn fill_strip(self: &Rc<Self>, item: crate::source::ItemId) {
        let strip = &self.trim_row.strip;
        strip.clear();
        let asked = Instant::now();
        let (shown, first) = (strip.downgrade(), Cell::new(true));
        let frames = self.source.video_strip(
            item,
            trim_strip::FRAMES,
            Box::new(move |index, frame| {
                let Some(strip) = shown.upgrade() else {
                    return;
                };
                strip.set_frame(index, &frame);
                if first.replace(false) {
                    frame_profile::next_paint(
                        &strip,
                        asked,
                        "viewer: trim strip, first frame".to_owned(),
                    );
                }
            }),
        );
        let filling = glib::spawn_future_local(async move {
            frames.await;
            glister_profiler::profile!(
                "viewer: trim strip filled in {:.1}ms",
                asked.elapsed().as_secs_f64() * 1000.0
            );
        });
        if let Some(open) = self.open.borrow_mut().as_mut() {
            open.strip = Some(filling);
        }
    }

    /// Whether the trim row is shown.
    pub fn trimming(&self) -> bool {
        self.open
            .borrow()
            .as_ref()
            .is_some_and(|open| open.trim.is_some())
    }

    /// Closes the trim row, if shown, keeping the video whole.
    pub fn end_trim(&self) {
        if let Some(open) = self.open.borrow_mut().as_mut() {
            open.trim = None;
            // Frames still to come are not decoded.
            if let Some(filling) = open.strip.take() {
                filling.abort();
            }
        }
        self.show_trim();
    }

    fn connect_trim_row(self: &Rc<Self>) {
        // Each sets one end at the position shown; the other moves out of
        // the way if it must.
        let weak = Rc::downgrade(self);
        self.trim_row.start.connect_clicked(move |_| {
            if let Some(playback) = weak.upgrade() {
                playback.set_trim(|kept, at, whole| {
                    let end = if at < kept.end { kept.end } else { whole };
                    at..end
                });
            }
        });
        let weak = Rc::downgrade(self);
        self.trim_row.end.connect_clicked(move |_| {
            if let Some(playback) = weak.upgrade() {
                playback.set_trim(|kept, at, _| {
                    let start = if kept.start < at {
                        kept.start
                    } else {
                        Duration::ZERO
                    };
                    start..at
                });
            }
        });
        // A handle dragged takes its end along, and the video with it,
        // to show where it cuts; the other end stays where it is.
        let weak = Rc::downgrade(self);
        self.trim_row.strip.connect_moved(move |end, along| {
            let Some(playback) = weak.upgrade() else {
                return;
            };
            let at = {
                let mut open = playback.open.borrow_mut();
                let Some(open) = open.as_mut() else {
                    return;
                };
                let Some(kept) = &mut open.trim else {
                    return;
                };
                let at = open.duration.mul_f64(along);
                match end {
                    trim_strip::End::Start => kept.start = at.min(kept.end),
                    trim_strip::End::End => kept.end = at.max(kept.start),
                }
                match end {
                    trim_strip::End::Start => kept.start,
                    trim_strip::End::End => kept.end,
                }
            };
            playback.seek_to(at);
            playback.show_trim();
        });
        let weak = Rc::downgrade(self);
        self.trim_row.trim.connect_clicked(move |_| {
            let Some(playback) = weak.upgrade() else {
                return;
            };
            let trim = {
                let open = playback.open.borrow();
                open.as_ref()
                    .and_then(|open| Some((open.item, open.file.clone()?, open.trim.clone()?)))
            };
            playback.end_trim();
            let trimmed = playback.trimmed.borrow().clone();
            if let (Some((item, file, kept)), Some(trimmed)) = (trim, trimmed) {
                trimmed(item, file, kept);
            }
        });
        let weak = Rc::downgrade(self);
        self.trim_row.cancel.connect_clicked(move |_| {
            if let Some(playback) = weak.upgrade() {
                playback.end_trim();
            }
        });
    }

    /// Sets what the trim keeps to what `change` makes of it, the
    /// position shown and the whole length.
    fn set_trim(
        &self,
        change: impl Fn(&ops::Range<Duration>, Duration, Duration) -> ops::Range<Duration>,
    ) {
        if let Some(open) = self.open.borrow_mut().as_mut()
            && let Some(kept) = &open.trim
        {
            let at = open.position.min(open.duration);
            open.trim = Some(change(kept, at, open.duration));
        }
        self.show_trim();
    }

    /// Shows the trim row as the video open has it: what it keeps, on its
    /// strip and its buttons; Trim… only once it keeps less than the
    /// whole.
    fn show_trim(&self) {
        let open = self.open.borrow();
        let trim = open
            .as_ref()
            .and_then(|open| open.trim.clone().map(|kept| (kept, open.duration)));
        self.trim_row.widget.set_visible(trim.is_some());
        let Some((kept, whole)) = trim else {
            return;
        };
        let along = |at: Duration| at.as_secs_f64() / whole.as_secs_f64().max(0.001);
        self.trim_row
            .strip
            .set_kept(along(kept.start), along(kept.end).min(1.0));
        self.trim_row
            .start
            .set_label(&format!("Start {}", format::duration(kept.start)));
        self.trim_row
            .end
            .set_label(&format!("End {}", format::duration(kept.end)));
        self.trim_row
            .trim
            .set_sensitive(kept.start < kept.end && kept != (Duration::ZERO..whole));
    }

    fn show_times(&self, position: Duration, duration: Duration) {
        let position = position.min(duration);
        self.elapsed.set_label(&format::duration(position));
        self.total.set_label(&format::duration(duration));
        self.seek.set_range(0.0, duration.as_secs_f64().max(0.001));
        self.seek.set_value(position.as_secs_f64());
    }

    fn show_state(&self) {
        let playing = self.open.borrow().as_ref().is_some_and(|open| open.playing);
        let (icon, tooltip) = if playing {
            ("media-playback-pause-symbolic", "Pause (Space)")
        } else {
            ("media-playback-start-symbolic", "Play (Space)")
        };
        self.play.set_icon_name(icon);
        set_icon_label(&self.play, tooltip);
    }
}
