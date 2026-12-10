// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::os::unix::fs::symlink;

use glister_domain::{GeoPoint, LocalDateTime, UtcOffset};

use super::*;
use crate::fixtures::{DARKTABLE, DIGIKAM, LIGHTROOM};

/// Stands for a picture: the writer never reads it.
const PHOTO: &[u8] = b"\xFF\xD8\xFF\xE0 not really a picture \xFF\xD9";

/// 1990-06-15 12:00:00 on the wall clock, two hours east of UTC.
fn date() -> CaptureTime {
    CaptureTime {
        local: LocalDateTime::from_seconds(645_451_200),
        utc_offset: UtcOffset::from_seconds(7200),
    }
}

const DATE: &str = "1990-06-15T12:00:00+02:00";

/// The values holding [`date`] alone.
fn dated() -> Values {
    Values {
        captured: Some(date()),
        ..Values::default()
    }
}

/// A library folder holding `album/photo.jpg`.
struct Library {
    root: tempfile::TempDir,
    photo: RelativePath,
    /// The picture's inode and modification time, besides its bytes.
    photo_identity: (u64, i64, i64),
}

impl Library {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary folder");
        fs::create_dir(root.path().join("album")).expect("album");
        let photo = RelativePath::new("album/photo.jpg").expect("path");
        let path = photo.resolve(root.path());
        fs::write(&path, PHOTO).expect("photo");
        let metadata = fs::metadata(&path).expect("photo metadata");
        Self {
            root,
            photo,
            photo_identity: (metadata.ino(), metadata.mtime(), metadata.mtime_nsec()),
        }
    }

    fn folder(&self) -> PathBuf {
        self.root.path().join("album")
    }

    fn sidecar(&self) -> PathBuf {
        self.folder().join("photo.jpg.xmp")
    }

    /// Writes the date alone.
    fn write(&self) -> Result<Written, SidecarError> {
        self.write_values(&dated(), &Values::default())
    }

    /// Takes the date [`Library::write`] writes back out.
    fn remove(&self) -> Result<Written, SidecarError> {
        self.write_values(&Values::default(), &dated())
    }

    fn write_values(&self, wanted: &Values, written: &Values) -> Result<Written, SidecarError> {
        write_values(self.root.path(), &self.photo, wanted, written)
    }

    /// The picture is as it was, byte for byte and on disk, and no
    /// temporary file is left.
    fn assert_untouched(&self) {
        let path = self.photo.resolve(self.root.path());
        assert_eq!(fs::read(&path).expect("photo"), PHOTO);
        let metadata = fs::metadata(&path).expect("photo metadata");
        assert_eq!(
            (metadata.ino(), metadata.mtime(), metadata.mtime_nsec()),
            self.photo_identity
        );
        let mut names: Vec<_> = fs::read_dir(self.folder())
            .expect("list")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names.retain(|name| name.to_string_lossy().contains("glister-tmp"));
        assert_eq!(names, Vec::<OsString>::new());
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("sidecar")
}

/// The edit that sets `photoshop:DateCreated` in `text`.
fn set_date_created(text: &str) -> Result<Edit, SidecarError> {
    Ok(xmp_text::set_property(text, DATE_CREATED, DATE)?.map_or(Edit::Keep, Edit::Replace))
}

#[test]
fn a_sidecar_is_created_then_left_as_it_is() {
    let library = Library::new();

    assert_eq!(library.write().expect("written"), Written::Created);
    let created = read(&library.sidecar());
    assert!(created.contains(&format!("exif:DateTimeOriginal=\"{DATE}\"")));
    assert!(created.contains(&format!("photoshop:DateCreated=\"{DATE}\"")));
    library.assert_untouched();

    assert_eq!(library.write().expect("written"), Written::Unchanged);
    assert_eq!(read(&library.sidecar()), created);
    library.assert_untouched();
}

#[test]
fn darktable_and_digikam_sidecars_keep_everything_else() {
    for fixture in [DARKTABLE, DIGIKAM] {
        let library = Library::new();
        fs::write(library.sidecar(), fixture).expect("sidecar");
        fs::set_permissions(library.sidecar(), Permissions::from_mode(0o640)).expect("mode");

        assert_eq!(library.write().expect("written"), Written::Updated);

        let updated = read(&library.sidecar());
        let expected = [DATE_TIME_ORIGINAL, DATE_CREATED].into_iter().fold(
            fixture.to_owned(),
            |text, property| {
                xmp_text::set_property(&text, property, DATE)
                    .expect("editable")
                    .unwrap_or(text)
            },
        );
        assert_eq!(updated, expected);
        // Only the date values and the added property differ.
        assert!(updated.contains("darktable:operation=\"exposure\"") || fixture == DIGIKAM);
        assert!(updated.contains("<rdf:li>Places/Beach</rdf:li>") || fixture == DARKTABLE);
        let mode = fs::metadata(library.sidecar()).expect("sidecar").mode() & 0o7777;
        assert_eq!(mode, 0o640);
        library.assert_untouched();
    }
}

#[test]
fn a_malformed_sidecar_is_left_alone() {
    let library = Library::new();
    let malformed = &DIGIKAM[..DIGIKAM.len() / 2];
    fs::write(library.sidecar(), malformed).expect("sidecar");

    let result = library.write();

    assert!(
        matches!(
            result,
            Err(SidecarError::Refused(Refusal::Unsupported(
                Unsupported::NotXml
            )))
        ),
        "{result:?}"
    );
    assert_eq!(read(&library.sidecar()), malformed);
    library.assert_untouched();
}

#[test]
fn a_read_only_folder_is_reported_and_left_alone() {
    let library = Library::new();
    fs::set_permissions(library.folder(), Permissions::from_mode(0o555)).expect("read-only");

    let result = library.write();

    fs::set_permissions(library.folder(), Permissions::from_mode(0o755)).expect("writable");
    assert!(
        matches!(&result, Err(SidecarError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied),
        "{result:?}"
    );
    assert!(!library.sidecar().exists());
    library.assert_untouched();
}

#[test]
fn a_symbolic_link_is_never_followed() {
    let library = Library::new();
    let target = library.root.path().join("elsewhere.xmp");
    fs::write(&target, DIGIKAM).expect("target");
    symlink(&target, library.sidecar()).expect("link");

    let result = library.write();

    assert!(
        matches!(result, Err(SidecarError::Refused(Refusal::NotRegularFile))),
        "{result:?}"
    );
    assert_eq!(read(&target), DIGIKAM);
    assert!(
        fs::symlink_metadata(library.sidecar())
            .expect("link")
            .file_type()
            .is_symlink()
    );
    library.assert_untouched();
}

#[test]
fn a_folder_leading_outside_the_library_is_refused() {
    let library = Library::new();
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("photo.jpg"), PHOTO).expect("photo");
    symlink(outside.path(), library.root.path().join("linked")).expect("link");
    let photo = RelativePath::new("linked/photo.jpg").expect("path");

    let result = write_values(library.root.path(), &photo, &dated(), &Values::default());

    assert!(
        matches!(result, Err(SidecarError::Refused(Refusal::OutsideLibrary))),
        "{result:?}"
    );
    assert!(!outside.path().join("photo.jpg.xmp").exists());
}

#[test]
fn a_hard_linked_sidecar_is_refused() {
    let library = Library::new();
    fs::write(library.sidecar(), DIGIKAM).expect("sidecar");
    fs::hard_link(library.sidecar(), library.folder().join("other.xmp")).expect("link");

    let result = library.write();

    assert!(
        matches!(result, Err(SidecarError::Refused(Refusal::HardLinked))),
        "{result:?}"
    );
    assert_eq!(read(&library.sidecar()), DIGIKAM);
}

#[test]
fn a_missing_picture_gets_no_sidecar() {
    let library = Library::new();
    let gone = RelativePath::new("album/gone.jpg").expect("path");

    let result = write_values(library.root.path(), &gone, &dated(), &Values::default());

    assert!(
        matches!(&result, Err(SidecarError::Io(error)) if error.kind() == io::ErrorKind::NotFound),
        "{result:?}"
    );
    assert!(!library.folder().join("gone.jpg.xmp").exists());
}

#[test]
fn a_change_by_another_program_is_seen_and_the_edit_made_again() {
    let library = Library::new();
    fs::write(library.sidecar(), DIGIKAM).expect("sidecar");
    let changed = DIGIKAM.replace("xmp:Rating=\"3\"", "xmp:Rating=\"5\"");
    let mut calls = 0;

    // The other program writes once, while Glister edits the first time.
    let result = update(&library.folder(), OsStr::new("photo.jpg.xmp"), |current| {
        calls += 1;
        if calls == 1 {
            fs::write(library.sidecar(), &changed).expect("change");
        }
        set_date_created(current.expect("existing"))
    });

    assert_eq!(result.expect("written"), Written::Updated);
    assert_eq!(calls, 2);
    let updated = read(&library.sidecar());
    assert!(updated.contains("xmp:Rating=\"5\""));
    assert!(updated.contains(&format!("photoshop:DateCreated=\"{DATE}\"")));
    library.assert_untouched();
}

#[test]
fn a_sidecar_changing_during_every_edit_is_given_up() {
    let library = Library::new();
    fs::write(library.sidecar(), DIGIKAM).expect("sidecar");
    let mut calls = 0;

    let result = update(&library.folder(), OsStr::new("photo.jpg.xmp"), |current| {
        calls += 1;
        let changed = DIGIKAM.replace("xmp:Rating=\"3\"", &format!("xmp:Rating=\"{calls}\""));
        fs::write(library.sidecar(), &changed).expect("change");
        set_date_created(current.expect("existing"))
    });

    assert!(
        matches!(result, Err(SidecarError::ChangedMeanwhile)),
        "{result:?}"
    );
    assert_eq!(calls, 2);
    // The other program's last write stays.
    assert!(read(&library.sidecar()).contains("xmp:Rating=\"2\""));
    library.assert_untouched();
}

#[test]
fn a_sidecar_appearing_during_its_creation_is_not_overwritten() {
    let library = Library::new();
    let mut calls = 0;

    let result = update(&library.folder(), OsStr::new("photo.jpg.xmp"), |current| {
        calls += 1;
        if calls == 1 {
            assert_eq!(current, None);
            fs::write(library.sidecar(), DIGIKAM).expect("appears");
        }
        set_date_created(current.unwrap_or(xmp_text::NEW_SIDECAR))
    });

    assert_eq!(result.expect("written"), Written::Updated);
    let updated = read(&library.sidecar());
    assert!(updated.contains("<rdf:li>Places/Beach</rdf:li>"));
    assert!(updated.contains(&format!("photoshop:DateCreated=\"{DATE}\"")));
}

#[test]
fn a_temporary_file_left_by_a_crash_is_replaced() {
    let library = Library::new();
    let leftover = library.folder().join(".photo.jpg.xmp.glister-tmp");
    fs::write(&leftover, "half a sidecar").expect("leftover");

    assert_eq!(library.write().expect("written"), Written::Created);

    assert!(!leftover.exists());
    assert!(read(&library.sidecar()).contains(DATE));
    library.assert_untouched();
}

#[test]
fn dates_take_the_xmp_form() {
    let at = |offset: Option<i32>| {
        xmp_date(CaptureTime {
            local: LocalDateTime::from_seconds(645_451_205),
            utc_offset: offset.and_then(UtcOffset::from_seconds),
        })
    };
    assert_eq!(at(None).as_deref(), Some("1990-06-15T12:00:05"));
    assert_eq!(at(Some(0)).as_deref(), Some("1990-06-15T12:00:05+00:00"));
    assert_eq!(
        at(Some(-(3 * 3600 + 1800))).as_deref(),
        Some("1990-06-15T12:00:05-03:30")
    );
    assert_eq!(at(Some(20_745)).as_deref(), Some("1990-06-15T12:00:05"));
    // 0001-01-01 and 9999-12-31 23:59:59 are the ends of the range.
    let local = |seconds| CaptureTime {
        local: LocalDateTime::from_seconds(seconds),
        utc_offset: None,
    };
    assert_eq!(
        xmp_date(local(-62_135_596_800)).as_deref(),
        Some("0001-01-01T00:00:00")
    );
    assert_eq!(
        xmp_date(local(253_402_300_799)).as_deref(),
        Some("9999-12-31T23:59:59")
    );
    assert_eq!(xmp_date(local(253_402_300_800)), None);
}

#[test]
fn positions_take_the_xmp_form() {
    let at =
        |latitude, longitude| xmp_coordinates(GeoPoint::new(latitude, longitude).expect("place"));
    assert_eq!(
        at(48.8566, 2.3522),
        ("48,51.396000N".to_owned(), "2,21.132000E".to_owned())
    );
    assert_eq!(
        at(-33.87, -151.21),
        ("33,52.200000S".to_owned(), "151,12.600000W".to_owned())
    );
    assert_eq!(
        at(0.0, 180.0),
        ("0,0.000000N".to_owned(), "180,0.000000E".to_owned())
    );
    // Minutes that round to sixty carry into the degrees.
    assert_eq!(at(47.999_999_999, 0.0).0, "48,0.000000N");
}

#[test]
fn a_place_is_written_moved_and_taken_back_out() {
    let library = Library::new();
    let at = |latitude, longitude| Values {
        location: GeoPoint::new(latitude, longitude),
        ..Values::default()
    };
    let (paris, lyon) = (at(48.8566, 2.3522), at(45.75, 4.85));
    assert_eq!(
        library
            .write_values(&paris, &Values::default())
            .expect("written"),
        Written::Created
    );
    let text = read(&library.sidecar());
    assert!(
        text.contains("exif:GPSLatitude=\"48,51.396000N\""),
        "{text}"
    );
    assert!(
        text.contains("exif:GPSLongitude=\"2,21.132000E\""),
        "{text}"
    );
    assert_eq!(
        library.write_values(&paris, &paris).expect("written"),
        Written::Unchanged
    );

    assert_eq!(
        library.write_values(&lyon, &paris).expect("written"),
        Written::Updated
    );
    let text = read(&library.sidecar());
    assert!(
        text.contains("exif:GPSLatitude=\"45,45.000000N\""),
        "{text}"
    );
    assert!(!text.contains("48,51.396000N"), "{text}");

    // Undone: the sidecar held nothing else, and goes.
    assert_eq!(
        library
            .write_values(&Values::default(), &lyon)
            .expect("removed"),
        Written::Deleted
    );
    assert!(!library.sidecar().exists());
    library.assert_untouched();
}

#[test]
fn a_place_joins_another_programs_sidecar_and_leaves_it_as_it_was() {
    for fixture in [DARKTABLE, DIGIKAM] {
        let library = Library::new();
        fs::write(library.sidecar(), fixture).expect("sidecar");
        let paris = Values {
            location: GeoPoint::new(48.8566, 2.3522),
            ..Values::default()
        };
        assert_eq!(
            library
                .write_values(&paris, &Values::default())
                .expect("written"),
            Written::Updated
        );
        assert!(read(&library.sidecar()).contains("48,51.396000N"));

        assert_eq!(
            library
                .write_values(&Values::default(), &paris)
                .expect("removed"),
            Written::Updated
        );
        // A namespace declaration added for the place may stay; nothing
        // the other program wrote is lost.
        let removed = read(&library.sidecar());
        assert!(!removed.contains("GPSLatitude") && !removed.contains("GPSLongitude"));
        assert!(removed.contains("darktable:operation=\"exposure\"") || fixture == DIGIKAM);
        assert!(removed.contains("<rdf:li>Places/Beach</rdf:li>") || fixture == DARKTABLE);
        library.assert_untouched();
    }
}

#[test]
fn a_sidecar_glister_created_goes_once_its_date_is_removed() {
    let library = Library::new();
    assert_eq!(library.write().expect("written"), Written::Created);

    assert_eq!(library.remove().expect("removed"), Written::Deleted);

    assert!(!library.sidecar().exists());
    library.assert_untouched();
    // Nothing is left to remove.
    assert_eq!(library.remove().expect("removed"), Written::Unchanged);
    assert!(!library.sidecar().exists());
}

#[test]
fn removing_from_another_programs_sidecar_keeps_it_and_everything_else() {
    for fixture in [DARKTABLE, DIGIKAM] {
        let library = Library::new();
        fs::write(library.sidecar(), fixture).expect("sidecar");
        fs::set_permissions(library.sidecar(), Permissions::from_mode(0o640)).expect("mode");
        assert_eq!(library.write().expect("written"), Written::Updated);
        let written = read(&library.sidecar());

        assert_eq!(library.remove().expect("removed"), Written::Updated);

        let removed = read(&library.sidecar());
        let expected =
            [DATE_TIME_ORIGINAL, DATE_CREATED]
                .into_iter()
                .fold(written, |text, property| {
                    xmp_text::remove_property(&text, property, DATE)
                        .expect("editable")
                        .unwrap_or(text)
                });
        assert_eq!(removed, expected);
        assert!(!removed.contains(DATE));
        assert!(removed.contains("darktable:operation=\"exposure\"") || fixture == DIGIKAM);
        assert!(removed.contains("<rdf:li>Places/Beach</rdf:li>") || fixture == DARKTABLE);
        let mode = fs::metadata(library.sidecar()).expect("sidecar").mode() & 0o7777;
        assert_eq!(mode, 0o640);
        library.assert_untouched();
    }
}

#[test]
fn a_date_another_program_wrote_since_stays() {
    let library = Library::new();
    library.write().expect("written");
    // Another program changes one of the two dates.
    let changed = read(&library.sidecar()).replacen(DATE, "2001-01-01T00:00:00", 1);
    fs::write(library.sidecar(), &changed).expect("change");

    assert_eq!(library.remove().expect("removed"), Written::Updated);

    let removed = read(&library.sidecar());
    assert!(removed.contains("exif:DateTimeOriginal=\"2001-01-01T00:00:00\""));
    assert!(!removed.contains("photoshop:DateCreated"));
    library.assert_untouched();
}

#[test]
fn a_sidecar_with_only_other_dates_or_none_is_left_alone() {
    let library = Library::new();
    assert_eq!(library.remove().expect("nothing"), Written::Unchanged);
    assert!(!library.sidecar().exists());

    fs::write(library.sidecar(), DIGIKAM).expect("sidecar");
    assert_eq!(library.remove().expect("nothing"), Written::Unchanged);
    assert_eq!(read(&library.sidecar()), DIGIKAM);

    // An empty sidecar as Glister creates one, which Glister did not just
    // empty, is not Glister's to delete.
    fs::write(library.sidecar(), xmp_text::NEW_SIDECAR).expect("sidecar");
    assert_eq!(library.remove().expect("nothing"), Written::Unchanged);
    assert!(library.sidecar().exists());
    library.assert_untouched();
}

#[test]
fn removing_from_a_sidecar_glister_cannot_edit_safely_is_refused() {
    let library = Library::new();
    let malformed = &DIGIKAM[..DIGIKAM.len() / 2];
    fs::write(library.sidecar(), malformed).expect("sidecar");

    let result = library.remove();

    assert!(
        matches!(
            result,
            Err(SidecarError::Refused(Refusal::Unsupported(
                Unsupported::NotXml
            )))
        ),
        "{result:?}"
    );
    assert_eq!(read(&library.sidecar()), malformed);

    // A symbolic link or another name of the file is never touched.
    fs::remove_file(library.sidecar()).expect("remove");
    let target = library.root.path().join("elsewhere.xmp");
    library.write().expect("written");
    fs::rename(library.sidecar(), &target).expect("move");
    symlink(&target, library.sidecar()).expect("link");
    assert!(matches!(
        library.remove(),
        Err(SidecarError::Refused(Refusal::NotRegularFile))
    ));
    assert!(read(&target).contains(DATE));
    fs::remove_file(library.sidecar()).expect("unlink");
    fs::hard_link(&target, library.sidecar()).expect("hard link");
    assert!(matches!(
        library.remove(),
        Err(SidecarError::Refused(Refusal::HardLinked))
    ));
    assert!(read(&target).contains(DATE));
    library.assert_untouched();
}

#[test]
fn a_sidecar_changed_while_glister_deletes_it_is_read_again() {
    let library = Library::new();
    library.write().expect("written");
    let changed = read(&library.sidecar()).replace(
        "<rdf:Description rdf:about=\"\"",
        "<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"4\"",
    );
    let mut calls = 0;

    // Another program adds a rating while Glister empties the sidecar.
    let result = update(&library.folder(), OsStr::new("photo.jpg.xmp"), |current| {
        calls += 1;
        if calls == 1 {
            fs::write(library.sidecar(), &changed).expect("change");
            return Ok(Edit::Delete);
        }
        assert_eq!(current, Some(changed.as_str()));
        Ok(Edit::Keep)
    });

    assert_eq!(result.expect("kept"), Written::Unchanged);
    assert_eq!(calls, 2);
    assert_eq!(read(&library.sidecar()), changed);
    library.assert_untouched();
}

fn keywords(names: &[&str], paths: &[&str]) -> Keywords {
    let strings = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
    Keywords {
        names: strings(names),
        paths: strings(paths),
    }
}

impl Library {
    fn write_keywords(
        &self,
        wanted: &Keywords,
        added: &Keywords,
    ) -> Result<(Written, Keywords), SidecarError> {
        write_keywords(self.root.path(), &self.photo, wanted, added, |_| Ok(()))
    }
}

#[test]
fn merging_keeps_what_others_wrote_and_removes_only_what_glister_added() {
    let list = |values: &[&str]| keywords(values, &[]).names;
    let present = list(&["a", "b", "c", "d"]);
    let added = list(&["b", "d", "e"]);

    let (items, now_added) = merge(&present, &list(&["c", "d", "f", "f"]), &added);

    // `a` and `c` were another program's; `b` was Glister's and is no
    // longer wanted; `d` stays Glister's; `f` is new.
    assert_eq!(items, list(&["a", "c", "d", "f"]));
    assert_eq!(now_added, list(&["d", "f"]));
}

#[test]
fn keywords_create_a_sidecar_and_their_undoing_deletes_it() {
    let library = Library::new();
    let wanted = keywords(&["Paris"], &["Places|Paris"]);

    let (written, added) = library
        .write_keywords(&wanted, &Keywords::default())
        .expect("written");

    assert_eq!(written, Written::Created);
    assert_eq!(added, wanted);
    let created = read(&library.sidecar());
    assert!(created.contains("<rdf:li>Places|Paris</rdf:li>"));
    assert_eq!(
        library.write_keywords(&wanted, &added).expect("written"),
        (Written::Unchanged, wanted.clone())
    );
    library.assert_untouched();

    let (written, added) = library
        .write_keywords(&Keywords::default(), &added)
        .expect("removed");

    assert_eq!((written, added), (Written::Deleted, Keywords::default()));
    assert!(!library.sidecar().exists());
    library.assert_untouched();
}

#[test]
fn no_keywords_create_no_sidecar() {
    let library = Library::new();

    let result = library.write_keywords(&Keywords::default(), &keywords(&["gone"], &[]));

    assert_eq!(
        result.expect("nothing to do"),
        (Written::Unchanged, Keywords::default())
    );
    assert!(!library.sidecar().exists());
}

#[test]
fn keywords_and_a_date_share_a_sidecar_until_both_are_gone() {
    let library = Library::new();
    let wanted = keywords(&["Paris"], &["Places|Paris"]);
    library.write().expect("date written");
    let (_, added) = library
        .write_keywords(&wanted, &Keywords::default())
        .expect("keywords written");

    assert_eq!(
        library
            .write_keywords(&Keywords::default(), &added)
            .expect("removed")
            .0,
        Written::Updated
    );
    assert_eq!(library.remove().expect("removed"), Written::Deleted);
    library.assert_untouched();
}

#[test]
fn another_programs_keywords_stay_and_its_sidecar_comes_back_byte_for_byte() {
    for fixture in [DARKTABLE, DIGIKAM] {
        let library = Library::new();
        fs::write(library.sidecar(), fixture).expect("sidecar");
        // digiKam wrote `Beach` already: Glister wants it too, but did
        // not add it.
        let wanted = keywords(&["Beach", "Paris"], &["Places|Paris"]);

        let (written, added) = library
            .write_keywords(&wanted, &Keywords::default())
            .expect("written");

        assert_eq!(written, Written::Updated);
        let updated = read(&library.sidecar());
        assert!(updated.contains("<rdf:li>Paris</rdf:li>"));
        assert!(updated.contains("<rdf:li>Places|Paris</rdf:li>"));
        if fixture == DIGIKAM {
            assert_eq!(added, keywords(&["Paris"], &["Places|Paris"]));
            assert!(updated.contains("<rdf:li>Places|Beach</rdf:li>"));
        } else {
            assert_eq!(added, wanted);
        }

        let (written, added) = library
            .write_keywords(&Keywords::default(), &added)
            .expect("removed");

        assert_eq!((written, added), (Written::Updated, Keywords::default()));
        assert_eq!(read(&library.sidecar()), fixture);
        library.assert_untouched();
    }
}

#[test]
fn a_keyword_another_program_added_meanwhile_stays() {
    let library = Library::new();
    let (_, added) = library
        .write_keywords(&keywords(&["Paris"], &[]), &Keywords::default())
        .expect("written");
    let edited = read(&library.sidecar()).replace(
        "<rdf:li>Paris</rdf:li>",
        "<rdf:li>Paris</rdf:li><rdf:li>Lyon</rdf:li>",
    );
    fs::write(library.sidecar(), &edited).expect("edited");

    library
        .write_keywords(&Keywords::default(), &added)
        .expect("removed");

    let text = read(&library.sidecar());
    assert!(text.contains("<rdf:li>Lyon</rdf:li>"));
    assert!(!text.contains("Paris"));
    library.assert_untouched();
}

#[test]
fn keywords_in_a_form_glister_cannot_edit_are_refused() {
    let library = Library::new();
    let seq = DIGIKAM.replace(
        "<rdf:Bag>\n     <rdf:li>Beach",
        "<rdf:Seq>\n     <rdf:li>Beach",
    );
    let seq = seq.replacen(
        "</rdf:Bag>\n   </dc:subject>",
        "</rdf:Seq>\n   </dc:subject>",
        1,
    );
    fs::write(library.sidecar(), &seq).expect("sidecar");

    let result = library.write_keywords(&keywords(&["Paris"], &[]), &Keywords::default());

    assert!(
        matches!(
            result,
            Err(SidecarError::Refused(Refusal::Unsupported(
                Unsupported::PropertyForm
            )))
        ),
        "{result:?}"
    );
    assert_eq!(read(&library.sidecar()), seq);
    library.assert_untouched();
}

#[test]
fn keywords_are_claimed_before_the_sidecar_changes_and_a_failed_claim_writes_nothing() {
    let library = Library::new();
    fs::write(library.sidecar(), DIGIKAM).expect("sidecar");
    let wanted = keywords(&["Beach", "Paris"], &[]);
    let mut claimed = Vec::new();

    let result = write_keywords(
        library.root.path(),
        &library.photo,
        &wanted,
        &Keywords::default(),
        |keywords| {
            // Called while the sidecar is still as it was.
            assert_eq!(read(&library.sidecar()), DIGIKAM);
            claimed.push(keywords.clone());
            Ok(())
        },
    );

    // digiKam's "Beach" was there already: only "Paris" is Glister's.
    let paris = keywords(&["Paris"], &[]);
    assert_eq!(result.expect("written"), (Written::Updated, paris.clone()));
    assert_eq!(claimed, vec![paris.clone()]);

    let written = read(&library.sidecar());
    let result = write_keywords(
        library.root.path(),
        &library.photo,
        &Keywords::default(),
        &paris,
        |_| Err(io::Error::other("database unavailable")),
    );

    assert!(matches!(result, Err(SidecarError::Io(_))), "{result:?}");
    assert_eq!(read(&library.sidecar()), written);
    library.assert_untouched();
}

/// The values holding [`date`], a title and a comment.
fn described(title: &str, comment: &str) -> Values {
    Values {
        captured: Some(date()),
        title: Some(title.to_owned()),
        description: Some(comment.to_owned()),
        ..Values::default()
    }
}

#[test]
fn a_title_and_a_comment_are_written_changed_and_removed_beside_the_date() {
    let library = Library::new();
    let first = described("Harbour", "Boats at dusk");

    assert_eq!(
        library
            .write_values(&first, &Values::default())
            .expect("written"),
        Written::Created
    );
    let created = read(&library.sidecar());
    assert_eq!(
        created,
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
             <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
             <rdf:Description rdf:about=\"\"\n    \
             xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n    \
             xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n    \
             exif:DateTimeOriginal=\"{DATE}\"\n    \
             photoshop:DateCreated=\"{DATE}\">\n   \
             <dc:title xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <rdf:Alt>\n     \
             <rdf:li xml:lang=\"x-default\">Harbour</rdf:li>\n    </rdf:Alt>\n   </dc:title>\n   \
             <dc:description xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <rdf:Alt>\n     \
             <rdf:li xml:lang=\"x-default\">Boats at dusk</rdf:li>\n    </rdf:Alt>\n   \
             </dc:description>\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n"
        )
    );
    assert_eq!(
        library.write_values(&first, &first).expect("unchanged"),
        Written::Unchanged
    );

    // Changed: only its text.
    let second = described("Port", "Boats at dusk");
    assert_eq!(
        library.write_values(&second, &first).expect("changed"),
        Written::Updated
    );
    assert_eq!(
        read(&library.sidecar()),
        created.replace(">Harbour<", ">Port<")
    );

    // Removed, one after the other: the others stay.
    let untitled = Values {
        title: None,
        ..second.clone()
    };
    library.write_values(&untitled, &second).expect("removed");
    let text = read(&library.sidecar());
    assert!(!text.contains("dc:title"), "{text}");
    assert!(
        text.contains("Boats at dusk") && text.contains(DATE),
        "{text}"
    );
    let undescribed = Values {
        description: None,
        ..untitled.clone()
    };
    library
        .write_values(&undescribed, &untitled)
        .expect("removed");
    assert_eq!(
        library
            .write_values(&Values::default(), &undescribed)
            .expect("removed"),
        Written::Deleted
    );
    assert!(!library.sidecar().exists());
    library.assert_untouched();
}

#[test]
fn nothing_to_write_creates_no_sidecar() {
    let library = Library::new();

    let written = library.write_values(&Values::default(), &described("Harbour", "Boats"));

    assert_eq!(written.expect("nothing"), Written::Unchanged);
    assert!(!library.sidecar().exists());
}

#[test]
fn other_programs_sidecars_keep_every_byte_outside_the_title_and_comment() {
    // Lightroom's own title is replaced, then goes with Glister's.
    let lightroom_untitled = LIGHTROOM.replace(
        "\n   <dc:title>\n    <rdf:Alt>\n     <rdf:li xml:lang=\"x-default\">Harbour</rdf:li>\
         \n    </rdf:Alt>\n   </dc:title>",
        "",
    );
    for (fixture, emptied) in [
        (DARKTABLE, DARKTABLE.to_owned()),
        (DIGIKAM, DIGIKAM.to_owned()),
        (LIGHTROOM, lightroom_untitled),
    ] {
        let library = Library::new();
        fs::write(library.sidecar(), fixture).expect("sidecar");
        fs::set_permissions(library.sidecar(), Permissions::from_mode(0o640)).expect("mode");
        let titled = Values {
            title: Some("Port".to_owned()),
            ..Values::default()
        };

        assert_eq!(
            library
                .write_values(&titled, &Values::default())
                .expect("titled"),
            Written::Updated
        );
        let title = read(&library.sidecar());
        if fixture == LIGHTROOM {
            assert_eq!(title, LIGHTROOM.replace(">Harbour<", ">Port<"));
        }
        let both = Values {
            description: Some("Boats".to_owned()),
            ..titled.clone()
        };
        library.write_values(&both, &titled).expect("described");
        // The comment comes back out byte for byte...
        library.write_values(&titled, &both).expect("undescribed");
        assert_eq!(read(&library.sidecar()), title);
        // ...and so does the title.
        assert_eq!(
            library
                .write_values(&Values::default(), &titled)
                .expect("untitled"),
            Written::Updated
        );
        assert_eq!(read(&library.sidecar()), emptied);
        let mode = fs::metadata(library.sidecar()).expect("sidecar").mode() & 0o7777;
        assert_eq!(mode, 0o640);
        library.assert_untouched();
    }
}

#[test]
fn a_title_another_program_wrote_since_stays() {
    let library = Library::new();
    let titled = described("Harbour", "Boats");
    library
        .write_values(&titled, &Values::default())
        .expect("written");
    let changed = read(&library.sidecar()).replace(">Harbour<", ">Quay<");
    fs::write(library.sidecar(), &changed).expect("change");

    library
        .write_values(&dated(), &titled)
        .expect("comment removed");

    let text = read(&library.sidecar());
    assert!(text.contains(">Quay<"), "{text}");
    assert!(!text.contains("Boats"), "{text}");
    library.assert_untouched();
}

#[test]
fn a_title_in_several_languages_is_refused_and_nothing_written() {
    let library = Library::new();
    let languages = DIGIKAM.replace(
        "   <digiKam:TagsList>",
        "   <dc:title>\n    <rdf:Alt>\n     <rdf:li xml:lang=\"x-default\">Plage</rdf:li>\n     \
         <rdf:li xml:lang=\"fr-FR\">Plage</rdf:li>\n    </rdf:Alt>\n   </dc:title>\n   <digiKam:TagsList>",
    );
    fs::write(library.sidecar(), &languages).expect("sidecar");

    let result = library.write_values(&described("Beach", "Sand"), &Values::default());

    assert!(
        matches!(
            result,
            Err(SidecarError::Refused(Refusal::Unsupported(
                Unsupported::PropertyForm
            )))
        ),
        "{result:?}"
    );
    assert_eq!(read(&library.sidecar()), languages);
    library.assert_untouched();
}

#[test]
fn a_sidecar_changed_during_a_title_edit_is_read_again() {
    let library = Library::new();
    fs::write(library.sidecar(), LIGHTROOM).expect("sidecar");
    let changed = LIGHTROOM.replace("xmp:Rating=\"2\"", "xmp:Rating=\"5\"");
    let mut calls = 0;

    // The other program writes once, while Glister edits the first time.
    let result = update(&library.folder(), OsStr::new("photo.jpg.xmp"), |current| {
        calls += 1;
        if calls == 1 {
            fs::write(library.sidecar(), &changed).expect("change");
        }
        let edited = xmp_text::set_alt_default(current.expect("existing"), TITLE, Some("Port"))?;
        Ok(edited.map_or(Edit::Keep, Edit::Replace))
    });

    assert_eq!(result.expect("written"), Written::Updated);
    assert_eq!(calls, 2);
    assert_eq!(
        read(&library.sidecar()),
        changed.replace(">Harbour<", ">Port<")
    );
    library.assert_untouched();
}

#[test]
fn a_rotation_is_written_as_the_tiff_orientation_and_taken_back_out() {
    let turned = |orientation| Values {
        orientation: Some(orientation),
        ..Values::default()
    };
    let library = Library::new();
    let right = turned(Orientation::Rotate90);
    assert_eq!(
        library
            .write_values(&right, &Values::default())
            .expect("written"),
        Written::Created
    );
    assert!(read(&library.sidecar()).contains("tiff:Orientation=\"6\""));

    // Turned again: the value is replaced, not given twice.
    let upside_down = turned(Orientation::Rotate180);
    assert_eq!(
        library.write_values(&upside_down, &right).expect("written"),
        Written::Updated
    );
    let text = read(&library.sidecar());
    assert!(text.contains("tiff:Orientation=\"3\""));
    assert_eq!(text.matches("tiff:Orientation").count(), 1);

    // Undone: the sidecar held nothing else.
    assert_eq!(
        library
            .write_values(&Values::default(), &upside_down)
            .expect("removed"),
        Written::Deleted
    );
    assert!(!library.sidecar().exists());
    library.assert_untouched();

    // In another program's sidecar, everything else stays.
    fs::write(library.sidecar(), DARKTABLE).expect("sidecar");
    assert_eq!(
        library
            .write_values(&right, &Values::default())
            .expect("written"),
        Written::Updated
    );
    assert_eq!(
        library
            .write_values(&Values::default(), &right)
            .expect("removed"),
        Written::Updated
    );
    let text = read(&library.sidecar());
    assert!(!text.contains("tiff:Orientation"));
    assert!(text.contains("darktable:operation=\"exposure\""));
}

/// The values holding these edits of a 400 × 300 photo.
fn edited(edits: &Edits) -> Values {
    Values {
        edits: Some(PhotoEdits {
            transformations: edits.to_text(),
            stored: PixelSize::new(400, 300),
        }),
        ..Values::default()
    }
}

#[test]
fn a_photos_edits_are_written_exactly_and_a_plain_crop_as_camera_raws() {
    let library = Library::new();
    let cropped = Edits {
        crop: Some(glister_edits::CropBox::new(100, 30, 299, 269)),
        ..Edits::default()
    };
    assert_eq!(
        library
            .write_values(&edited(&cropped), &Values::default())
            .expect("written"),
        Written::Created
    );
    let text = read(&library.sidecar());
    for property in [
        "xmlns:glister=\"https://open-glister.github.io/glister/ns/edits/2.0/\"",
        "glister:Crop=\"100 30 299 269\"",
        "xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"",
        "crs:HasCrop=\"True\"",
        "crs:CropLeft=\"0.250000\"",
        "crs:CropTop=\"0.100000\"",
        "crs:CropRight=\"0.750000\"",
        "crs:CropBottom=\"0.900000\"",
        "crs:CropAngle=\"0\"",
    ] {
        assert!(text.contains(property), "{property} in {text}");
    }
    assert!(!text.contains("glister:Straighten"));

    // Straightened, the crop is Glister's alone: Camera Raw's goes.
    let straightened = Edits {
        straighten_degrees: Some(-2.5),
        red_eyes: vec![glister_edits::RedEye {
            center_x: 120,
            center_y: 80,
            radius: 9,
        }],
        adjustments: Some(glister_edits::Adjustments {
            exposure: 0.5,
            black_point: 12,
            ..glister_edits::Adjustments::default()
        }),
        ..cropped.clone()
    };
    assert_eq!(
        library
            .write_values(&edited(&straightened), &edited(&cropped))
            .expect("written"),
        Written::Updated
    );
    let text = read(&library.sidecar());
    for property in [
        "glister:Straighten=\"-2.5\"",
        "glister:Crop=\"100 30 299 269\"",
        "glister:RedEyes=\"120,80,9\"",
        "glister:BlackPoint=\"12\"",
        "glister:WhitePoint=\"255\"",
        "glister:Exposure=\"0.5\"",
        "glister:Saturation=\"0\"",
    ] {
        assert!(text.contains(property), "{property} in {text}");
    }
    assert!(!text.contains("crs:Crop"));
    assert!(!text.contains("crs:HasCrop"));

    // Undone, beside a rotation: once both are gone, so is the sidecar.
    let turned = Values {
        orientation: Some(Orientation::Rotate90),
        ..edited(&straightened)
    };
    assert_eq!(
        library
            .write_values(&turned, &edited(&straightened))
            .expect("written"),
        Written::Updated
    );
    let unturned = Values {
        orientation: Some(Orientation::Rotate90),
        ..Values::default()
    };
    assert_eq!(
        library.write_values(&unturned, &turned).expect("removed"),
        Written::Updated
    );
    assert!(!read(&library.sidecar()).contains("glister:"));
    assert_eq!(
        library
            .write_values(&Values::default(), &unturned)
            .expect("removed"),
        Written::Deleted
    );
    library.assert_untouched();
}

#[test]
fn edits_another_program_changed_since_stay_and_nothing_to_state_writes_nothing() {
    let library = Library::new();
    let cropped = Edits {
        crop: Some(glister_edits::CropBox::new(0, 0, 199, 149)),
        ..Edits::default()
    };
    fs::write(library.sidecar(), DARKTABLE).expect("sidecar");
    library
        .write_values(&edited(&cropped), &Values::default())
        .expect("written");
    // Another program changed Camera Raw's crop.
    let changed =
        read(&library.sidecar()).replace("crs:CropRight=\"0.500000\"", "crs:CropRight=\"0.6\"");
    fs::write(library.sidecar(), &changed).expect("sidecar");

    assert_eq!(
        library
            .write_values(&Values::default(), &edited(&cropped))
            .expect("removed"),
        Written::Updated
    );
    let text = read(&library.sidecar());
    // Its crop is now that program's, whole.
    assert!(text.contains("crs:CropRight=\"0.6\""));
    assert!(text.contains("crs:CropLeft=\"0.000000\""));
    assert!(text.contains("crs:HasCrop=\"True\""));
    assert!(!text.contains("glister:Crop"));
    assert!(text.contains("darktable:operation=\"exposure\""));

    // Edits that change nothing state nothing: no sidecar for them.
    fs::remove_file(library.sidecar()).expect("removed");
    let level = Edits {
        straighten_degrees: Some(0.0),
        adjustments: Some(glister_edits::Adjustments::default()),
        ..Edits::default()
    };
    assert_eq!(
        library
            .write_values(&edited(&level), &Values::default())
            .expect("nothing"),
        Written::Unchanged
    );
    assert!(!library.sidecar().exists());
}

#[test]
fn another_programs_camera_raw_crop_stays() {
    let library = Library::new();
    let foreign = concat!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
        " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
        "  <rdf:Description rdf:about=\"\"\n",
        "    xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"\n",
        "    crs:HasCrop=\"True\"\n",
        "    crs:CropLeft=\"0.1\"/>\n",
        " </rdf:RDF>\n",
        "</x:xmpmeta>\n",
    );
    fs::write(library.sidecar(), foreign).expect("sidecar");
    let cropped = Edits {
        crop: Some(glister_edits::CropBox::new(100, 30, 299, 269)),
        ..Edits::default()
    };
    library
        .write_values(&edited(&cropped), &Values::default())
        .expect("written");
    let text = read(&library.sidecar());
    assert!(text.contains("glister:Crop=\"100 30 299 269\""), "{text}");
    assert!(text.contains("crs:CropLeft=\"0.1\""), "{text}");
    assert!(!text.contains("crs:CropTop"), "{text}");

    library
        .write_values(&Values::default(), &edited(&cropped))
        .expect("removed");
    assert_eq!(
        read(&library.sidecar()).replace(
            "\n    xmlns:glister=\"https://open-glister.github.io/glister/ns/edits/2.0/\"",
            ""
        ),
        foreign
    );
}
