// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Text the timeline and the hover card show. Month and day names come
//! from GLib, so they follow the user's locale like the rest of the
//! desktop.

use std::time::Duration;

use gtk::glib;

use crate::source::{CivilDateTime, ImportBatch, Position};

/// A calendar date through GLib, for its locale-aware names.
fn glib_date(year: i32, month: u32, day: u32) -> Option<glib::DateTime> {
    glib::DateTime::from_utc(year, month as i32, day as i32, 0, 0, 0.0).ok()
}

fn format_date(year: i32, month: u32, day: u32, format: &str) -> String {
    glib_date(year, month, day)
        .and_then(|date| date.format(format).ok())
        .map_or_else(|| format!("{year}-{month:02}-{day:02}"), String::from)
}

/// "December 2026".
pub fn month_title(year: i32, month: u32) -> String {
    format_date(year, month, 1, "%B %Y")
}

/// "Dec 2026".
pub fn month_short(year: i32, month: u32) -> String {
    format_date(year, month, 1, "%b %Y")
}

/// "Saturday 28 November 2026".
pub fn long_date(date: CivilDateTime) -> String {
    format_date(date.year, date.month, date.day, "%A %-d %B %Y")
}

/// "Sat 28 Nov 2026".
pub fn short_date(date: CivilDateTime) -> String {
    format_date(date.year, date.month, date.day, "%a %-d %b %Y")
}

/// "14:15".
pub fn time_of_day(date: CivilDateTime) -> String {
    format!("{:02}:{:02}", date.hour, date.minute)
}

/// "Imported Saturday 28 November 2026 · 14:15": the header of the items
/// of `import`, at its start on this computer's clock.
pub fn import_title(import: ImportBatch) -> String {
    match glib::DateTime::from_unix_local(import.0) {
        Ok(start) => import_title_at(CivilDateTime {
            year: start.year(),
            month: start.month() as u32,
            day: start.day_of_month() as u32,
            hour: start.hour() as u32,
            minute: start.minute() as u32,
            second: start.second() as u32,
        }),
        Err(_) => "Imported".to_owned(),
    }
}

fn import_title_at(start: CivilDateTime) -> String {
    format!("Imported {} · {}", long_date(start), time_of_day(start))
}

/// How long before `today` the day `day` was, both as day numbers.
pub fn days_ago(day: i64, today: i64) -> String {
    let days = today - day;
    match days {
        ..0 => "in the future".to_owned(),
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        2..14 => format!("{days} days ago"),
        14..61 => format!("{} weeks ago", days / 7),
        61..730 => format!("{} months ago", (days as f64 / 30.44).round() as i64),
        _ => format!("{} years ago", (days as f64 / 365.25).floor() as i64),
    }
}

fn plural(count: u32, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// "142 photos and 3 videos", for a sentence.
pub fn photos_and_videos(photos: u32, videos: u32) -> String {
    match (photos, videos) {
        (_, 0) => plural(photos, "photo", "photos"),
        (0, _) => plural(videos, "video", "videos"),
        _ => format!(
            "{} and {}",
            plural(photos, "photo", "photos"),
            plural(videos, "video", "videos")
        ),
    }
}

/// "142 photos · 3 videos".
pub fn photo_and_video_counts(photos: u32, videos: u32) -> String {
    match (photos, videos) {
        (_, 0) => plural(photos, "photo", "photos"),
        (0, _) => plural(videos, "video", "videos"),
        _ => format!(
            "{} · {}",
            plural(photos, "photo", "photos"),
            plural(videos, "video", "videos")
        ),
    }
}

/// "0:42", or "1:02:03" from an hour.
pub fn duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A number with at most two decimals, trailing zeros dropped: 1.68,
/// 2.2, 8.
fn short_decimal(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// "ƒ/1.8".
pub fn f_number(value: f32) -> String {
    format!("ƒ/{}", short_decimal(f64::from(value)))
}

/// Exact unit fractions use photographic notation, such as "1/640".
pub fn exposure_time(seconds: f64) -> String {
    if seconds >= 1.0 || seconds <= 0.0 {
        format!("{} s", short_decimal(seconds))
    } else {
        let denominator = seconds.recip().round();
        if denominator.recip() == seconds {
            format!("1/{denominator}")
        } else {
            format!("{seconds} s")
        }
    }
}

/// "48.8566° N, 2.3522° E".
pub fn coordinates(position: Position) -> String {
    format!(
        "{:.4}° {}, {:.4}° {}",
        position.latitude.abs(),
        if position.latitude < 0.0 { 'S' } else { 'N' },
        position.longitude.abs(),
        if position.longitude < 0.0 { 'W' } else { 'E' },
    )
}

/// "4080 × 3072 · 12.5 MP".
pub fn pixel_size(width: u32, height: u32) -> String {
    let megapixels = f64::from(width) * f64::from(height) / 1e6;
    format!("{width} × {height} · {megapixels:.1} MP")
}

/// "3.4 MB", as GNOME writes file sizes.
pub fn file_size(bytes: u64) -> String {
    glib::format_size(bytes).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_differences_read_naturally() {
        let cases = [
            (0, "today"),
            (1, "yesterday"),
            (5, "5 days ago"),
            (20, "2 weeks ago"),
            (100, "3 months ago"),
            (800, "2 years ago"),
            (-3, "in the future"),
        ];
        for (days, text) in cases {
            assert_eq!(days_ago(1000 - days, 1000), text);
        }
    }

    #[test]
    fn an_import_is_named_by_its_day_and_time() {
        let start = CivilDateTime {
            year: 2026,
            month: 11,
            day: 28,
            hour: 9,
            minute: 5,
            second: 30,
        };
        assert_eq!(
            import_title_at(start),
            format!("Imported {} · 09:05", long_date(start))
        );
    }

    #[test]
    fn counts_name_only_what_the_month_holds() {
        assert_eq!(photo_and_video_counts(142, 3), "142 photos · 3 videos");
        assert_eq!(photo_and_video_counts(1, 0), "1 photo");
        assert_eq!(photo_and_video_counts(0, 1), "1 video");
        assert_eq!(photos_and_videos(2, 1), "2 photos and 1 video");
        assert_eq!(photos_and_videos(3, 0), "3 photos");
    }

    #[test]
    fn exposure_values_use_photographic_notation() {
        assert_eq!(f_number(1.68), "ƒ/1.68");
        assert_eq!(f_number(2.2), "ƒ/2.2");
        assert_eq!(f_number(8.0), "ƒ/8");
        assert_eq!(exposure_time(1.0 / 640.0), "1/640");
        assert_eq!(exposure_time(0.25), "1/4");
        assert_eq!(exposure_time(2.0), "2 s");
        assert_eq!(exposure_time(1.5), "1.5 s");
    }

    #[test]
    fn only_exact_subsecond_reciprocals_use_a_fraction() {
        assert_eq!(exposure_time(1.0 / 250.0), "1/250");
        assert_eq!(exposure_time(0.8), "0.8 s");
        assert_eq!(exposure_time(0.0031), "0.0031 s");
    }

    #[test]
    fn coordinates_name_their_hemispheres() {
        let at = |latitude, longitude| {
            coordinates(Position {
                latitude,
                longitude,
            })
        };
        assert_eq!(at(48.85, -2.35), "48.8500° N, 2.3500° W");
        assert_eq!(at(-33.8688, 151.2093), "33.8688° S, 151.2093° E");
    }

    #[test]
    fn durations_and_sizes() {
        assert_eq!(duration(Duration::from_secs(42)), "0:42");
        assert_eq!(duration(Duration::from_secs(3723)), "1:02:03");
        assert_eq!(pixel_size(4080, 3072), "4080 × 3072 · 12.5 MP");
        assert_eq!(
            time_of_day(CivilDateTime {
                year: 2026,
                month: 11,
                day: 28,
                hour: 9,
                minute: 5,
                second: 0
            }),
            "09:05"
        );
    }
}
