// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the People view reads: people and unnamed groups with a cover
//! face each, a person's photos, the faces of a person, a group or a
//! photo; and the user's changes to people themselves (rename, hide).
//!
//! Every list is one query, whatever its length. Faces of photos in the
//! Trash are left out; faces the user said are not faces are left out
//! everywhere.

use glister_domain::{MediaItemId, RelativePath};
use glister_faces::geometry::Rect;
use glister_faces::people::{ClusterId, FaceId, PersonId, Status};
use rusqlite::{Row, params};

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, path_from_db},
};

/// A face, and the photo it was found in.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceInPhoto {
    pub face: FaceId,
    pub item: MediaItemId,
    pub path: RelativePath,
    /// Fractions of the picture as displayed.
    pub bounds: Rect,
}

/// A person, as the People view lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonSummary {
    pub id: PersonId,
    pub name: String,
    pub hidden: bool,
    /// Photos outside the Trash showing them.
    pub photos: u64,
    /// The face that stands for them: the main face the user chose
    /// ([`LibraryStore::set_main_face`]), else one the user named, then the
    /// largest frontal one. `None` while every face of theirs is in the
    /// Trash.
    pub cover: Option<FaceInPhoto>,
    /// Whether `cover` is the main face the user chose.
    pub cover_chosen: bool,
}

/// An unnamed group (machine cluster), as the People view lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupSummary {
    pub cluster: ClusterId,
    pub faces: u64,
    pub cover: FaceInPhoto,
    /// "Is this X?": the person the group resembles, if any.
    pub suggestion: Option<PersonId>,
}

/// One face with what is known of it, for the corrections.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceDetails {
    pub face: FaceInPhoto,
    pub status: Status,
    /// The person shown for it, and whether the user named it.
    pub person: Option<(PersonId, bool)>,
    pub cluster: Option<ClusterId>,
}

/// Ranks the faces of one person or group, best cover first: named by the
/// user, then the largest frontal face, as the detector measured it.
/// Faces without an analysis (a box just drawn) come last.
const COVER_ORDER: &str = "assigned_by = 1 DESC, \
     COALESCE(frontality, 0) * MIN(COALESCE(size, 0), 256) DESC, faces.id";

/// The columns [`face_in_photo`] reads. `media_items` has a width and a
/// height too, hence the table names.
const FACE_COLUMNS: &str = "faces.id, faces.item_id, media_items.relative_path, \
     faces.x, faces.y, faces.width, faces.height";

fn face_in_photo(row: &Row<'_>, first: usize) -> rusqlite::Result<FaceInPhoto> {
    let real = |index: usize| -> rusqlite::Result<f32> { Ok(row.get::<_, f64>(index)? as f32) };
    Ok(FaceInPhoto {
        face: u64_at(row, first)?,
        item: id_from_db(row, first + 1, MediaItemId::new)?,
        path: path_from_db(row, first + 2)?,
        bounds: Rect {
            x: real(first + 3)?,
            y: real(first + 4)?,
            width: real(first + 5)?,
            height: real(first + 6)?,
        },
    })
}

fn u64_at(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

fn face_details(row: &Row<'_>) -> rusqlite::Result<FaceDetails> {
    let status = match row.get::<_, i64>(7)? {
        0 => Status::Face,
        1 => Status::NotAFace,
        2 => Status::Ignored,
        value => return Err(rusqlite::Error::IntegralValueOutOfRange(7, value)),
    };
    let person = match row.get::<_, Option<i64>>(8)? {
        Some(person) => Some((
            u64::try_from(person)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(8, person))?,
            row.get::<_, i64>(9)? == 1,
        )),
        None => None,
    };
    Ok(FaceDetails {
        face: face_in_photo(row, 0)?,
        status,
        // As `StoredFace::person`: an inactive face shows nobody.
        person: person.filter(|_| status == Status::Face),
        cluster: row.get::<_, Option<i64>>(10)?.map(|cluster| cluster as u64),
    })
}

impl LibraryStore {
    /// Every person, the most photographed first.
    pub fn people(&self) -> StoreResult<Vec<PersonSummary>> {
        let mut statement = self.connection.prepare_cached(&format!(
            "WITH shown AS ( \
                 SELECT {FACE_COLUMNS}, faces.person_id, \
                        faces.id IS persons.main_face_id AS chosen, \
                        ROW_NUMBER() OVER (PARTITION BY faces.person_id \
                            ORDER BY faces.id IS persons.main_face_id DESC, {COVER_ORDER}) \
                            AS rank \
                 FROM faces JOIN media_items ON media_items.id = faces.item_id \
                     JOIN persons ON persons.id = faces.person_id \
                 WHERE status = 0 \
                   AND trashed_at_unix IS NULL), \
             counts AS ( \
                 SELECT person_id, COUNT(DISTINCT item_id) AS photos FROM shown \
                 GROUP BY person_id) \
             SELECT persons.id, persons.name, persons.hidden, COALESCE(counts.photos, 0), \
                    cover.id, cover.item_id, cover.relative_path, cover.x, cover.y, \
                    cover.width, cover.height, COALESCE(cover.chosen, 0) \
             FROM persons \
             LEFT JOIN counts ON counts.person_id = persons.id \
             LEFT JOIN shown AS cover ON cover.person_id = persons.id AND cover.rank = 1 \
             ORDER BY 4 DESC, persons.name, persons.id"
        ))?;
        let people = statement
            .query_map([], |row| {
                let cover = match row.get::<_, Option<i64>>(4)? {
                    Some(_) => Some(face_in_photo(row, 4)?),
                    None => None,
                };
                Ok(PersonSummary {
                    id: u64_at(row, 0)?,
                    name: row.get(1)?,
                    hidden: row.get(2)?,
                    photos: u64_at(row, 3)?,
                    cover,
                    cover_chosen: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(people)
    }

    /// The unnamed groups, the largest first. A face named since the last
    /// recompute has left its group already.
    pub fn unnamed_groups(&self) -> StoreResult<Vec<GroupSummary>> {
        let mut statement = self.connection.prepare_cached(&format!(
            "WITH members AS ( \
                 SELECT {FACE_COLUMNS}, cluster_id, \
                        ROW_NUMBER() OVER (PARTITION BY cluster_id ORDER BY {COVER_ORDER}) \
                            AS rank, \
                        COUNT(*) OVER (PARTITION BY cluster_id) AS size \
                 FROM faces JOIN media_items ON media_items.id = faces.item_id \
                 WHERE cluster_id IS NOT NULL AND faces.person_id IS NULL AND status = 0 \
                   AND trashed_at_unix IS NULL) \
             SELECT members.*, face_suggestions.person_id \
             FROM members LEFT JOIN face_suggestions USING (cluster_id) \
             WHERE rank = 1 \
             ORDER BY size DESC, cluster_id"
        ))?;
        let groups = statement
            .query_map([], |row| {
                Ok(GroupSummary {
                    cover: face_in_photo(row, 0)?,
                    cluster: u64_at(row, 7)?,
                    faces: u64_at(row, 9)?,
                    suggestion: row
                        .get::<_, Option<i64>>(10)?
                        .map(|person| person as PersonId),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(groups)
    }

    /// The photos outside the Trash showing `person`.
    pub fn person_items(&self, person: PersonId) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT DISTINCT item_id FROM faces JOIN media_items ON media_items.id = item_id \
             WHERE person_id = ?1 AND status = 0 AND trashed_at_unix IS NULL",
        )?;
        let items = statement
            .query_map([person as i64], |row| id_from_db(row, 0, MediaItemId::new))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// The faces shown as `person`, newest photo first.
    pub fn person_faces(&self, person: PersonId) -> StoreResult<Vec<FaceDetails>> {
        self.face_details("faces.person_id = ?1 AND status = 0", person)
    }

    /// The faces of the unnamed group `cluster`, newest photo first.
    pub fn group_faces(&self, cluster: ClusterId) -> StoreResult<Vec<FaceDetails>> {
        self.face_details(
            "cluster_id = ?1 AND faces.person_id IS NULL AND status = 0",
            cluster,
        )
    }

    /// The faces of the photo `item`, those the user ignored included, left
    /// to right.
    pub fn item_faces(&self, item: MediaItemId) -> StoreResult<Vec<FaceDetails>> {
        self.face_details("faces.item_id = ?1 AND status <> 1", item.get() as u64)
    }

    fn face_details(&self, filter: &str, key: u64) -> StoreResult<Vec<FaceDetails>> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {FACE_COLUMNS}, status, faces.person_id, assigned_by, cluster_id \
             FROM faces JOIN media_items ON media_items.id = faces.item_id \
             WHERE {filter} AND trashed_at_unix IS NULL \
             ORDER BY COALESCE(captured_local, imported_at_unix) DESC, faces.item_id DESC, faces.x"
        ))?;
        let faces = statement
            .query_map([key as i64], face_details)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(faces)
    }

    pub fn rename_person(&mut self, person: PersonId, name: &str) -> StoreResult<()> {
        let changed = self.connection.execute(
            "UPDATE persons SET name = ?2 WHERE id = ?1",
            params![person as i64, name],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownPerson(person));
        }
        Ok(())
    }

    /// Hides or shows `person`. Hidden, they are left out of the People
    /// view's main list; their faces still join them.
    pub fn set_person_hidden(&mut self, person: PersonId, hidden: bool) -> StoreResult<()> {
        let changed = self.connection.execute(
            "UPDATE persons SET hidden = ?2 WHERE id = ?1",
            params![person as i64, hidden],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownPerson(person));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
