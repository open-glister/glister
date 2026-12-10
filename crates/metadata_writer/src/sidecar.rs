// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A picture's XMP sidecar: `photo.jpg.xmp` beside `photo.jpg`, the name
//! darktable, digiKam and Immich write and read first. Keeping the whole
//! file name tells `photo.jpg` and `photo.cr2` apart; `photo.xmp`
//! (Lightroom's name) would describe both.
//!
//! Glister writes standard properties there, and never the picture
//! itself: the capture time, place, title, comment and orientation
//! ([`write_values`]) and the keywords ([`write_keywords`]). A photo's
//! edits are the one exception: no standard property states them
//! exactly, so they go under Glister's own namespace ([`PhotoEdits`]),
//! and a plain crop under Camera Raw's too. An existing sidecar is edited as text
//! ([`crate::xmp_text`]): every byte other programs wrote stays. A sidecar
//! that cannot be edited safely is left as it is, and the write refused.
//!
//! When an item no longer has a value Glister wrote (its change was
//! undone, or its title removed), Glister takes that value back out of
//! the sidecar. A sidecar left exactly as Glister creates one, holding
//! nothing, is deleted; any other keeps everything else.
//!
//! A write never leaves a half-written sidecar:
//!
//! 1. The picture's folder, once its symbolic links are resolved, must lie
//!    inside the library root. The sidecar is read without following a
//!    symbolic link; it must be a regular file with one name, of the same
//!    owner as files Glister creates.
//! 2. The new content goes to `.photo.jpg.xmp.glister-tmp` in the same
//!    folder, which is flushed to disk (`fsync`).
//! 3. The sidecar is read again: if another program changed it meanwhile,
//!    the temporary file is dropped and the write starts over from step 1,
//!    once. A second change gives up.
//! 4. The temporary file replaces the sidecar (`rename`; a new sidecar is
//!    never put over a file that appeared meanwhile), and the folder is
//!    flushed, so the rename survives a power cut.
//!
//! A sidecar to delete goes through steps 1 and 3 the same way: it is
//! deleted (`unlink`) only if it is still as read, then the folder is
//! flushed.
//!
//! Keywords merge with those other programs wrote ([`write_keywords`]):
//! Glister adds the ones it wants that are missing, and removes only those
//! it added itself, which its caller keeps track of.
//!
//! A crash leaves either the old sidecar or the new one, and at worst the
//! temporary file, which the next write of that sidecar replaces.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use glister_domain::{CaptureTime, GeoPoint, Orientation, PixelSize, RelativePath};
use glister_edits::Edits;
use jiff::{SignedDuration, civil};
use tempfile::TempPath;

use crate::xmp_text::{
    self, BLACK_POINT, CONTRAST, CROP, CROP_ANGLE, CROP_BOTTOM, CROP_LEFT, CROP_RIGHT, CROP_TOP,
    DATE_CREATED, DATE_TIME_ORIGINAL, DESCRIPTION, EXPOSURE, GPS_LATITUDE, GPS_LONGITUDE, HAS_CROP,
    HIERARCHICAL_SUBJECT, HIGHLIGHTS, MAX_DOCUMENT_BYTES, ORIENTATION, Property, RED_EYES,
    SATURATION, SHADOWS, STRAIGHTEN, SUBJECT, TEMPERATURE, TINT, TITLE, Unsupported, WHITE_POINT,
};

/// The sidecar of the file at `file`: the same path with `.xmp` added.
pub fn sidecar_path(file: &Path) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(".xmp");
    PathBuf::from(path)
}

/// What a write did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Written {
    Created,
    Updated,
    /// The sidecar held nothing but what was removed, in a file as
    /// Glister creates one: it is gone.
    Deleted,
    /// The sidecar held the values already: nothing was written.
    Unchanged,
}

/// What [`update`] does to a sidecar.
#[derive(Debug, Eq, PartialEq)]
enum Edit {
    /// Nothing: it holds what it should.
    Keep,
    /// Replace its content with this text.
    Replace(String),
    /// Delete it: it holds nothing worth keeping.
    Delete,
}

/// Why a sidecar was not written. Nothing was changed.
#[derive(Debug)]
pub enum SidecarError {
    /// Writing it would not be safe; trying again will not change that
    /// until the user does something about it.
    Refused(Refusal),
    /// Another program changed the sidecar while Glister edited it, twice.
    ChangedMeanwhile,
    /// Reading or writing failed: a read-only folder, a full disk, a
    /// picture that is not there (an unmounted drive).
    Io(io::Error),
}

/// Why writing a sidecar would not be safe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The picture's path leads outside the library folder.
    OutsideLibrary,
    /// The sidecar is a symbolic link, a folder or a device.
    NotRegularFile,
    /// The sidecar has other names (hard links), which would keep the old
    /// content.
    HardLinked,
    /// The sidecar belongs to another user: replacing it would change its
    /// owner.
    OtherOwner,
    /// The existing sidecar cannot be edited safely.
    Unsupported(Unsupported),
    /// The date has no XMP form (a year before 1 or after 9999).
    DateOutOfRange,
}

impl std::fmt::Display for SidecarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "refused: {refusal}"),
            Self::ChangedMeanwhile => f.write_str("changed by another program meanwhile"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutsideLibrary => f.write_str("outside the library folder"),
            Self::NotRegularFile => f.write_str("the sidecar is not a regular file"),
            Self::HardLinked => f.write_str("the sidecar has several names (hard links)"),
            Self::OtherOwner => f.write_str("the sidecar belongs to another user"),
            Self::Unsupported(unsupported) => write!(f, "the sidecar holds {unsupported}"),
            Self::DateOutOfRange => f.write_str("the date has no XMP form"),
        }
    }
}

impl std::error::Error for SidecarError {}

impl From<io::Error> for SidecarError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Unsupported> for SidecarError {
    fn from(unsupported: Unsupported) -> Self {
        refused(unsupported)
    }
}

/// The values Glister mirrors to a sidecar besides the keywords, each as
/// the library holds it, `None` where it holds none to write there.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Values {
    /// The capture time, as `exif:DateTimeOriginal` and
    /// `photoshop:DateCreated`: the original date in XMP, as darktable,
    /// digiKam, Immich and GNOME's file indexer read it, and its form in
    /// the Metadata Working Group's guidelines, which require both to
    /// agree. Each holds the wall-clock time, with its UTC offset when
    /// known.
    pub captured: Option<CaptureTime>,
    /// Where it was taken, when set by hand, as `exif:GPSLatitude` and
    /// `exif:GPSLongitude` ([`xmp_coordinates`]).
    pub location: Option<GeoPoint>,
    /// The title, as `dc:title` in the default language.
    pub title: Option<String>,
    /// The comment, as `dc:description` in the default language: the
    /// Metadata Working Group's description.
    pub description: Option<String>,
    /// How a photo rotated in Glister is shown, as `tiff:Orientation`:
    /// the Exif orientation, 1 to 8. The picture file keeps its own.
    pub orientation: Option<Orientation>,
    /// The edits of a photo edited in Glister.
    pub edits: Option<PhotoEdits>,
}

/// A photo's edits made in Glister, as the library holds them. Its
/// sidecar states them under Glister's namespace, exactly: a rebuilt
/// library reads them back. A crop on a photo not straightened is stated
/// under Camera Raw's too (`crs:CropLeft` and the like), which darktable
/// and Lightroom read, unless the sidecar holds another program's crop
/// there. Their own form of a straightened crop is not documented, and is
/// left out.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PhotoEdits {
    /// The edits as the library keeps them (`Edits::to_text`).
    pub transformations: String,
    /// The photo's stored size, which Camera Raw's crop is fractions of.
    pub stored: Option<PixelSize>,
}

/// Camera Raw's crop: another program's stays as it is.
const CAMERA_RAW_CROP: [Property; 6] = [
    HAS_CROP,
    CROP_LEFT,
    CROP_TOP,
    CROP_RIGHT,
    CROP_BOTTOM,
    CROP_ANGLE,
];

/// Every property stating a photo's edits.
const EDIT_PROPERTIES: [Property; 18] = [
    STRAIGHTEN,
    CROP,
    RED_EYES,
    BLACK_POINT,
    WHITE_POINT,
    EXPOSURE,
    CONTRAST,
    HIGHLIGHTS,
    SHADOWS,
    TEMPERATURE,
    TINT,
    SATURATION,
    HAS_CROP,
    CROP_LEFT,
    CROP_TOP,
    CROP_RIGHT,
    CROP_BOTTOM,
    CROP_ANGLE,
];

impl PhotoEdits {
    /// The properties stating these edits, each with its value: those of
    /// the edits that change something.
    fn properties(&self) -> Vec<(Property, String)> {
        let edits = Edits::from_text(&self.transformations);
        let mut properties = Vec::new();
        let straightened = edits.straighten_degrees.filter(|degrees| *degrees != 0.0);
        if let Some(degrees) = straightened {
            properties.push((STRAIGHTEN, degrees.to_string()));
        }
        if let Some(crop) = edits.crop {
            properties.push((
                CROP,
                format!("{} {} {} {}", crop.left, crop.top, crop.right, crop.bottom),
            ));
            if straightened.is_none()
                && let Some(size) = self.stored
                && let Some((left, top, width, height)) = crop.region(size.width(), size.height())
            {
                let fraction =
                    |pixels: u32, of: u32| format!("{:.6}", f64::from(pixels) / f64::from(of));
                properties.extend([
                    (HAS_CROP, "True".to_owned()),
                    (CROP_LEFT, fraction(left, size.width())),
                    (CROP_TOP, fraction(top, size.height())),
                    (CROP_RIGHT, fraction(left + width, size.width())),
                    (CROP_BOTTOM, fraction(top + height, size.height())),
                    (CROP_ANGLE, "0".to_owned()),
                ]);
            }
        }
        if !edits.red_eyes.is_empty() {
            let eyes: Vec<String> = edits
                .red_eyes
                .iter()
                .map(|eye| format!("{},{},{}", eye.center_x, eye.center_y, eye.radius))
                .collect();
            properties.push((RED_EYES, eyes.join(" ")));
        }
        if let Some(adjustments) = edits.adjustments.filter(|it| !it.is_identity()) {
            properties.extend([
                (BLACK_POINT, adjustments.black_point.to_string()),
                (WHITE_POINT, adjustments.white_point.to_string()),
                (EXPOSURE, adjustments.exposure.to_string()),
                (CONTRAST, adjustments.contrast.to_string()),
                (HIGHLIGHTS, adjustments.highlights.to_string()),
                (SHADOWS, adjustments.shadows.to_string()),
                (TEMPERATURE, adjustments.temperature.to_string()),
                (TINT, adjustments.tint.to_string()),
                (SATURATION, adjustments.saturation.to_string()),
            ]);
        }
        properties
    }
}

/// The properties stating `edits`, none for none.
fn edit_properties(edits: Option<&PhotoEdits>) -> Vec<(Property, String)> {
    edits.map(PhotoEdits::properties).unwrap_or_default()
}

/// `text` with `property` set to the value `wanted`, or else without the
/// value `written`, if it still holds it; `None` when nothing changes.
fn set_or_remove(
    text: &str,
    property: Property,
    wanted: Option<&str>,
    written: Option<&str>,
) -> Result<Option<String>, Unsupported> {
    match (wanted, written) {
        (Some(value), _) => xmp_text::set_property(text, property, value),
        (None, Some(value)) => xmp_text::remove_property(text, property, value),
        (None, None) => Ok(None),
    }
}

/// Writes the values Glister `wanted` to the sidecar of the library file
/// `file`, under the library folder `root`, where Glister `written` others
/// before:
///
/// - each value wanted is written, replacing what the sidecar held there;
/// - a value written before and no longer wanted is taken back out, only
///   if the sidecar still holds it: a value another program wrote since
///   stays, as does everything else in the sidecar.
///
/// Nothing wanted and no sidecar: none is created. A sidecar then left
/// exactly as Glister creates one, holding nothing, is deleted. A sidecar
/// missing or holding none of the values to take out is left as it is.
pub fn write_values(
    root: &Path,
    file: &RelativePath,
    wanted: &Values,
    written: &Values,
) -> Result<Written, SidecarError> {
    let date = |time: Option<CaptureTime>| {
        time.map(|time| xmp_date(time).ok_or(SidecarError::Refused(Refusal::DateOutOfRange)))
            .transpose()
    };
    let (wanted_date, written_date) = (date(wanted.captured)?, date(written.captured)?);
    let (wanted_latitude, wanted_longitude) = wanted.location.map(xmp_coordinates).unzip();
    let (written_latitude, written_longitude) = written.location.map(xmp_coordinates).unzip();
    let turned = |orientation: Option<Orientation>| orientation.map(|it| it.exif().to_string());
    let (wanted_turn, written_turn) = (turned(wanted.orientation), turned(written.orientation));
    let (wanted_edits, written_edits) = (
        edit_properties(wanted.edits.as_ref()),
        edit_properties(written.edits.as_ref()),
    );
    let mut simple = vec![
        (
            DATE_TIME_ORIGINAL,
            wanted_date.clone(),
            written_date.clone(),
        ),
        (DATE_CREATED, wanted_date, written_date),
        (GPS_LATITUDE, wanted_latitude, written_latitude),
        (GPS_LONGITUDE, wanted_longitude, written_longitude),
        (ORIENTATION, wanted_turn, written_turn),
    ];
    for property in EDIT_PROPERTIES {
        let value = |properties: &[(Property, String)]| {
            properties
                .iter()
                .find(|(each, _)| *each == property)
                .map(|(_, value)| value.clone())
        };
        simple.push((property, value(&wanted_edits), value(&written_edits)));
    }
    // A Camera Raw crop is Glister's when it is exactly the one Glister
    // wrote; else another program's.
    let crop_written: Vec<Option<String>> = CAMERA_RAW_CROP
        .into_iter()
        .map(|property| {
            written_edits
                .iter()
                .find(|(each, _)| *each == property)
                .map(|(_, value)| value.clone())
        })
        .collect();
    let wants_nothing = wanted.title.is_none()
        && wanted.description.is_none()
        && simple.iter().all(|(_, wanted, _)| wanted.is_none());
    let (folder, name) = sidecar_location(root, file)?;
    update(&folder, &name, |current| {
        if current.is_none() && wants_nothing {
            return Ok(Edit::Keep);
        }
        let mut text = current.unwrap_or(xmp_text::NEW_SIDECAR).to_owned();
        let mut changed = current.is_none();
        let crop_held = CAMERA_RAW_CROP
            .into_iter()
            .map(|property| xmp_text::property_value(&text, property))
            .collect::<Result<Vec<_>, _>>()?;
        let foreign_crop = crop_held != crop_written && crop_held.iter().any(Option::is_some);
        for (property, wanted, written) in &simple {
            if foreign_crop && CAMERA_RAW_CROP.contains(property) {
                continue;
            }
            if let Some(edited) =
                set_or_remove(&text, *property, wanted.as_deref(), written.as_deref())?
            {
                text = edited;
                changed = true;
            }
        }
        for (property, wanted, written) in [
            (TITLE, &wanted.title, &written.title),
            (DESCRIPTION, &wanted.description, &written.description),
        ] {
            let edited = match (wanted, written) {
                (Some(value), _) => xmp_text::set_alt_default(&text, property, Some(value))?,
                (None, Some(value))
                    if xmp_text::alt_default(&text, property)?.as_ref() == Some(value) =>
                {
                    xmp_text::set_alt_default(&text, property, None)?
                }
                (None, _) => None,
            };
            if let Some(edited) = edited {
                text = edited;
                changed = true;
            }
        }
        Ok(if !changed {
            Edit::Keep
        } else if current.is_some() && xmp_text::holds_nothing(&text) {
            Edit::Delete
        } else {
            Edit::Replace(text)
        })
    })
}

/// A picture's keywords, as a sidecar states them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Keywords {
    /// The names of its tags (`dc:subject`).
    pub names: Vec<String>,
    /// The paths of its tags from the top, their levels joined by `|`:
    /// `Places|Paris` (`lr:hierarchicalSubject`).
    pub paths: Vec<String>,
}

impl Keywords {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.paths.is_empty()
    }
}

/// Merges the keywords Glister `wanted` into the sidecar of the library
/// file `file`, under `root`, with those already there:
///
/// - a keyword wanted and missing is added after the others;
/// - a keyword no longer wanted is removed only if it is among those
///   Glister `added` there by its previous write: one another program
///   wrote stays, as does everything else in the sidecar.
///
/// Returns what was done, and the keywords Glister added: those wanted
/// that were not there before it wrote them, and those it had added
/// already. The caller keeps them for the next write.
///
/// Before the sidecar changes, `claim` is given the keywords Glister will
/// have added once it has: the caller keeps them at once, so a stop
/// between this write and its record of it does not make them look like
/// another program's, which Glister would never take out. Its error
/// cancels the write.
///
/// Nothing wanted and no sidecar: none is created. A sidecar then left
/// exactly as Glister creates one, holding nothing, is deleted.
pub fn write_keywords(
    root: &Path,
    file: &RelativePath,
    wanted: &Keywords,
    added: &Keywords,
    mut claim: impl FnMut(&Keywords) -> io::Result<()>,
) -> Result<(Written, Keywords), SidecarError> {
    let (folder, name) = sidecar_location(root, file)?;
    let mut now_added = Keywords::default();
    let written = update(&folder, &name, |current| {
        let mut text = current.unwrap_or(xmp_text::NEW_SIDECAR).to_owned();
        let mut changed = false;
        for (property, wanted, added, now_added) in [
            (SUBJECT, &wanted.names, &added.names, &mut now_added.names),
            (
                HIERARCHICAL_SUBJECT,
                &wanted.paths,
                &added.paths,
                &mut now_added.paths,
            ),
        ] {
            let present = xmp_text::bag_items(&text, property)?;
            let (items, added) = merge(&present, wanted, added);
            if let Some(edited) = xmp_text::set_bag(&text, property, &items)? {
                text = edited;
                changed = true;
            }
            *now_added = added;
        }
        if !changed {
            return Ok(Edit::Keep);
        }
        claim(&now_added)?;
        Ok(if current.is_some() && xmp_text::holds_nothing(&text) {
            Edit::Delete
        } else {
            Edit::Replace(text)
        })
    })?;
    Ok((written, now_added))
}

/// The list `present` in a sidecar once merged with the values Glister
/// `wanted`, as [`write_keywords`] says, and the values Glister added.
fn merge(present: &[String], wanted: &[String], added: &[String]) -> (Vec<String>, Vec<String>) {
    let mut items: Vec<String> = present
        .iter()
        .filter(|item| wanted.contains(item) || !added.contains(item))
        .cloned()
        .collect();
    let mut now_added = Vec::new();
    for value in wanted {
        if !items.contains(value) {
            items.push(value.clone());
        }
        if (added.contains(value) || !present.contains(value)) && !now_added.contains(value) {
            now_added.push(value.clone());
        }
    }
    (items, now_added)
}

/// The XMP date of a wall-clock time: `2024-07-14T18:30:05`, followed by
/// its offset when known (`+02:00`). An offset that is not a whole number
/// of minutes, which XMP cannot state, is left out.
pub fn xmp_date(time: CaptureTime) -> Option<String> {
    // The wall-clock seconds count from 1970-01-01 00:00:00 on that clock.
    let local = civil::DateTime::constant(1970, 1, 1, 0, 0, 0, 0)
        .checked_add(SignedDuration::from_secs(time.local.seconds()))
        .ok()?;
    if !(1..=9999).contains(&local.year()) {
        return None;
    }
    let mut date = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        local.year(),
        local.month(),
        local.day(),
        local.hour(),
        local.minute(),
        local.second()
    );
    if let Some(offset) = time.utc_offset
        && offset.seconds() % 60 == 0
    {
        let minutes = offset.seconds() / 60;
        let sign = if minutes < 0 { '-' } else { '+' };
        date.push_str(&format!(
            "{sign}{:02}:{:02}",
            minutes.abs() / 60,
            minutes.abs() % 60
        ));
    }
    Some(date)
}

/// The XMP latitude and longitude of a position, each as degrees and
/// decimal minutes followed by its hemisphere: `48,51.396000N` and
/// `2,21.132000E`. A millionth of a minute is 2 mm.
pub fn xmp_coordinates(location: GeoPoint) -> (String, String) {
    let coordinate = |degrees: f64, positive: char, negative: char| {
        // Whole millionths of a minute, so that 59.9999996 minutes carry
        // into the degrees instead of reading "60.000000".
        let millionths = (degrees.abs() * 60e6).round() as u64;
        format!(
            "{},{}.{:06}{}",
            millionths / 60_000_000,
            millionths % 60_000_000 / 1_000_000,
            millionths % 1_000_000,
            if degrees < 0.0 { negative } else { positive }
        )
    };
    (
        coordinate(location.latitude, 'N', 'S'),
        coordinate(location.longitude, 'E', 'W'),
    )
}

/// The canonical folder holding `file` and the name of its sidecar there.
/// The folder must lie inside `root` once both have their symbolic links
/// resolved, and the file must be there.
fn sidecar_location(root: &Path, file: &RelativePath) -> Result<(PathBuf, OsString), SidecarError> {
    let root = fs::canonicalize(root)?;
    let path = file.resolve(&root);
    // A relative path is made of plain names: it has both.
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(SidecarError::Refused(Refusal::OutsideLibrary));
    };
    let folder = fs::canonicalize(parent)?;
    if !folder.starts_with(&root) {
        return Err(SidecarError::Refused(Refusal::OutsideLibrary));
    }
    // Not for a picture that is gone: its sidecar would describe nothing.
    fs::metadata(folder.join(name))?;
    let mut sidecar = name.to_owned();
    sidecar.push(".xmp");
    Ok((folder, sidecar))
}

/// Replaces or deletes the sidecar `name` in `folder` as `edit` says
/// from its text (`None` for a sidecar that does not exist yet).
fn update(
    folder: &Path,
    name: &OsStr,
    mut edit: impl FnMut(Option<&str>) -> Result<Edit, SidecarError>,
) -> Result<Written, SidecarError> {
    let path = folder.join(name);
    for _ in 0..2 {
        let before = Snapshot::read(&path)?;
        let current = before
            .as_ref()
            .map(|snapshot| std::str::from_utf8(&snapshot.bytes))
            .transpose()
            .map_err(|_| refused(Unsupported::NotXml))?;
        let text = match edit(current)? {
            Edit::Keep => return Ok(Written::Unchanged),
            Edit::Replace(text) => text,
            // Only a sidecar that exists, and is still as read.
            Edit::Delete if before.is_none() => return Ok(Written::Unchanged),
            Edit::Delete if Snapshot::read(&path)? != before => continue,
            Edit::Delete => {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    // Another program deleted it meanwhile.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(SidecarError::Io(error)),
                }
                File::open(folder)?.sync_all()?;
                return Ok(Written::Deleted);
            }
        };
        let (temporary, owner) = write_temporary(folder, name, text.as_bytes(), before.as_ref())?;
        if before.as_ref().is_some_and(|before| before.owner != owner) {
            return Err(SidecarError::Refused(Refusal::OtherOwner));
        }
        if Snapshot::read(&path)? != before {
            continue;
        }
        let created = before.is_none();
        let replaced = if created {
            temporary.persist_noclobber(&path)
        } else {
            temporary.persist(&path)
        };
        match replaced {
            Ok(()) => {}
            // A sidecar appeared since it was read.
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(SidecarError::Io(error.error)),
        }
        File::open(folder)?.sync_all()?;
        return Ok(if created {
            Written::Created
        } else {
            Written::Updated
        });
    }
    Err(SidecarError::ChangedMeanwhile)
}

fn refused(unsupported: Unsupported) -> SidecarError {
    SidecarError::Refused(Refusal::Unsupported(unsupported))
}

/// An existing sidecar as read: what tells whether it changed since.
#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    mode: u32,
    owner: u32,
    bytes: Vec<u8>,
}

impl Snapshot {
    /// The sidecar at `path`, `None` if there is none. A symbolic link is
    /// refused, not followed; a pipe is not waited on.
    fn read(path: &Path) -> Result<Option<Self>, SidecarError> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
                return Err(SidecarError::Refused(Refusal::NotRegularFile));
            }
            Err(error) => return Err(SidecarError::Io(error)),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(SidecarError::Refused(Refusal::NotRegularFile));
        }
        if metadata.nlink() > 1 {
            return Err(SidecarError::Refused(Refusal::HardLinked));
        }
        let mut bytes = Vec::new();
        file.take(MAX_DOCUMENT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(refused(Unsupported::NotXml));
        }
        Ok(Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            mode: metadata.mode(),
            owner: metadata.uid(),
            bytes,
        }))
    }
}

/// Writes `bytes` to the temporary file of the sidecar `name` in `folder`
/// and flushes it to disk. It gets the mode of the sidecar it replaces,
/// or the default one (`umask`) for a new one. Returns it, deleted when
/// dropped, and its owner. A temporary file left by a crash is replaced.
fn write_temporary(
    folder: &Path,
    name: &OsStr,
    bytes: &[u8],
    replacing: Option<&Snapshot>,
) -> Result<(TempPath, u32), SidecarError> {
    let mut temporary_name = OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(".glister-tmp");
    let path = folder.join(temporary_name);
    let create = || {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o666)
            .open(&path)
    };
    let mut file = match create() {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_file(&path)?;
            create()?
        }
        created => created?,
    };
    // The path is absolute: this cannot fail.
    let temporary = TempPath::try_from_path(&path)?;
    if let Some(replacing) = replacing {
        file.set_permissions(Permissions::from_mode(replacing.mode & 0o7777))?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    let owner = file.metadata()?.uid();
    Ok((temporary, owner))
}

#[cfg(test)]
mod tests;
