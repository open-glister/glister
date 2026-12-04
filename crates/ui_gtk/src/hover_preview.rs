// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A video of the timeline plays in its tile, without sound, while the
//! pointer rests on it, and stops as soon as the pointer leaves.
//!
//! - It starts once the pointer has rested on the tile for [`DWELL`]: each
//!   movement starts the wait over, and scrolling ends it. The timeline
//!   counts only real movements, so a tile that scrolling carries under a
//!   still pointer never starts.
//! - One plays at most, in the whole window. Leaving its tile, scrolling,
//!   the tile being recycled, opening the viewer, the window losing the
//!   focus, or the setting turned off stops it, and its pipeline is let
//!   go of at once.
//! - The tile keeps its thumbnail until the first frame, drawn in the same
//!   place, and shows it again once the video stops.
//! - The GTK thread waits for nothing: the library finds the file, and the
//!   viewer's player ([`video_player::preview`]) loads GStreamer and changes
//!   the pipeline's states, on threads of their own.
//! - Frames are decoded at the video's size: no decoder in use decodes at a
//!   smaller one, and frames reach the GPU, which scales them as it draws,
//!   without a copy where the display allows it; scaling them on the CPU
//!   first would cost more than it saves.
//!
//! The timeline asks only for videos whose original is there, and not in
//! the Trash.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, glib, prelude::*};

use crate::{
    frame_profile,
    source::{ItemId, LibrarySource, LocalFuture},
    tile::Tile,
    video_player,
};

/// How long the pointer rests on a tile before its video plays.
pub const DWELL: Duration = Duration::from_millis(500);

/// A video playing for a tile.
pub struct Playing {
    /// Where its frames go, from the first one on.
    pub paintable: gdk::Paintable,
    /// What plays it: dropping it stops and lets go of its pipeline.
    pub pipeline: Box<dyn Any>,
}

/// Starts playing a video file without sound, looping: the player, or a
/// stand-in for tests.
pub type Play = Rc<dyn Fn(PathBuf) -> LocalFuture<Result<Playing, String>>>;

/// The preview under way.
struct Preview {
    item: ItemId,
    tile: glib::WeakRef<Tile>,
    /// Waiting for the pointer to rest; `None` once it has.
    dwell: Option<glib::SourceId>,
    /// Finding the file and starting its pipeline.
    starting: Option<glib::JoinHandle<()>>,
    playing: Option<Playing>,
}

pub struct HoverPreview {
    source: Rc<dyn LibrarySource>,
    play: Play,
    /// The setting: off until read.
    enabled: Cell<bool>,
    preview: RefCell<Option<Preview>>,
}

impl HoverPreview {
    /// Previews of `source`'s videos, played by `play`.
    pub fn new(source: Rc<dyn LibrarySource>, play: Play) -> Rc<Self> {
        Rc::new(Self {
            source,
            play,
            enabled: Cell::new(false),
            preview: RefCell::default(),
        })
    }

    /// Turns previews on or off; off stops the one playing.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.set(on);
        if !on {
            self.stop();
        }
    }

    /// The pointer moved onto `tile`, or within it, which shows the video
    /// `item`: it plays once the pointer rests there, unless it already
    /// does. Any other preview stops.
    pub fn rest_on(self: &Rc<Self>, item: ItemId, tile: &Tile) {
        let rested = self.preview.borrow().as_ref().is_some_and(|preview| {
            preview.item == item
                && preview.dwell.is_none()
                && preview.tile.upgrade().as_ref() == Some(tile)
        });
        if rested {
            return;
        }
        self.stop();
        if !self.enabled.get() {
            return;
        }
        let weak = Rc::downgrade(self);
        let dwell = glib::timeout_add_local_once(DWELL, move || {
            if let Some(previews) = weak.upgrade() {
                previews.start();
            }
        });
        self.preview.replace(Some(Preview {
            item,
            tile: tile.downgrade(),
            dwell: Some(dwell),
            starting: None,
            playing: None,
        }));
    }

    /// The item previewed, or about to be.
    pub fn item(&self) -> Option<ItemId> {
        self.preview.borrow().as_ref().map(|preview| preview.item)
    }

    /// Stops the preview if it plays on `tile`, which is being recycled.
    pub fn release(&self, tile: &Tile) {
        if self.tile().as_ref() == Some(tile) {
            self.stop();
        }
    }

    /// Stops the preview if it plays on a tile of `view`.
    pub fn leave(&self, view: &impl IsA<gtk::Widget>) {
        if self
            .tile()
            .and_then(|tile| tile.parent())
            .is_some_and(|parent| &parent == view.upcast_ref())
        {
            self.stop();
        }
    }

    fn tile(&self) -> Option<Tile> {
        self.preview
            .borrow()
            .as_ref()
            .and_then(|preview| preview.tile.upgrade())
    }

    /// Stops the preview, if any: its tile shows its thumbnail again, and
    /// its pipeline stops.
    pub fn stop(&self) {
        let Some(preview) = self.preview.take() else {
            return;
        };
        if let Some(dwell) = preview.dwell {
            dwell.remove();
        }
        if let Some(starting) = preview.starting {
            starting.abort();
        }
        if let Some(tile) = preview.tile.upgrade() {
            tile.set_video(None);
        }
        // Dropping it stops its pipeline.
        drop(preview.playing);
    }

    /// The pointer rested long enough: finds the file, then plays it, if
    /// the window has the focus; else the next movement waits again.
    fn start(self: &Rc<Self>) {
        let mut guard = self.preview.borrow_mut();
        let Some(preview) = guard.as_mut() else {
            return;
        };
        // The timer has run: nothing to remove.
        preview.dwell = None;
        let focused = preview
            .tile
            .upgrade()
            .and_then(|tile| tile.root())
            .and_downcast::<gtk::Window>()
            .is_some_and(|window| window.is_active());
        if !focused {
            drop(guard);
            self.stop();
            return;
        }
        let item = preview.item;
        let file = self.source.video(item);
        let play = Rc::clone(&self.play);
        let weak = Rc::downgrade(self);
        let started = Instant::now();
        preview.starting = Some(glib::spawn_future_local(async move {
            // No file, no preview: the thumbnail stays.
            let Some(file) = file.await else {
                return;
            };
            let playing = play(file).await;
            if let Some(previews) = weak.upgrade() {
                previews.started(item, playing, started);
            }
        }));
    }

    /// The pipeline of `item` started, `started` after the pointer
    /// rested, or could not.
    fn started(self: &Rc<Self>, item: ItemId, playing: Result<Playing, String>, started: Instant) {
        let mut guard = self.preview.borrow_mut();
        let Some(preview) = guard.as_mut().filter(|preview| preview.item == item) else {
            return;
        };
        preview.starting = None;
        let playing = match playing {
            Ok(playing) => playing,
            // The thumbnail stays; the viewer says why, should the video
            // be opened.
            Err(error) => {
                glister_profiler::profile!("timeline: no video preview: {error}");
                return;
            }
        };
        let weak = Rc::downgrade(self);
        let paintable = playing.paintable.downgrade();
        video_player::on_first_frame(&playing.paintable, move || {
            if let (Some(previews), Some(paintable)) = (weak.upgrade(), paintable.upgrade()) {
                previews.first_frame(&paintable, started);
            }
        });
        preview.playing = Some(playing);
    }

    /// `paintable` holds its first frame: its tile draws it in place of
    /// the thumbnail, if it is still the one previewed.
    fn first_frame(&self, paintable: &gdk::Paintable, started: Instant) {
        let guard = self.preview.borrow();
        let Some(preview) = guard.as_ref().filter(|preview| {
            preview
                .playing
                .as_ref()
                .is_some_and(|playing| playing.paintable == *paintable)
        }) else {
            return;
        };
        if let Some(tile) = preview.tile.upgrade() {
            tile.set_video(Some(paintable));
            frame_profile::next_paint(
                &tile,
                started,
                "timeline: video preview, first frame".to_owned(),
            );
        }
    }
}
