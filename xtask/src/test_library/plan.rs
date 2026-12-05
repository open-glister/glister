// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Deterministic planning of the synthetic library: events, dates, cameras,
//! aspect ratios, formats and capture modes. Everything derives from fixed
//! seeds, so the same `--count` always yields the same library.

use glister_media::metadata::{
    CaptureModes, CaptureTime, ExposureTime, GpsPosition, ImageFormat, Orientation, PhotoMetadata,
};

/// SplitMix64: tiny, fast, and stable across Rust releases (unlike the
/// standard library's hashers), which keeps the library reproducible.
pub(super) struct Rng(u64);

impl Rng {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed ^ 0x6A09_E667_F3BC_C908)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub(super) fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    pub(super) fn below(&mut self, bound: u64) -> u64 {
        self.next_u64() % bound
    }

    fn chance(&mut self, probability: f64) -> bool {
        self.unit() < probability
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileFormat {
    Jpeg,
    Png,
    Tiff,
}

impl FileFormat {
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Tiff => "tif",
        }
    }
}

pub(super) struct PhotoPlan {
    pub(super) format: FileFormat,
    /// What the file must say about itself; `width`/`height` are the
    /// stored pixel dimensions.
    pub(super) metadata: PhotoMetadata,
}

pub(super) struct VideoPlan {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) frames: u32,
    pub(super) fps: u32,
}

pub(super) enum Kind {
    Photo(Box<PhotoPlan>),
    Video(VideoPlan),
}

pub(super) struct PlannedItem {
    /// Photos and videos are numbered separately, oldest first.
    pub(super) number: u32,
    pub(super) event: u32,
    /// Local wall-clock time of the shot; also the file's modification time.
    /// Undated photos keep it only as their file time.
    pub(super) time: CaptureTime,
    pub(super) relative_path: String,
    pub(super) seed: u64,
    pub(super) kind: Kind,
}

struct Camera {
    make: &'static str,
    model: &'static str,
    years: (u16, u16),
    /// Native sensor size, landscape.
    size: (u32, u32),
    lens: Option<&'static str>,
    f_numbers: &'static [f64],
    focal_mm: (f64, f64),
    crop_factor: f64,
    phone: bool,
    /// Writes Ultra HDR and Motion Photos (recent Pixels).
    pixel_modes: bool,
}

const CAMERAS: &[Camera] = &[
    Camera {
        make: "Canon",
        model: "Canon PowerShot A70",
        years: (2002, 2006),
        size: (2048, 1536),
        lens: None,
        f_numbers: &[2.8, 3.5, 4.8],
        focal_mm: (5.4, 16.2),
        crop_factor: 6.5,
        phone: false,
        pixel_modes: false,
    },
    Camera {
        make: "NIKON",
        model: "E4300",
        years: (2002, 2007),
        size: (2272, 1704),
        lens: None,
        f_numbers: &[2.8, 4.0, 4.9],
        focal_mm: (8.0, 24.0),
        crop_factor: 4.8,
        phone: false,
        pixel_modes: false,
    },
    Camera {
        make: "Canon",
        model: "Canon EOS 400D DIGITAL",
        years: (2006, 2013),
        size: (3888, 2592),
        lens: Some("EF-S18-55mm f/3.5-5.6"),
        f_numbers: &[3.5, 5.6, 8.0, 11.0],
        focal_mm: (18.0, 55.0),
        crop_factor: 1.6,
        phone: false,
        pixel_modes: false,
    },
    Camera {
        make: "Panasonic",
        model: "DMC-TZ7",
        years: (2009, 2014),
        size: (3648, 2736),
        lens: None,
        f_numbers: &[3.3, 4.9],
        focal_mm: (4.1, 49.2),
        crop_factor: 6.0,
        phone: false,
        pixel_modes: false,
    },
    Camera {
        make: "Apple",
        model: "iPhone 4",
        years: (2010, 2014),
        size: (2592, 1936),
        lens: Some("iPhone 4 back camera 3.85mm f/2.8"),
        f_numbers: &[2.8],
        focal_mm: (3.85, 3.85),
        crop_factor: 7.6,
        phone: true,
        pixel_modes: false,
    },
    Camera {
        make: "samsung",
        model: "GT-I9505",
        years: (2013, 2017),
        size: (4128, 3096),
        lens: None,
        f_numbers: &[2.2],
        focal_mm: (4.2, 4.2),
        crop_factor: 7.0,
        phone: true,
        pixel_modes: false,
    },
    Camera {
        make: "Google",
        model: "Pixel 2",
        years: (2017, 2021),
        size: (4032, 3024),
        lens: None,
        f_numbers: &[1.8],
        focal_mm: (4.442, 4.442),
        crop_factor: 6.1,
        phone: true,
        pixel_modes: false,
    },
    Camera {
        make: "Google",
        model: "Pixel 4a",
        years: (2020, 2023),
        size: (4032, 3024),
        lens: Some("Pixel 4a back camera 4.38mm f/1.73"),
        f_numbers: &[1.73],
        focal_mm: (4.38, 4.38),
        crop_factor: 6.2,
        phone: true,
        pixel_modes: false,
    },
    Camera {
        make: "Google",
        model: "Pixel 7",
        years: (2022, 2025),
        size: (4080, 3072),
        lens: Some("Pixel 7 back camera 6.81mm f/1.85"),
        f_numbers: &[1.85],
        focal_mm: (6.81, 6.81),
        crop_factor: 3.5,
        phone: true,
        pixel_modes: true,
    },
    Camera {
        make: "Google",
        model: "Pixel 9 Pro",
        years: (2024, 2026),
        size: (4080, 3072),
        lens: Some("Pixel 9 Pro back camera 6.9mm f/1.68"),
        f_numbers: &[1.68],
        focal_mm: (6.9, 6.9),
        crop_factor: 3.48,
        phone: true,
        pixel_modes: true,
    },
];

/// Places events cluster around, with a per-event jitter.
const PLACES: &[(f64, f64, f64)] = &[
    (48.8566, 2.3522, 35.0),
    (45.7640, 4.8357, 170.0),
    (47.9960, -4.1020, 20.0),
    (45.9237, 6.8694, 1035.0),
    (43.2965, 5.3698, 12.0),
    (50.6292, 3.0573, 25.0),
];

const EXPOSURES: &[(u32, u32)] = &[
    (1, 15),
    (1, 30),
    (1, 60),
    (1, 125),
    (1, 250),
    (1, 640),
    (1, 1000),
    (1, 2000),
];
const ISOS: &[u32] = &[50, 100, 200, 400, 800, 1600, 3200];

/// Last day of the synthetic timeline.
const LAST_YEAR: u16 = 2026;
const LAST_MONTH: u8 = 11;

pub(super) fn plan(photo_count: usize) -> Vec<PlannedItem> {
    let video_count = photo_count.div_ceil(25);
    let total = photo_count + video_count;
    let mut rng = Rng::new(0x0067_6C69_7374_6572);
    let mut items = Vec::with_capacity(total);
    let mut videos_left = video_count;
    let mut event = 0_u32;
    while items.len() < total {
        event += 1;
        let mut event_rng = Rng::new(u64::from(event).wrapping_mul(0x2545_F491_4F6C_DD1D));
        let start = event_date(&mut event_rng);
        let camera = pick_camera(&mut event_rng, start.year);
        let place = *event_rng.pick(PLACES);
        let place = (
            place.0 + (event_rng.unit() - 0.5) * 0.2,
            place.1 + (event_rng.unit() - 0.5) * 0.3,
            place.2,
        );
        // Geometric-like event sizes: many small events, a few large ones.
        let size = 1 + (event_rng.unit().powi(3) * 60.0) as usize;
        let mut seconds = u32::from(start.hour) * 3600 + u32::from(start.minute) * 60;
        for _ in 0..size.min(total - items.len()) {
            let items_left = total - items.len();
            let is_video = rng.below(items_left as u64) < videos_left as u64;
            seconds = (seconds + 5 + event_rng.below(900) as u32).min(23 * 3600 + 59 * 60);
            let time = CaptureTime {
                hour: (seconds / 3600) as u8,
                minute: (seconds / 60 % 60) as u8,
                second: (seconds % 60) as u8,
                ..start
            };
            let seed = rng.next_u64();
            let kind = if is_video {
                videos_left -= 1;
                Kind::Video(video_plan(&mut Rng::new(seed)))
            } else {
                Kind::Photo(Box::new(photo_plan(
                    &mut Rng::new(seed),
                    camera,
                    place,
                    time,
                )))
            };
            items.push(PlannedItem {
                number: 0,
                event,
                time,
                relative_path: String::new(),
                seed,
                kind,
            });
        }
    }

    items.sort_by_key(|item| {
        let time = item.time;
        (
            time.year,
            time.month,
            time.day,
            time.hour,
            time.minute,
            time.second,
            item.seed,
        )
    });
    let (mut photos, mut videos) = (0, 0);
    for item in &mut items {
        let time = item.time;
        let folder = format!("{:04}/{:02}/{:02}", time.year, time.month, time.day);
        item.relative_path = match &item.kind {
            Kind::Photo(photo) => {
                photos += 1;
                item.number = photos;
                format!("{folder}/GLS_{photos:06}.{}", photo.format.extension())
            }
            Kind::Video(_) => {
                videos += 1;
                item.number = videos;
                format!("{folder}/GLS_V{videos:05}.mp4")
            }
        };
    }
    items
}

/// Years weighted by `(year - 1999)^1.5`: libraries grow denser over time.
fn event_date(rng: &mut Rng) -> CaptureTime {
    let years: Vec<(u16, f64)> = (2002..=LAST_YEAR)
        .map(|year| (year, f64::from(year - 1999).powf(1.5)))
        .collect();
    let total: f64 = years.iter().map(|(_, weight)| weight).sum();
    let mut target = rng.unit() * total;
    let mut year = LAST_YEAR;
    for (candidate, weight) in years {
        if target < weight {
            year = candidate;
            break;
        }
        target -= weight;
    }
    let months = if year == LAST_YEAR { LAST_MONTH } else { 12 };
    let month = 1 + rng.below(u64::from(months)) as u8;
    let day = 1 + rng.below(u64::from(days_in_month(year, month))) as u8;
    CaptureTime {
        year,
        month,
        day,
        hour: 8 + rng.below(12) as u8,
        minute: rng.below(60) as u8,
        second: 0,
        nanosecond: 0,
        utc_offset_minutes: None,
    }
}

fn pick_camera(rng: &mut Rng, year: u16) -> Option<&'static Camera> {
    let candidates: Vec<&Camera> = CAMERAS
        .iter()
        .filter(|camera| (camera.years.0..=camera.years.1).contains(&year))
        .collect();
    // Some events come from devices that write no camera fields.
    if candidates.is_empty() || rng.chance(0.03) {
        None
    } else {
        Some(*rng.pick(&candidates))
    }
}

fn photo_plan(
    rng: &mut Rng,
    camera: Option<&Camera>,
    place: (f64, f64, f64),
    time: CaptureTime,
) -> PhotoPlan {
    let format = match rng.below(100) {
        0 => FileFormat::Png,
        1 => FileFormat::Tiff,
        _ => FileFormat::Jpeg,
    };
    let (long, short) = match (format, camera) {
        // Screenshots and scans: modest sizes, no camera.
        (FileFormat::Png, _) => *rng.pick(&[(1920, 1080), (2400, 1080), (2560, 1440)]),
        (FileFormat::Tiff, _) => *rng.pick(&[(3508, 2480), (1800, 1200), (2400, 1800)]),
        (FileFormat::Jpeg, Some(camera)) => camera.size,
        (FileFormat::Jpeg, None) => (3000, 2000),
    };
    let camera = camera.filter(|_| format == FileFormat::Jpeg);

    let mut orientation = Orientation::Normal;
    let mut panorama = false;
    let (width, height) = match rng.below(100) {
        // Native landscape (4:3 or 3:2 by sensor).
        0..=44 => (long, short),
        // Portrait held phone: stored landscape, turned by the orientation.
        45..=56 => {
            orientation = if rng.chance(0.8) {
                Orientation::Rotate90
            } else {
                Orientation::Rotate270
            };
            (long, short)
        }
        // Portrait stored upright.
        57..=66 => (short, long),
        67..=74 => (long, long * 9 / 16),
        75..=80 => (long * 9 / 16, long),
        81..=86 => (short, short),
        87..=88 => {
            orientation = Orientation::Rotate180;
            (long, short)
        }
        89..=91 => (long * 3 / 2, long * 2 / 3),
        _ => {
            panorama = camera.is_some_and(|camera| camera.phone) && rng.chance(0.7);
            let height = short * 2 / 3;
            (height * (3 + rng.below(3) as u32), height)
        }
    };

    let mut metadata = PhotoMetadata {
        format: match format {
            FileFormat::Jpeg => ImageFormat::Jpeg,
            FileFormat::Png => ImageFormat::Png,
            FileFormat::Tiff => ImageFormat::Tiff,
        },
        width,
        height,
        orientation,
        captured: None,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        image_description: None,
        capture_modes: CaptureModes {
            panorama,
            ..CaptureModes::default()
        },
    };

    // About 5 % of photos carry no capture date at all.
    if !rng.chance(0.05) {
        let phone = camera.is_some_and(|camera| camera.phone);
        metadata.captured = Some(CaptureTime {
            nanosecond: if phone {
                rng.below(1000) as u32 * 1_000_000
            } else {
                0
            },
            // OffsetTimeOriginal exists since EXIF 2.31 (2016).
            utc_offset_minutes: (phone && time.year >= 2017).then(|| paris_offset(time)),
            ..time
        });
    }
    if let Some(camera) = camera {
        let focal = camera.focal_mm.0 + (camera.focal_mm.1 - camera.focal_mm.0) * rng.unit();
        let focal = (focal * 100.0).round() / 100.0;
        let exposure = *rng.pick(EXPOSURES);
        metadata.camera_make = Some(camera.make.to_owned());
        metadata.camera_model = Some(camera.model.to_owned());
        metadata.lens = camera.lens.map(str::to_owned);
        metadata.f_number = Some(*rng.pick(camera.f_numbers));
        metadata.exposure_time = Some(ExposureTime {
            numerator: exposure.0,
            denominator: exposure.1,
        });
        metadata.iso = Some(*rng.pick(ISOS));
        metadata.focal_length_mm = Some(focal);
        metadata.focal_length_35mm = Some((focal * camera.crop_factor).round() as u16);
        if camera.phone && rng.chance(0.6) {
            metadata.gps = Some(GpsPosition {
                latitude: round_to(place.0 + (rng.unit() - 0.5) * 0.004, 6),
                longitude: round_to(place.1 + (rng.unit() - 0.5) * 0.004, 6),
                altitude_m: Some(round_to(place.2 + rng.unit() * 20.0, 1)),
            });
        }
        if camera.pixel_modes && !panorama {
            metadata.capture_modes.ultra_hdr = rng.chance(0.2);
            metadata.capture_modes.motion_photo = rng.chance(0.1);
        }
    }
    // Some photos were titled and described in an editor that wrote both
    // to the file.
    if rng.chance(0.1) {
        metadata.title = Some((*rng.pick(TITLES)).to_owned());
        metadata.comment = Some((*rng.pick(COMMENTS)).to_owned());
    }
    PhotoPlan { format, metadata }
}

const TITLES: &[&str] = &["Sunset", "Picnic", "First steps", "Été à la plage"];
/// One is not ASCII: EXIF stores it as UCS-2.
const COMMENTS: &[&str] = &["Taken from the terrace", "Tout le monde était là"];

fn video_plan(rng: &mut Rng) -> VideoPlan {
    let (width, height) = if rng.chance(0.3) {
        (270, 480)
    } else {
        (480, 270)
    };
    VideoPlan {
        width,
        height,
        frames: 30,
        fps: 15,
    }
}

fn round_to(value: f64, decimals: i32) -> f64 {
    let scale = 10_f64.powi(decimals);
    (value * scale).round() / scale
}

pub(super) fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 31,
    }
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
pub(super) fn days_from_civil(year: u16, month: u8, day: u8) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Central European Time with EU summer time (last Sunday of March to last
/// Sunday of October), to the day.
pub(super) fn paris_offset(time: CaptureTime) -> i16 {
    let last_sunday = |month: u8| {
        let last = days_in_month(time.year, month);
        // 1970-01-01 was a Thursday (weekday 4, Sunday = 0).
        let weekday = (days_from_civil(time.year, month, last) + 4).rem_euclid(7) as u8;
        last - weekday
    };
    let summer = match time.month {
        4..=9 => true,
        3 => time.day >= last_sunday(3),
        10 => time.day < last_sunday(10),
        _ => false,
    };
    if summer { 120 } else { 60 }
}
