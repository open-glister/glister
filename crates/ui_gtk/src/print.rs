// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Print…": the photos of the selection, or the picture viewed, one per
//! page, through GTK's print dialog. The dialog chooses the printer, the
//! paper size and the orientation (its Page Setup tab); a tab of ours,
//! "Picture", chooses how a picture meets the page: fit (the whole
//! picture, centred within the margins, the default) or fill (the whole
//! printable area, cropped about the centre). Videos are not printed.
//!
//! Each page decodes its picture at full resolution through the library
//! (off the main loop, the orientation and edits applied) only when GTK
//! asks for that page, crops it to the part shown and scales it down to
//! the printer's resolution (300 dpi unless the settings say), off the
//! main loop too, and lets it go once drawn: one picture in memory at a
//! time, and print jobs sized for the paper. Colour is left to GTK and
//! Cairo. The choice of fit or fill, the print settings (not which pages)
//! and the page setup stay as last printed in the session.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

use gtk::{cairo, gdk, gio, glib, prelude::*};

use crate::{
    notifications::Notifications,
    source::{ItemId, LocalFuture, MediaKind, TimelineItem},
};

/// How a picture meets the page's printable area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scaling {
    /// The whole picture, as large as it fits, centred.
    #[default]
    Fit,
    /// The whole area covered, the picture cropped about its centre.
    Fill,
}

/// What printing keeps for the session.
#[derive(Default)]
pub struct Choices {
    scaling: Cell<Scaling>,
    settings: RefCell<Option<gtk::PrintSettings>>,
    page_setup: RefCell<Option<gtk::PageSetup>>,
}

/// Where a picture goes in the printable area: its top-left corner and
/// its scale, in the area's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

/// Places a picture of `picture` (width, height) in an `area` (width,
/// height) as `scaling` says, centred both ways.
pub fn place(picture: (f64, f64), area: (f64, f64), scaling: Scaling) -> Placement {
    let (across, down) = (area.0 / picture.0, area.1 / picture.1);
    let scale = match scaling {
        Scaling::Fit => across.min(down),
        Scaling::Fill => across.max(down),
    };
    Placement {
        x: (area.0 - picture.0 * scale) / 2.0,
        y: (area.1 - picture.1 * scale) / 2.0,
        scale,
    }
}

/// The printing resolution when the print settings give none, in dots
/// per inch.
const DEFAULT_RESOLUTION: f64 = 300.0;

/// Points per inch: the printable area's unit.
const POINTS_PER_INCH: f64 = 72.0;

/// The part of a picture a page shows, where it goes and the pixels it
/// is printed with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raster {
    /// The part shown, in the picture's pixels: x, y, width, height.
    pub shown: (f64, f64, f64, f64),
    /// Where it goes in the printable area, in points: x, y, width,
    /// height.
    pub at: (f64, f64, f64, f64),
    /// The pixels it is printed with: as many as `resolution` puts in
    /// `at`, never more than the part shown has.
    pub width: i32,
    pub height: i32,
}

/// The raster of a picture of `picture` (width, height) pixels in a
/// printable `area` (width, height) in points, as `scaling` says, at
/// `resolution` dots per inch.
pub fn raster(picture: (f64, f64), area: (f64, f64), scaling: Scaling, resolution: f64) -> Raster {
    let placement = place(picture, area, scaling);
    // Fill shows the picture within the area; fit, all of it.
    let x = (-placement.x / placement.scale).max(0.0);
    let y = (-placement.y / placement.scale).max(0.0);
    let width = (area.0 / placement.scale).min(picture.0);
    let height = (area.1 / placement.scale).min(picture.1);
    // Printed pixels per pixel shown, never upscaled.
    let ratio = (placement.scale * resolution / POINTS_PER_INCH).min(1.0);
    let pixels = |length: f64| (length * ratio).round().max(1.0) as i32;
    Raster {
        shown: (x, y, width, height),
        at: (
            placement.x + x * placement.scale,
            placement.y + y * placement.scale,
            width * placement.scale,
            height * placement.scale,
        ),
        width: pixels(width),
        height: pixels(height),
    }
}

/// The resolution `settings` print at, in dots per inch.
fn resolution(settings: Option<&gtk::PrintSettings>) -> f64 {
    settings
        .filter(|settings| settings.has_key(gtk::PRINT_SETTINGS_RESOLUTION))
        .map(gtk::PrintSettings::resolution)
        .filter(|&resolution| resolution > 0)
        .map_or(DEFAULT_RESOLUTION, f64::from)
}

/// `settings` for a new job: every page, whatever the last job printed.
fn for_new_job(settings: &gtk::PrintSettings) -> gtk::PrintSettings {
    let settings = settings.copy();
    settings.set_print_pages(gtk::PrintPages::All);
    settings.unset(gtk::PRINT_SETTINGS_PAGE_RANGES);
    settings.set_page_set(gtk::PageSet::All);
    settings
}

/// The photos among `items`, in their order: videos are not printed.
pub fn photos(items: &[TimelineItem]) -> Vec<ItemId> {
    items
        .iter()
        .filter(|item| item.kind == MediaKind::Photo)
        .map(|item| item.id)
        .collect()
}

/// Opens the print dialog over `window` for `photos`, each decoded by
/// `picture` when its page is drawn. What goes wrong is said through
/// `notifications`.
pub fn print(
    window: &gtk::Window,
    photos: Vec<ItemId>,
    picture: impl Fn(ItemId) -> LocalFuture<Option<gdk::Texture>> + 'static,
    choices: Rc<Choices>,
    notifications: Notifications,
) {
    glister_profiler::profile!("print: dialog opened for {} photos", photos.len());
    let said = notifications.clone();
    let operation = operation(photos, picture, choices, move |message| said.show(message));
    if let Err(error) = operation.run(gtk::PrintOperationAction::PrintDialog, Some(window)) {
        notifications.show(&format!("Could not print: {error}"));
    }
}

/// The print operation for `photos`, one per page, run without waiting
/// on the main loop. `failed` is told why it did not print, unless the
/// user cancelled.
fn operation(
    photos: Vec<ItemId>,
    picture: impl Fn(ItemId) -> LocalFuture<Option<gdk::Texture>> + 'static,
    choices: Rc<Choices>,
    failed: impl Fn(&str) + 'static,
) -> gtk::PrintOperation {
    let operation = gtk::PrintOperation::new();
    operation.set_job_name("Glister");
    operation.set_n_pages(i32::try_from(photos.len()).unwrap_or(i32::MAX));
    operation.set_allow_async(true);
    // The printable area in points, whatever the printer's resolution.
    operation.set_unit(gtk::Unit::Points);
    // The paper size and the orientation in the dialog itself.
    operation.set_embed_page_setup(true);
    let settings = choices.settings.borrow().as_ref().map(for_new_job);
    operation.set_print_settings(settings.as_ref());
    operation.set_default_page_setup(choices.page_setup.borrow().as_ref());

    // The "Picture" tab: kept only once the user prints. Returned as a
    // value, which hands GTK a reference of its own: gtk4-rs's
    // `connect_create_custom_widget` returns a borrowed pointer, freed
    // before GTK takes it.
    operation.set_custom_tab_label(Some("Picture"));
    let chosen = Rc::new(Cell::new(choices.scaling.get()));
    let tab = scaling_tab(&chosen);
    operation.connect_closure(
        "create-custom-widget",
        false,
        glib::RustClosure::new_local(move |_| Some(tab.to_value())),
    );
    operation.connect_custom_widget_apply({
        let choices = Rc::clone(&choices);
        move |_, _| choices.scaling.set(chosen.get())
    });

    let unreadable = Rc::new(Cell::new(false));
    operation.connect_draw_page({
        let (choices, unreadable) = (Rc::clone(&choices), Rc::clone(&unreadable));
        move |operation, context, page| {
            let Some(&id) = usize::try_from(page).ok().and_then(|page| photos.get(page)) else {
                return;
            };
            // GTK waits for `draw_page_finish`: the next page is not
            // asked for before this one is drawn.
            operation.set_defer_drawing();
            let started = Instant::now();
            let decoded = picture(id);
            let (cr, area) = (context.cairo_context(), (context.width(), context.height()));
            let scaling = choices.scaling.get();
            let resolution = resolution(operation.print_settings().as_ref());
            let (operation, unreadable) = (operation.clone(), Rc::clone(&unreadable));
            glib::spawn_future_local(async move {
                let drawn = match decoded.await {
                    Some(texture) => {
                        let picture = (f64::from(texture.width()), f64::from(texture.height()));
                        let raster = raster(picture, area, scaling, resolution);
                        rasterise(texture, raster)
                            .await
                            .is_some_and(|image| draw(&cr, &image, &raster).is_ok())
                    }
                    None => false,
                };
                if !drawn {
                    // Nothing is printed rather than a blank page.
                    unreadable.set(true);
                    operation.cancel();
                }
                operation.draw_page_finish();
                glister_profiler::profile!(
                    "print: page {} drawn in {:.1} ms",
                    page + 1,
                    started.elapsed().as_secs_f64() * 1000.0
                );
            });
        }
    });

    operation.connect_done(move |operation, result| match result {
        gtk::PrintOperationResult::Apply => {
            choices.settings.replace(operation.print_settings());
            // Unset until a dialog chose one: the getter would not say so.
            choices
                .page_setup
                .replace(operation.property("default-page-setup"));
        }
        gtk::PrintOperationResult::Error => failed("Could not print."),
        _ if unreadable.get() => failed("Nothing printed: a picture could not be read."),
        _ => {}
    });
    operation
}

/// The "Picture" tab: fit or fill, `chosen` following the choice.
fn scaling_tab(chosen: &Rc<Cell<Scaling>>) -> gtk::Box {
    let tab = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tab.set_margin_top(12);
    tab.set_margin_bottom(12);
    tab.set_margin_start(12);
    tab.set_margin_end(12);
    let fit = gtk::CheckButton::with_label("Fit the whole picture");
    let fill = gtk::CheckButton::with_label("Fill the page, cropped");
    fill.set_group(Some(&fit));
    fit.set_active(chosen.get() == Scaling::Fit);
    fill.set_active(chosen.get() == Scaling::Fill);
    let chosen = Rc::clone(chosen);
    fill.connect_toggled(move |fill| {
        chosen.set(if fill.is_active() {
            Scaling::Fill
        } else {
            Scaling::Fit
        });
    });
    tab.append(&fit);
    tab.append(&fill);
    tab
}

/// The part of `texture` that `raster` shows, at its pixel size, as a
/// Cairo image made off the main loop.
async fn rasterise(texture: gdk::Texture, raster: Raster) -> Option<cairo::ImageSurface> {
    let (pixels, stride) = gio::spawn_blocking(move || resample(&texture, &raster))
        .await
        .ok()??;
    cairo::ImageSurface::create_for_data(
        pixels,
        cairo::Format::ARgb32,
        raster.width,
        raster.height,
        stride,
    )
    .ok()
}

/// The pixels of the part of `texture` that `raster` shows, scaled to
/// its pixel size, in Cairo's ARGB32, with their stride.
fn resample(texture: &gdk::Texture, raster: &Raster) -> Option<(Vec<u8>, i32)> {
    let format = cairo::Format::ARgb32;
    let (width, height) = (texture.width(), texture.height());
    let stride = format.stride_for_width(u32::try_from(width).ok()?).ok()?;
    let mut pixels = vec![0; usize::try_from(stride).ok()? * usize::try_from(height).ok()?];
    // `download` writes Cairo's ARGB32.
    texture.download(&mut pixels, usize::try_from(stride).ok()?);
    let full = cairo::ImageSurface::create_for_data(pixels, format, width, height, stride).ok()?;
    let mut scaled = cairo::ImageSurface::create(format, raster.width, raster.height).ok()?;
    {
        let cr = cairo::Context::new(&scaled).ok()?;
        let (x, y, shown_width, shown_height) = raster.shown;
        cr.scale(
            f64::from(raster.width) / shown_width,
            f64::from(raster.height) / shown_height,
        );
        cr.set_source_surface(&full, -x, -y).ok()?;
        // No transparent fringe where the filter reads past the edges.
        cr.source().set_extend(cairo::Extend::Pad);
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok()?;
    }
    drop(full);
    scaled.flush();
    let stride = scaled.stride();
    let pixels = scaled.data().ok()?.to_vec();
    Some((pixels, stride))
}

/// Draws `image`, the pixels of `raster`, on `cr` where `raster` goes.
fn draw(
    cr: &cairo::Context,
    image: &cairo::ImageSurface,
    raster: &Raster,
) -> Result<(), cairo::Error> {
    let (x, y, width, height) = raster.at;
    cr.translate(x, y);
    cr.scale(
        width / f64::from(image.width()),
        height / f64::from(image.height()),
    );
    cr.set_source_surface(image, 0.0, 0.0)?;
    cr.paint()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::demo::generate_items;

    fn assert_placed(placement: Placement, (x, y, scale): (f64, f64, f64)) {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            close(placement.x, x) && close(placement.y, y) && close(placement.scale, scale),
            "{placement:?} is not ({x}, {y}, {scale})"
        );
    }

    #[test]
    fn fit_shows_the_whole_picture_centred_and_fill_covers_the_area() {
        use Scaling::{Fill, Fit};
        let landscape = (3000.0, 2000.0);
        let portrait = (2000.0, 3000.0);
        let portrait_page = (500.0, 900.0);
        let landscape_page = (900.0, 500.0);

        // A landscape picture on a portrait page: as wide as the page,
        // centred down it; filled, as tall, cropped at the sides.
        assert_placed(
            place(landscape, portrait_page, Fit),
            (0.0, 283.333_333_333_333_3, 1.0 / 6.0),
        );
        assert_placed(place(landscape, portrait_page, Fill), (-425.0, 0.0, 0.45));
        // On a landscape page: as tall as the page, centred across.
        assert_placed(place(landscape, landscape_page, Fit), (75.0, 0.0, 0.25));
        assert_placed(place(landscape, landscape_page, Fill), (0.0, -50.0, 0.3));
        // A portrait picture on a portrait page.
        assert_placed(place(portrait, portrait_page, Fit), (0.0, 75.0, 0.25));
        assert_placed(place(portrait, portrait_page, Fill), (-50.0, 0.0, 0.3));
        // On a landscape page.
        assert_placed(
            place(portrait, landscape_page, Fit),
            (283.333_333_333_333_3, 0.0, 1.0 / 6.0),
        );
        assert_placed(place(portrait, landscape_page, Fill), (0.0, -425.0, 0.45));

        // Fit stays inside the area, fill covers it.
        for picture in [landscape, portrait] {
            for page in [portrait_page, landscape_page] {
                let fit = place(picture, page, Fit);
                assert!(fit.x >= 0.0 && fit.y >= 0.0);
                assert!(picture.0 * fit.scale <= page.0 + 1e-9);
                assert!(picture.1 * fit.scale <= page.1 + 1e-9);
                let fill = place(picture, page, Fill);
                assert!(fill.x <= 0.0 && fill.y <= 0.0);
                assert!(picture.0 * fill.scale >= page.0 - 1e-9);
                assert!(picture.1 * fill.scale >= page.1 - 1e-9);
            }
        }
    }

    #[test]
    fn videos_are_not_printed() {
        let items = generate_items(200, 3);
        let printed = photos(&items);
        let expected: Vec<ItemId> = items
            .iter()
            .filter(|item| item.kind == MediaKind::Photo)
            .map(|item| item.id)
            .collect();
        assert!(items.iter().any(|item| item.kind != MediaKind::Photo));
        assert!(!expected.is_empty());
        assert_eq!(printed, expected);
        let videos: Vec<TimelineItem> = items
            .into_iter()
            .filter(|item| item.kind != MediaKind::Photo)
            .collect();
        assert!(photos(&videos).is_empty());
    }

    /// A plain picture of `width` by `height`.
    fn texture(width: i32, height: i32) -> gdk::Texture {
        let stride = width as usize * 3;
        let pixels = vec![200u8; stride * height as usize];
        gdk::MemoryTexture::new(
            width,
            height,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(pixels),
            stride,
        )
        .upcast()
    }

    /// Runs `operation` to a PDF at `file`, as "Print to File" does, and
    /// waits for it: its result.
    fn export(
        operation: &gtk::PrintOperation,
        file: &std::path::Path,
    ) -> gtk::PrintOperationResult {
        let result = Rc::new(Cell::new(None));
        operation.connect_done({
            let result = Rc::clone(&result);
            move |_, done| result.set(Some(done))
        });
        operation.set_export_filename(file);
        operation
            .run(gtk::PrintOperationAction::Export, None::<&gtk::Window>)
            .expect("the export starts");
        let context = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(20);
        while result.get().is_none() && Instant::now() < deadline {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        result.get().expect("the export is done")
    }

    #[gtk::test]
    fn prints_one_page_per_photo_decoding_one_picture_at_a_time() {
        let dir = tempfile::tempdir().expect("temporary folder");
        let file = dir.path().join("printed.pdf");
        // One landscape and two portrait photos.
        let sizes = [(1200, 800), (800, 1200), (600, 900)];
        let (pending, most_pending, asked) = (
            Rc::new(Cell::new(0)),
            Rc::new(Cell::new(0)),
            Rc::new(RefCell::new(Vec::new())),
        );
        let picture = {
            let (pending, most_pending, asked) = (
                Rc::clone(&pending),
                Rc::clone(&most_pending),
                Rc::clone(&asked),
            );
            move |id: ItemId| -> LocalFuture<Option<gdk::Texture>> {
                asked.borrow_mut().push(id);
                pending.set(pending.get() + 1);
                most_pending.set(most_pending.get().max(pending.get()));
                let (width, height) = sizes[id.0 as usize];
                let pending = Rc::clone(&pending);
                Box::pin(async move {
                    // Decoded later, as the library's thread would.
                    glib::timeout_future(Duration::from_millis(5)).await;
                    pending.set(pending.get() - 1);
                    Some(texture(width, height))
                })
            }
        };
        let choices = Rc::new(Choices::default());
        choices.scaling.set(Scaling::Fill);
        let failures = Rc::new(RefCell::new(Vec::new()));
        let failed = {
            let failures = Rc::clone(&failures);
            move |message: &str| failures.borrow_mut().push(message.to_owned())
        };
        let ids = vec![ItemId(0), ItemId(1), ItemId(2)];
        let operation = operation(ids.clone(), picture, Rc::clone(&choices), failed);
        let drawn = Rc::new(RefCell::new(Vec::new()));
        operation.connect_draw_page({
            let drawn = Rc::clone(&drawn);
            move |_, _, page| drawn.borrow_mut().push(page)
        });
        assert_eq!(export(&operation, &file), gtk::PrintOperationResult::Apply);
        assert_eq!(*drawn.borrow(), [0, 1, 2], "one page per photo");
        let pdf = std::fs::read(&file).expect("the PDF");
        assert!(pdf.starts_with(b"%PDF-"));
        assert_eq!(*asked.borrow(), ids, "each photo once, in order");
        assert_eq!(most_pending.get(), 1, "one picture decoded at a time");
        assert!(failures.borrow().is_empty());
        // The fill chosen stays for the session.
        assert_eq!(choices.scaling.get(), Scaling::Fill);
    }

    #[gtk::test]
    fn a_picture_that_cannot_be_read_prints_nothing_and_says_so() {
        let dir = tempfile::tempdir().expect("temporary folder");
        let file = dir.path().join("printed.pdf");
        let picture = |id: ItemId| -> LocalFuture<Option<gdk::Texture>> {
            Box::pin(std::future::ready((id.0 == 0).then(|| texture(40, 30))))
        };
        let failures = Rc::new(RefCell::new(Vec::new()));
        let failed = {
            let failures = Rc::clone(&failures);
            move |message: &str| failures.borrow_mut().push(message.to_owned())
        };
        let operation = operation(
            vec![ItemId(0), ItemId(1)],
            picture,
            Rc::new(Choices::default()),
            failed,
        );
        assert_ne!(export(&operation, &file), gtk::PrintOperationResult::Apply);
        assert_eq!(
            *failures.borrow(),
            ["Nothing printed: a picture could not be read."]
        );
    }

    fn assert_near(found: (f64, f64, f64, f64), expected: (f64, f64, f64, f64)) {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            near(found.0, expected.0)
                && near(found.1, expected.1)
                && near(found.2, expected.2)
                && near(found.3, expected.3),
            "{found:?} is not {expected:?}"
        );
    }

    #[test]
    fn a_picture_is_printed_at_the_printers_resolution_never_upscaled() {
        // A 6000 by 4000 scan fitted in a 6 by 4 inch area: 300 dpi gives
        // 1800 by 1200 pixels; 600 dpi, 3600 by 2400.
        let scan = (6000.0, 4000.0);
        let area = (432.0, 288.0);
        let fitted = raster(scan, area, Scaling::Fit, 300.0);
        assert_eq!((fitted.width, fitted.height), (1800, 1200));
        assert_near(fitted.shown, (0.0, 0.0, 6000.0, 4000.0));
        assert_near(fitted.at, (0.0, 0.0, 432.0, 288.0));
        let fine = raster(scan, area, Scaling::Fit, 600.0);
        assert_eq!((fine.width, fine.height), (3600, 2400));
        // Filled in a 4 inch square: the centre 4000 by 4000 shown, at
        // 1200 by 1200.
        let filled = raster(scan, (288.0, 288.0), Scaling::Fill, 300.0);
        assert_near(filled.shown, (1000.0, 0.0, 4000.0, 4000.0));
        assert_near(filled.at, (0.0, 0.0, 288.0, 288.0));
        assert_eq!((filled.width, filled.height), (1200, 1200));
        // A small picture keeps its pixels.
        let small = raster((600.0, 400.0), area, Scaling::Fit, 300.0);
        assert_eq!((small.width, small.height), (600, 400));
        let small = raster((600.0, 400.0), (288.0, 288.0), Scaling::Fill, 300.0);
        assert_near(small.shown, (100.0, 0.0, 400.0, 400.0));
        assert_eq!((small.width, small.height), (400, 400));
    }

    #[gtk::test]
    fn the_resolution_is_the_settings_else_300_dpi() {
        assert_eq!(resolution(None), 300.0);
        let settings = gtk::PrintSettings::new();
        assert_eq!(resolution(Some(&settings)), 300.0);
        settings.set_resolution(600);
        assert_eq!(resolution(Some(&settings)), 600.0);
    }

    #[gtk::test]
    fn a_large_scan_reaches_cairo_at_the_printed_size() {
        // 6000 by 4000 filled in a 3 inch square at 300 dpi: its centre
        // 4000 by 4000 as 900 by 900 pixels.
        let raster = raster((6000.0, 4000.0), (216.0, 216.0), Scaling::Fill, 300.0);
        let image = glib::MainContext::default()
            .block_on(rasterise(texture(6000, 4000), raster))
            .expect("the image");
        assert_eq!((image.width(), image.height()), (900, 900));
        // Drawn where the raster goes, the whole printable area.
        let page = cairo::ImageSurface::create(cairo::Format::ARgb32, 216, 216).expect("a page");
        let cr = cairo::Context::new(&page).expect("a context");
        draw(&cr, &image, &raster).expect("drawn");
        let (x, y) = cr.user_to_device(900.0, 900.0);
        assert_near((x, y, 0.0, 0.0), (216.0, 216.0, 0.0, 0.0));
    }

    #[gtk::test]
    fn a_new_job_prints_every_page() {
        let last = gtk::PrintSettings::new();
        last.set_print_pages(gtk::PrintPages::Ranges);
        last.set_page_ranges(&[gtk::PageRange::new(1, 2)]);
        last.set_page_set(gtk::PageSet::Even);
        last.set_resolution(600);
        let choices = Rc::new(Choices::default());
        choices.settings.replace(Some(last.clone()));
        let picture =
            |_: ItemId| -> LocalFuture<Option<gdk::Texture>> { Box::pin(std::future::ready(None)) };
        let operation = operation(vec![ItemId(0)], picture, choices, |_: &str| {});
        let settings = operation.print_settings().expect("the settings");
        assert_eq!(settings.print_pages(), gtk::PrintPages::All);
        assert!(settings.page_ranges().is_empty());
        assert_eq!(settings.page_set(), gtk::PageSet::All);
        // The rest stays, and the last job's settings are left as they were.
        assert_eq!(settings.resolution(), 600);
        assert_eq!(last.print_pages(), gtk::PrintPages::Ranges);
    }

    #[gtk::test]
    fn the_picture_tab_chooses_fit_or_fill_once_printing() {
        let choices = Rc::new(Choices::default());
        let picture =
            |_: ItemId| -> LocalFuture<Option<gdk::Texture>> { Box::pin(std::future::ready(None)) };
        let operation = operation(vec![ItemId(0)], picture, Rc::clone(&choices), |_: &str| {});
        // As the dialog asks for it, twice to be sure it outlives the call.
        let tab = operation
            .emit_by_name::<Option<glib::Object>>("create-custom-widget", &[])
            .and_downcast::<gtk::Widget>()
            .expect("the tab");
        let again = operation
            .emit_by_name::<Option<glib::Object>>("create-custom-widget", &[])
            .and_downcast::<gtk::Widget>()
            .expect("the tab");
        assert_eq!(tab, again);
        // Each call handed over a reference of its own: the handler's and
        // ours are left.
        drop(again);
        assert_eq!(tab.ref_count(), 2);
        let fit = tab
            .first_child()
            .and_downcast::<gtk::CheckButton>()
            .expect("Fit");
        let fill = fit
            .next_sibling()
            .and_downcast::<gtk::CheckButton>()
            .expect("Fill");
        assert!(fit.is_active() && !fill.is_active());
        fill.set_active(true);
        assert_eq!(
            choices.scaling.get(),
            Scaling::Fit,
            "kept only once printing"
        );
        operation.emit_by_name::<()>("custom-widget-apply", &[&tab]);
        assert_eq!(choices.scaling.get(), Scaling::Fill);
    }
}
