// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The values the user set, and when two values of a fact agree.
//!
//! Four facts describe an item both here and in its file: its capture
//! time, location, title and comment. Until Glister first reads the file,
//! they hold what an import knew: Shotwell's values, which are the file's
//! unless the user corrected them in Shotwell. So the first read compares
//! the two. Where the file agrees, its value is kept (with its UTC offset,
//! which Shotwell's lacks); where it disagrees or records nothing, the
//! imported value is the user's correction: it is kept and marked edited.
//!
//! An edited value is never replaced by reading the file. It is written to
//! the file's XMP sidecar (see [`crate::sidecars`]); the original is never
//! written. A capture time, title or comment read from that sidecar, where
//! it differs from the file's, is the user's too ([`sidecar_time`]): so a
//! library whose database was lost gets them back.
//!
//! A later Shotwell import changes a value only where Shotwell's changed
//! since the import before, comparing what Shotwell stores (its capture
//! time as Unix seconds, not the wall-clock time this computer's zone
//! makes of it). A changed value is taken unmarked, and the file's next
//! read compares the two again, as after the first import. A value
//! Shotwell no longer has was cleared there: it is cleared, marked. A
//! capture time set in Glister is newer than anything Shotwell holds: no
//! import replaces or clears it.
//!
//! A value Shotwell read from a tag Glister does not read (EXIF IFD0
//! `DateTime`, IPTC captions) also counts as a correction: it is kept the
//! same, only marked.

use glister_domain::{CaptureTime, GeoPoint, Orientation};
use jiff::{
    Timestamp,
    tz::{AmbiguousOffset, Offset, TimeZone},
};

/// Which of an item's describing facts the user set, in Glister or in
/// Shotwell, without its file holding it.
///
/// The bits are stored in the library database: never renumber one.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct EditedFacts(u32);

impl EditedFacts {
    pub const CAPTURE_TIME: Self = Self(1 << 0);
    pub const LOCATION: Self = Self(1 << 1);
    pub const TITLE: Self = Self(1 << 2);
    pub const COMMENT: Self = Self(1 << 3);
    /// The capture time was set in Glister, not Shotwell (it is also
    /// [`Self::CAPTURE_TIME`]). Shotwell's corrections keep following
    /// Shotwell, where the user may correct them again; Glister's would
    /// be undone by the next import, which still holds the old value.
    pub const CAPTURE_TIME_IN_GLISTER: Self = Self(1 << 4);
    /// The photo was rotated in Glister (`crate::orientations`): it is
    /// shown in the orientation the library holds, which neither its file
    /// nor a Shotwell import replaces. The partial index
    /// `media_items_turned` repeats this bit's value.
    pub const ORIENTATION: Self = Self(1 << 5);

    pub const fn empty() -> Self {
        Self(0)
    }

    /// Keeps every bit, including ones a newer build defined.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn contains(self, facts: Self) -> bool {
        self.0 & facts.0 == facts.0
    }

    pub const fn union(self, facts: Self) -> Self {
        Self(self.0 | facts.0)
    }

    /// The bits of `facts` set here.
    pub const fn intersection(self, facts: Self) -> Self {
        Self(self.0 & facts.0)
    }

    fn with(self, facts: Self, on: bool) -> Self {
        if on { self.union(facts) } else { self }
    }
}

/// How many items have each fact edited.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EditCounts {
    pub capture_time: u32,
    pub location: u32,
    pub title: u32,
    pub comment: u32,
}

/// Two positions closer than this, in degrees of latitude and longitude
/// (about a metre), are the same place: an editor's rounding, not a move.
const SAME_PLACE_DEGREES: f64 = 1e-5;

/// The instants `time` may stand for, in Unix seconds: each instant at
/// which a clock in `zone` shows its wall-clock time (one, or two in the
/// hour a change to winter time repeats), and its own when its UTC offset
/// is known. A wall-clock time that a change to summer time skips stands
/// for the two instants a clock set either side of the change would give
/// (a camera left on winter time shows it).
fn instants(time: CaptureTime, zone: &TimeZone) -> [Option<i64>; 3] {
    let own = time.instant_unix();
    let local = time.local.seconds();
    let Ok(as_if_utc) = Timestamp::from_second(local) else {
        return [own, None, None];
    };
    let at = |offset: Offset| Some(local - i64::from(offset.seconds()));
    match zone
        .to_ambiguous_timestamp(Offset::UTC.to_datetime(as_if_utc))
        .offset()
    {
        AmbiguousOffset::Unambiguous { offset } => [own, at(offset), None],
        AmbiguousOffset::Gap { before, after } | AmbiguousOffset::Fold { before, after } => {
            [own, at(before), at(after)]
        }
    }
}

/// Whether `a` and `b` may be the same moment: some instant can be both,
/// reading a time without an offset on a clock in `zone`.
///
/// Shotwell stores a capture time as Unix seconds: the file's wall-clock
/// time read in the zone of the computer that imported it, or, from an XMP
/// date or a video, the instant the file states. The import shows it as a
/// wall-clock time in `zone`, without an offset. So the file's time agrees
/// when its own instant is that one, or when its wall-clock time, read in
/// `zone`, is: Shotwell ignores the offset of an EXIF date.
pub(crate) fn same_moment(a: CaptureTime, b: CaptureTime, zone: &TimeZone) -> bool {
    let theirs = instants(b, zone);
    instants(a, zone)
        .into_iter()
        .flatten()
        .any(|instant| theirs.contains(&Some(instant)))
}

pub(crate) fn same_place(a: GeoPoint, b: GeoPoint) -> bool {
    (a.latitude - b.latitude).abs() < SAME_PLACE_DEGREES
        && (a.longitude - b.longitude).abs() < SAME_PLACE_DEGREES
}

/// Titles compare without their surrounding white space.
pub(crate) fn same_text(a: &str, b: &str) -> bool {
    a.trim() == b.trim()
}

/// Shotwell keeps the first 1,024 bytes of a comment it reads from a file
/// (`DEFAULT_USER_TEXT_INPUT_LENGTH`), counted with the `charset=Unicode `
/// prefix (at most 16 bytes) exiv2 puts first and Shotwell then removes.
const SHOTWELL_COMMENT_KEPT_BYTES: usize = 1024 - "charset=Unicode ".len();

/// Comments compare as Shotwell reads them from a file: line breaks as
/// spaces, without the surrounding white space. A comment as long as
/// Shotwell keeps agrees with any longer one it begins: cameras write
/// blocks of many kilobytes there, which Shotwell cut.
pub(crate) fn same_comment(a: &str, b: &str) -> bool {
    let flat = |text: &str| text.replace(['\r', '\n'], " ").trim().to_owned();
    let (a, b) = (flat(a), flat(b));
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short == long || (short.len() >= SHOTWELL_COMMENT_KEPT_BYTES && long.starts_with(&short))
}

/// The capture time an item takes from its file's XMP sidecar, which
/// Glister last `written` there (`None`: never, as far as this library
/// knows). One that differs from the file's own and from what Glister
/// wrote is a value the user set: in Glister, for a library rebuilt from
/// its sidecars after its database was lost, or in another program. It
/// fills in a capture time the library holds no edit for, replacing what
/// the file or a Shotwell import says. An edit the library holds (set in
/// Glister, or corrected in Shotwell and already compared with the file)
/// is newer than anything its sidecar may still hold, and stays; so does
/// a value Shotwell changed since Glister mirrored the old one.
pub(crate) fn sidecar_time(
    edited: EditedFacts,
    file: Option<CaptureTime>,
    sidecar: Option<CaptureTime>,
    written: Option<CaptureTime>,
) -> Option<CaptureTime> {
    // The same wall-clock time, with no offset contradicting the other.
    let same = |a: CaptureTime, b: CaptureTime| {
        a.local == b.local
            && (a.utc_offset == b.utc_offset || a.utc_offset.is_none() || b.utc_offset.is_none())
    };
    from_sidecar(
        edited.contains(EditedFacts::CAPTURE_TIME),
        file.as_ref(),
        sidecar,
        written.as_ref(),
        |a, b| same(*a, *b),
    )
}

/// The title an item takes from its file's XMP sidecar, by the rule of
/// [`sidecar_time`]: one that differs from the file's own and from what
/// Glister last `written` there fills in a title the library holds no edit
/// for. A blank one is no title.
pub(crate) fn sidecar_title(
    edited: EditedFacts,
    file: Option<&str>,
    sidecar: Option<String>,
    written: Option<&str>,
) -> Option<String> {
    from_sidecar(
        edited.contains(EditedFacts::TITLE),
        file,
        sidecar.filter(|title| !title.trim().is_empty()),
        written,
        same_text,
    )
}

/// The comment an item takes from its file's XMP sidecar, by the rule of
/// [`sidecar_time`]. A blank one is no comment.
pub(crate) fn sidecar_comment(
    edited: EditedFacts,
    file: Option<&str>,
    sidecar: Option<String>,
    written: Option<&str>,
) -> Option<String> {
    from_sidecar(
        edited.contains(EditedFacts::COMMENT),
        file,
        sidecar.filter(|comment| !comment.trim().is_empty()),
        written,
        same_comment,
    )
}

/// The orientation a photo takes from its file's XMP sidecar
/// (`tiff:Orientation`), by the rule of [`sidecar_time`]: one that
/// differs from the file's own and from what Glister last `written` there
/// is a rotation the user made, in Glister before its database was lost
/// or in another program.
pub(crate) fn sidecar_orientation(
    edited: EditedFacts,
    file: Option<Orientation>,
    sidecar: Option<Orientation>,
    written: Option<Orientation>,
) -> Option<Orientation> {
    from_sidecar(
        edited.contains(EditedFacts::ORIENTATION),
        file.as_ref(),
        sidecar,
        written.as_ref(),
        |a, b| a == b,
    )
}

/// The value of a fact a sidecar states, unless the fact is `edited` or
/// the value is the `same` as the file's or as the one Glister `written`.
fn from_sidecar<T, F: ?Sized>(
    edited: bool,
    file: Option<&F>,
    sidecar: Option<T>,
    written: Option<&F>,
    same: impl Fn(&F, &F) -> bool,
) -> Option<T>
where
    T: std::borrow::Borrow<F>,
{
    sidecar.filter(|value| {
        !edited
            && !file.is_some_and(|file| same(file, value.borrow()))
            && !written.is_some_and(|written| same(written, value.borrow()))
    })
}

/// An item's describing facts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Described {
    pub(crate) captured: Option<CaptureTime>,
    pub(crate) location: Option<GeoPoint>,
    pub(crate) title: Option<String>,
    pub(crate) comment: Option<String>,
}

/// Which read of the file the new values of the describing facts come
/// from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Incoming {
    /// The first, or the first since a Shotwell import changed a value:
    /// the stored values are an import's, to compare with.
    FirstRead,
    /// A later one.
    Reread,
}

/// The describing facts as Shotwell stores them, which a re-import
/// compares with the import before.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ShotwellFacts {
    /// Shotwell's `exposure_time`, Unix seconds.
    pub(crate) exposure_time: Option<i64>,
    pub(crate) location: Option<GeoPoint>,
    pub(crate) title: Option<String>,
    pub(crate) comment: Option<String>,
}

/// The stored facts and their edited marks after a Shotwell import whose
/// values are `incoming` (as stored) and `now` (as Shotwell stores them),
/// where `last` is what the import before stored, when known; and whether
/// the file must be compared with them again.
pub(crate) fn apply_shotwell(
    stored: Described,
    edited: EditedFacts,
    incoming: Described,
    now: &ShotwellFacts,
    last: Option<&ShotwellFacts>,
) -> (Described, EditedFacts, bool) {
    let (captured, time_edited, time_again) =
        if edited.contains(EditedFacts::CAPTURE_TIME_IN_GLISTER) {
            (stored.captured, true, false)
        } else {
            shotwell_field(
                stored.captured,
                edited.contains(EditedFacts::CAPTURE_TIME),
                incoming.captured,
                &now.exposure_time,
                last.map(|last| &last.exposure_time),
            )
        };
    let (location, location_edited, location_again) = shotwell_field(
        stored.location,
        edited.contains(EditedFacts::LOCATION),
        incoming.location,
        &now.location,
        last.map(|last| &last.location),
    );
    let (title, title_edited, title_again) = shotwell_field(
        stored.title,
        edited.contains(EditedFacts::TITLE),
        incoming.title,
        &now.title,
        last.map(|last| &last.title),
    );
    let (comment, comment_edited, comment_again) = shotwell_field(
        stored.comment,
        edited.contains(EditedFacts::COMMENT),
        incoming.comment,
        &now.comment,
        last.map(|last| &last.comment),
    );
    (
        Described {
            captured,
            location,
            title,
            comment,
        },
        with_facts(
            edited,
            [time_edited, location_edited, title_edited, comment_edited],
        ),
        time_again || location_again || title_again || comment_again,
    )
}

/// One fact after a Shotwell import: its value, whether it is edited, and
/// whether the file must be compared with it again.
fn shotwell_field<T, R: PartialEq>(
    stored: Option<T>,
    edited: bool,
    incoming: Option<T>,
    now: &Option<R>,
    last: Option<&Option<R>>,
) -> (Option<T>, bool, bool) {
    if last == Some(now) {
        return (stored, edited, false);
    }
    match incoming {
        Some(value) => (Some(value), false, true),
        // Cleared in Shotwell.
        None if last.is_some_and(Option::is_some) => (None, true, false),
        // Not known before, and nothing now: nothing to change.
        None => (stored, edited, false),
    }
}

/// `edited` with the four describing facts' marks replaced by `marks`
/// (capture time, location, title, comment); bits a newer build defined
/// stay as they are.
fn with_facts(edited: EditedFacts, marks: [bool; 4]) -> EditedFacts {
    let all = EditedFacts::CAPTURE_TIME
        .union(EditedFacts::LOCATION)
        .union(EditedFacts::TITLE)
        .union(EditedFacts::COMMENT);
    let [time, location, title, comment] = marks;
    EditedFacts::from_bits(edited.bits() & !all.bits())
        .with(EditedFacts::CAPTURE_TIME, time)
        .with(EditedFacts::LOCATION, location)
        .with(EditedFacts::TITLE, title)
        .with(EditedFacts::COMMENT, comment)
}

/// The stored facts and their edited marks once `incoming` values from
/// the file's `source` read are taken into account.
pub(crate) fn reconcile(
    stored: Described,
    edited: EditedFacts,
    incoming: Described,
    source: Incoming,
    zone: &TimeZone,
) -> (Described, EditedFacts) {
    let (captured, time_edited) = field(
        stored.captured,
        incoming.captured,
        edited.contains(EditedFacts::CAPTURE_TIME),
        source,
        |a, b| same_moment(*a, *b, zone),
    );
    let (location, location_edited) = field(
        stored.location,
        incoming.location,
        edited.contains(EditedFacts::LOCATION),
        source,
        |a, b| same_place(*a, *b),
    );
    let (title, title_edited) = field(
        stored.title,
        incoming.title,
        edited.contains(EditedFacts::TITLE),
        source,
        |a, b| same_text(a, b),
    );
    let (comment, comment_edited) = field(
        stored.comment,
        incoming.comment,
        edited.contains(EditedFacts::COMMENT),
        source,
        |a, b| same_comment(a, b),
    );
    let edited = with_facts(
        edited,
        [time_edited, location_edited, title_edited, comment_edited],
    );
    (
        Described {
            captured,
            location,
            title,
            comment,
        },
        edited,
    )
}

/// One fact: its value and whether it is edited.
fn field<T>(
    stored: Option<T>,
    incoming: Option<T>,
    edited: bool,
    source: Incoming,
    same: impl Fn(&T, &T) -> bool,
) -> (Option<T>, bool) {
    let agrees = |stored: &T| incoming.as_ref().is_some_and(|value| same(stored, value));
    match source {
        Incoming::FirstRead | Incoming::Reread if edited => (stored, true),
        Incoming::FirstRead if stored.as_ref().is_some_and(|value| !agrees(value)) => {
            (stored, true)
        }
        Incoming::FirstRead | Incoming::Reread => (incoming.or(stored), false),
    }
}

#[cfg(test)]
mod tests {
    use glister_domain::{LocalDateTime, UtcOffset};
    use jiff::civil;

    use super::*;

    fn paris() -> TimeZone {
        TimeZone::get("Europe/Paris").expect("the Paris zone")
    }

    /// A wall-clock time as the library stores it.
    fn wall_clock(year: i16, month: i8, day: i8, hour: i8, minute: i8) -> LocalDateTime {
        let civil = civil::datetime(year, month, day, hour, minute, 0, 0);
        LocalDateTime::from_seconds(
            Offset::UTC
                .to_timestamp(civil)
                .expect("in range")
                .as_second(),
        )
    }

    fn time(local: LocalDateTime, offset_hours: Option<i32>) -> CaptureTime {
        CaptureTime {
            local,
            utc_offset: offset_hours.and_then(|hours| UtcOffset::from_seconds(hours * 3600)),
        }
    }

    /// What the import makes of Shotwell's `exposure_time`: the instant's
    /// wall-clock time in `zone`, without an offset.
    fn from_shotwell(unix: i64, zone: &TimeZone) -> CaptureTime {
        let offset = zone.to_offset(Timestamp::from_second(unix).expect("in range"));
        time(
            LocalDateTime::from_seconds(unix + i64::from(offset.seconds())),
            None,
        )
    }

    /// Shotwell's `exposure_time` for a wall-clock time read in `zone`, as
    /// GLib's `DateTime (local, ...)` resolves it.
    fn shotwell_seconds(local: LocalDateTime, zone: &TimeZone) -> i64 {
        let civil =
            Offset::UTC.to_datetime(Timestamp::from_second(local.seconds()).expect("in range"));
        zone.to_ambiguous_timestamp(civil)
            .compatible()
            .expect("resolved")
            .as_second()
    }

    #[test]
    fn a_time_without_an_offset_agrees_with_shotwell_on_the_same_wall_clock() {
        let zone = paris();
        // Winter, summer, and either side of both changes of 2024.
        for local in [
            wall_clock(2024, 1, 15, 12, 0),
            wall_clock(2024, 7, 14, 18, 30),
            wall_clock(2024, 3, 31, 1, 59),
            wall_clock(2024, 3, 31, 3, 0),
            wall_clock(2024, 10, 27, 1, 59),
            wall_clock(2024, 10, 27, 3, 0),
        ] {
            let file = time(local, None);
            let shotwell = from_shotwell(shotwell_seconds(local, &zone), &zone);
            assert_eq!(shotwell, file);
            assert!(same_moment(shotwell, file, &zone), "{local:?}");
        }
    }

    #[test]
    fn a_time_with_an_offset_agrees_whichever_way_shotwell_read_it() {
        let zone = paris();
        // 18:30 in Tokyo is 11:30 in Paris (summer time).
        let file = time(wall_clock(2024, 7, 14, 18, 30), Some(9));
        // From EXIF, Shotwell ignores the offset: 18:30 Paris time.
        let exif = from_shotwell(
            shotwell_seconds(wall_clock(2024, 7, 14, 18, 30), &zone),
            &zone,
        );
        // From XMP, it keeps the instant: shown as 11:30 in Paris.
        let xmp = from_shotwell(file.instant_unix().expect("instant"), &zone);
        assert_eq!(xmp.local, wall_clock(2024, 7, 14, 11, 30));

        assert!(same_moment(exif, file, &zone));
        assert!(same_moment(xmp, file, &zone));
    }

    #[test]
    fn the_hour_winter_time_repeats_agrees_with_either_instant() {
        let zone = paris();
        // 02:30 on 2024-10-27 happens at 00:30 and at 01:30 UTC.
        let local = wall_clock(2024, 10, 27, 2, 30);
        let summer = time(local, Some(2));
        let winter = time(local, Some(1));
        let shotwell = from_shotwell(shotwell_seconds(local, &zone), &zone);

        assert!(same_moment(shotwell, summer, &zone));
        assert!(same_moment(shotwell, winter, &zone));
        assert!(same_moment(time(local, None), winter, &zone));
        // An hour later on the wall clock is another moment.
        let later = time(wall_clock(2024, 10, 27, 3, 30), None);
        assert!(!same_moment(shotwell, later, &zone));
    }

    #[test]
    fn a_skipped_hour_agrees_with_the_time_shotwell_moved_it_to() {
        let zone = paris();
        // A camera left on winter time shows 02:30 on 2024-03-31, an hour
        // the change to summer time skips: GLib reads it as 03:30.
        let file = time(wall_clock(2024, 3, 31, 2, 30), None);
        let shotwell = from_shotwell(shotwell_seconds(file.local, &zone), &zone);
        assert_eq!(shotwell.local, wall_clock(2024, 3, 31, 3, 30));

        assert!(same_moment(shotwell, file, &zone));
        assert!(same_moment(file, shotwell, &zone));
        // A correction of an hour elsewhere in the day is not mistaken.
        let noon = time(wall_clock(2024, 3, 31, 12, 0), None);
        let corrected = time(wall_clock(2024, 3, 31, 13, 0), None);
        assert!(!same_moment(noon, corrected, &zone));
    }

    #[test]
    fn a_corrected_time_does_not_agree() {
        let zone = paris();
        let file = time(wall_clock(2024, 7, 14, 18, 30), Some(2));
        for corrected in [
            wall_clock(2024, 7, 14, 18, 31),
            wall_clock(2024, 7, 14, 19, 30),
            wall_clock(1998, 7, 14, 18, 30),
        ] {
            assert!(!same_moment(time(corrected, None), file, &zone));
        }
        // Without an offset either.
        let file = time(wall_clock(2024, 7, 14, 18, 30), None);
        assert!(!same_moment(
            time(wall_clock(2024, 7, 14, 20, 30), None),
            file,
            &zone
        ));
    }

    #[test]
    fn a_sidecar_time_fills_in_only_what_the_library_did_not_edit_or_write() {
        let file = time(wall_clock(2024, 7, 14, 18, 30), Some(2));
        let corrected = time(wall_clock(1990, 7, 14, 18, 30), None);
        let without_offset = time(file.local, None);
        let nothing = EditedFacts::empty();
        let in_glister = EditedFacts::CAPTURE_TIME.union(EditedFacts::CAPTURE_TIME_IN_GLISTER);

        assert_eq!(
            sidecar_time(nothing, Some(file), Some(corrected), None),
            Some(corrected)
        );
        assert_eq!(
            sidecar_time(nothing, None, Some(corrected), None),
            Some(corrected)
        );
        // The file's own time, with or without its offset, is no edit.
        assert_eq!(sidecar_time(nothing, Some(file), Some(file), None), None);
        assert_eq!(
            sidecar_time(nothing, Some(file), Some(without_offset), None),
            None
        );
        // Another offset is.
        let elsewhere = time(file.local, Some(-5));
        assert_eq!(
            sidecar_time(nothing, Some(file), Some(elsewhere), None),
            Some(elsewhere)
        );
        // An edit the library holds stays: set in Glister or in Shotwell.
        assert_eq!(
            sidecar_time(in_glister, Some(file), Some(corrected), None),
            None
        );
        assert_eq!(
            sidecar_time(EditedFacts::CAPTURE_TIME, Some(file), Some(corrected), None),
            None
        );
        // What Glister wrote there itself tells nothing new.
        assert_eq!(
            sidecar_time(nothing, Some(file), Some(corrected), Some(corrected)),
            None
        );
        assert_eq!(sidecar_time(nothing, Some(file), None, None), None);
    }

    #[test]
    fn places_and_texts_agree_despite_rounding_and_white_space() {
        let place = GeoPoint::new(48.858_37, 2.294_48).expect("place");
        let rounded = GeoPoint::new(48.858_370_4, 2.294_479_6).expect("place");
        let elsewhere = GeoPoint::new(48.86, 2.294_48).expect("place");
        assert!(same_place(place, rounded));
        assert!(!same_place(place, elsewhere));
        assert!(same_text(" Beach ", "Beach"));
        assert!(!same_text("Beach", "beach"));
    }

    #[test]
    fn a_comment_agrees_with_shotwells_reading_of_it() {
        assert!(same_comment("Two\nlines ", "Two lines"));
        assert!(!same_comment("Two lines", "Two lines, and more"));
        // A camera's 15 kB block, which Shotwell cut after 1,010 bytes.
        let block = "k=v;".repeat(4000);
        let cut = &block[..1024 - "charset=Ascii ".len()];
        assert!(same_comment(cut, &block));
        assert!(same_comment(&block, cut));
        assert!(!same_comment(&block[..500], &block));
    }

    fn described(captured: Option<CaptureTime>, title: Option<&str>) -> Described {
        Described {
            captured,
            title: title.map(str::to_owned),
            ..Described::default()
        }
    }

    #[test]
    fn the_first_read_keeps_what_the_file_contradicts_or_lacks() {
        let zone = TimeZone::UTC;
        let shotwell = time(wall_clock(1998, 7, 14, 18, 30), None);
        let file = time(wall_clock(2024, 7, 14, 18, 30), Some(2));

        let (kept, edited) = reconcile(
            described(Some(shotwell), Some("Beach")),
            EditedFacts::empty(),
            described(Some(file), None),
            Incoming::FirstRead,
            &zone,
        );
        assert_eq!(kept, described(Some(shotwell), Some("Beach")));
        assert_eq!(edited, EditedFacts::CAPTURE_TIME.union(EditedFacts::TITLE));

        // Where they agree, the file's value, with its offset, is kept.
        let agreeing = time(wall_clock(2024, 7, 14, 16, 30), None);
        let (kept, edited) = reconcile(
            described(Some(agreeing), Some("Beach")),
            EditedFacts::empty(),
            described(Some(file), Some(" Beach")),
            Incoming::FirstRead,
            &zone,
        );
        assert_eq!(kept, described(Some(file), Some(" Beach")));
        assert_eq!(edited, EditedFacts::empty());
    }

    #[test]
    fn reading_again_never_replaces_an_edit() {
        let zone = TimeZone::UTC;
        let edit = time(wall_clock(1998, 7, 14, 18, 30), None);
        let file = time(wall_clock(2024, 7, 14, 18, 30), None);
        let newer_bit = EditedFacts::from_bits(1 << 20);

        let (kept, edited) = reconcile(
            described(Some(edit), None),
            EditedFacts::CAPTURE_TIME.union(newer_bit),
            described(Some(file), Some("From the file")),
            Incoming::Reread,
            &zone,
        );

        assert_eq!(kept, described(Some(edit), Some("From the file")));
        assert_eq!(edited, EditedFacts::CAPTURE_TIME.union(newer_bit));
    }

    #[test]
    fn shotwell_changes_only_what_it_changed_since_the_import_before() {
        let edit = time(wall_clock(1998, 7, 14, 18, 30), None);
        let stored = Described {
            captured: Some(edit),
            title: Some("Set in Glister".to_owned()),
            comment: Some("Kept".to_owned()),
            ..Described::default()
        };
        let edited = EditedFacts::CAPTURE_TIME.union(EditedFacts::TITLE);
        let last = ShotwellFacts {
            exposure_time: Some(100),
            title: Some("Old".to_owned()),
            comment: Some("Note".to_owned()),
            ..ShotwellFacts::default()
        };
        // The same values, whatever wall-clock time this zone makes of
        // them: nothing changes.
        let incoming = Described {
            captured: Some(time(wall_clock(2024, 7, 14, 18, 30), None)),
            title: Some("Old".to_owned()),
            comment: Some("Note".to_owned()),
            ..Described::default()
        };
        assert_eq!(
            apply_shotwell(stored.clone(), edited, incoming.clone(), &last, Some(&last)),
            (stored.clone(), edited, false)
        );

        // A new time is taken unmarked, to compare with the file again; a
        // cleared comment is cleared, marked.
        let now = ShotwellFacts {
            exposure_time: Some(200),
            comment: None,
            ..last.clone()
        };
        let incoming = Described {
            comment: None,
            ..incoming
        };
        let (described, marks, again) =
            apply_shotwell(stored.clone(), edited, incoming.clone(), &now, Some(&last));
        assert_eq!(described.captured, incoming.captured);
        assert_eq!(described.title, stored.title);
        assert_eq!(described.comment, None);
        assert_eq!(marks, EditedFacts::TITLE.union(EditedFacts::COMMENT));
        assert!(again);

        // Unknown before: what Shotwell has is taken; what it lacks is
        // left.
        let (described, marks, _) = apply_shotwell(stored.clone(), edited, incoming, &now, None);
        assert_eq!(described.title.as_deref(), Some("Old"));
        assert_eq!(described.comment.as_deref(), Some("Kept"));
        assert_eq!(marks, EditedFacts::empty());
    }
}
