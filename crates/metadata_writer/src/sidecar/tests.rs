// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::os::unix::fs::symlink;

use glister_domain::{LocalDateTime, UtcOffset};

use super::*;
use crate::fixtures::{DARKTABLE, DIGIKAM};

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

    fn write(&self) -> Result<Written, SidecarError> {
        write_capture_time(self.root.path(), &self.photo, date())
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

    let result = write_capture_time(library.root.path(), &photo, date());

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

    let result = write_capture_time(library.root.path(), &gone, date());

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
        xmp_text::set_property(current.expect("existing"), DATE_CREATED, DATE)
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
        xmp_text::set_property(current.expect("existing"), DATE_CREATED, DATE)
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
        xmp_text::set_property(current.unwrap_or(xmp_text::NEW_SIDECAR), DATE_CREATED, DATE)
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
