// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! People: the faces, persons and corrections of [`FaceSet`], and the face
//! scanner's state.
//!
//! Each change loads the face set, changes it in memory and writes back
//! what changed, in one transaction. Two kinds of change exist, as in
//! [`glister_faces::people`]:
//!
//! - **Machine passes** ([`LibraryStore::record_face_scans`],
//!   [`LibraryStore::record_face_embeddings`],
//!   [`LibraryStore::recompute_faces`]) rescan photos and recompute
//!   assignments and clusters. They are refused, and nothing is written,
//!   if they changed any user fact ([`FaceSet::user_facts`]).
//! - **User passes** ([`LibraryStore::apply_face_corrections`],
//!   [`LibraryStore::draw_face`], [`LibraryStore::set_main_face`]) write
//!   what the user said.
//!
//! The recompute grows as n² (0.7 s at 10,000 faces), so it never holds the
//! write lock (issue #56): it computes from a snapshot, then writes only if
//! the faces are still as it read them. Otherwise it writes nothing, and
//! the change that came in between is followed by a recompute of its own.
//! A correction waits at most for another pass's short write.
//!
//! Loading reads the faces once per pass, never once per photo; a rescan
//! then touches only its photo's faces.

use std::collections::BTreeMap;

use glister_domain::{MediaItemId, RelativePath};
use glister_faces::Face;
use glister_faces::embed::Embedding;
use glister_faces::geometry::{Point, Rect};
use glister_faces::people::{
    Analysis, AssignedBy, Assignment, Correction, FaceId, FaceSet, Origin, PersonId, Status,
    StoredFace, Suggestion, Thresholds,
};
use glister_faces::quality::Quality;
use rusqlite::{OptionalExtension, Row, Transaction, params, types::Type};

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, path_from_db},
};

/// Recomputes tried after a scanner batch while changes overtake them.
const PASS_RECOMPUTES: usize = 3;

/// A photo the active embedder has not scanned yet.
#[derive(Clone, Debug, PartialEq)]
pub struct UnscannedPhoto {
    pub id: MediaItemId,
    pub path: RelativePath,
}

/// A face the user vouched for that the active embedder has not embedded
/// ([`FaceSet::unembedded`]), in a photo it has scanned: the scanner embeds
/// it from its box.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceToEmbed {
    pub face: FaceId,
    pub item: MediaItemId,
    pub path: RelativePath,
    pub bounds: Rect,
}

/// Counts for `glister --people-stats`: never a name, box or embedding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FaceStats {
    pub enabled: bool,
    /// Photos outside the Trash.
    pub photos: u64,
    /// Photos scanned by the embedder asked about.
    pub scanned_photos: u64,
    /// Photos that made its worker crash twice, skipped by its scans.
    pub failed_photos: u64,
    pub faces: u64,
    pub people: u64,
    pub faces_named_by_user: u64,
    pub faces_named_automatically: u64,
    pub unnamed_clusters: u64,
    pub faces_in_unnamed_clusters: u64,
    pub not_faces: u64,
    pub ignored_faces: u64,
    pub rejections: u64,
}

impl LibraryStore {
    /// Whether the user turned People on. Off in a new library.
    pub fn people_enabled(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT enabled FROM face_index", [], |row| row.get(0))?)
    }

    pub fn set_people_enabled(&mut self, enabled: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE face_index SET enabled = ?1", [enabled])?;
        Ok(())
    }

    /// The photos outside the Trash that `embedder` has not scanned, newest
    /// first, as the timeline shows them.
    pub fn unscanned_photos(&self, embedder: &str) -> StoreResult<Vec<UnscannedPhoto>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path FROM media_items \
             WHERE trashed_at_unix IS NULL AND kind = 0 \
               AND NOT EXISTS (SELECT 1 FROM face_scans \
                               WHERE item_id = media_items.id AND embedder = ?1) \
             ORDER BY COALESCE(captured_local, imported_at_unix) DESC, id DESC",
        )?;
        let photos = statement
            .query_map([embedder], |row| {
                Ok(UnscannedPhoto {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    path: path_from_db(row, 1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(photos)
    }

    /// Stores what `embedder` found in each photo and marks the photos
    /// scanned, in one transaction, then recomputes assignments, clusters
    /// and suggestions with `thresholds` ([`LibraryStore::recompute_faces`]),
    /// whose failure is reported, not returned: the scans stay stored.
    /// Photos deleted since they were listed are skipped. Returns `false`,
    /// storing nothing, when People is off: it was turned off, and its data
    /// deleted, while the photos were being analysed.
    pub fn record_face_scans(
        &mut self,
        embedder: &str,
        thresholds: &Thresholds,
        scans: &[(MediaItemId, Vec<Face>)],
    ) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        if !enabled(&transaction)? {
            return Ok(false);
        }
        let before = load(&transaction)?;
        let mut after = before.clone();
        {
            let mut exists =
                transaction.prepare_cached("SELECT 1 FROM media_items WHERE id = ?1")?;
            let mut scanned = transaction.prepare_cached(
                "INSERT INTO face_scans (item_id, embedder) VALUES (?1, ?2) \
                 ON CONFLICT (item_id) DO UPDATE SET embedder = excluded.embedder, failed = 0",
            )?;
            for (item, faces) in scans {
                if !exists.exists([item.get()])? {
                    continue;
                }
                after.rescan(photo_id(*item), embedder, faces.clone());
                scanned.execute(params![item.get(), embedder])?;
            }
        }
        write_machine_faces(&transaction, &before, &after)?;
        transaction.commit()?;
        self.recompute_after_pass(embedder, thresholds);
        Ok(true)
    }

    /// Records that `item` made `embedder`'s worker crash twice: later scans
    /// by it skip the photo, which keeps the faces it had. Returns `false`,
    /// storing nothing, when People is off.
    pub fn record_failed_face_scan(
        &mut self,
        item: MediaItemId,
        embedder: &str,
    ) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        if !enabled(&transaction)? {
            return Ok(false);
        }
        transaction.execute(
            "INSERT INTO face_scans (item_id, embedder, failed) \
             SELECT id, ?2, 1 FROM media_items WHERE id = ?1 \
             ON CONFLICT (item_id) DO UPDATE SET embedder = excluded.embedder, failed = 1",
            params![item.get(), embedder],
        )?;
        transaction.commit()?;
        Ok(true)
    }

    /// The faces to embed from their box ([`FaceSet::unembedded`]): those
    /// in photos outside the Trash that `embedder` has scanned without
    /// failing. A face in a photo not scanned yet waits for that scan,
    /// which may describe it.
    pub fn unembedded_faces(&self, embedder: &str) -> StoreResult<Vec<FaceToEmbed>> {
        let set = self.face_set()?;
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path FROM media_items JOIN face_scans ON item_id = id \
             WHERE embedder = ?1 AND failed = 0 AND trashed_at_unix IS NULL \
               AND id IN (SELECT item_id FROM faces \
                          WHERE status = 0 AND (embedder IS NULL OR embedder <> ?1))",
        )?;
        let paths = statement
            .query_map([embedder], |row| {
                Ok((u64_from_db(row, 0)?, path_from_db(row, 1)?))
            })?
            .collect::<rusqlite::Result<BTreeMap<u64, RelativePath>>>()?;
        Ok(set
            .unembedded(embedder)
            .filter_map(|face| {
                Some(FaceToEmbed {
                    face: face.id,
                    item: MediaItemId::new(face.photo as i64)?,
                    path: paths.get(&face.photo)?.clone(),
                    bounds: face.bounds,
                })
            })
            .collect())
    }

    /// Stores what `embedder` saw inside each face's own box, then
    /// recomputes as [`LibraryStore::record_face_scans`] does. Faces
    /// deleted since they were listed are skipped. Returns `false`, storing
    /// nothing, when People is off.
    pub fn record_face_embeddings(
        &mut self,
        embedder: &str,
        thresholds: &Thresholds,
        embedded: &[(FaceId, Face)],
    ) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        if !enabled(&transaction)? {
            return Ok(false);
        }
        let before = load(&transaction)?;
        let mut after = before.clone();
        for (face, analysis) in embedded {
            let analysis = Analysis {
                embedder: embedder.to_owned(),
                face: analysis.clone(),
            };
            // A rescan may have deleted the face meanwhile.
            let _ = after.embed(*face, analysis);
        }
        write_machine_faces(&transaction, &before, &after)?;
        transaction.commit()?;
        self.recompute_after_pass(embedder, thresholds);
        Ok(true)
    }

    /// Recomputes assignments, clusters and suggestions from the user facts
    /// and the analyses by `embedder`: a machine pass, run after every
    /// change of the faces. It computes from a snapshot, without the write
    /// lock, which it takes only to write the result (issue #56).
    ///
    /// Returns `false`, writing nothing, when the faces changed meanwhile:
    /// the result is stale, and the change that came in between, a
    /// correction or a scan, is followed by a recompute of its own.
    pub fn recompute_faces(
        &mut self,
        embedder: &str,
        thresholds: &Thresholds,
    ) -> StoreResult<bool> {
        let before = self.face_set()?;
        let mut after = before.clone();
        let suggestions = after.recompute(embedder, thresholds);
        self.write_recompute(&before, &after, &suggestions)
    }

    /// The recompute after a scanner batch, stored already: tried again
    /// while changes overtake it, at most [`PASS_RECOMPUTES`] times, then
    /// left to the next batch or correction. Its failure is reported, not
    /// returned: the batch is stored, and the scan goes on.
    fn recompute_after_pass(&mut self, embedder: &str, thresholds: &Thresholds) {
        for _ in 0..PASS_RECOMPUTES {
            match self.recompute_faces(embedder, thresholds) {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => {
                    eprintln!("glister: cannot recompute People after a scan: {error}");
                    return;
                }
            }
        }
        eprintln!(
            "glister: People changed during {PASS_RECOMPUTES} recomputes after a scan; the next \
             batch or correction recomputes"
        );
    }

    /// Writes `after`, recomputed from `before`, unless the faces are no
    /// longer `before`.
    fn write_recompute(
        &mut self,
        before: &FaceSet,
        after: &FaceSet,
        suggestions: &[Suggestion],
    ) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        if load(&transaction)? != *before {
            return Ok(false);
        }
        write_machine_pass(&transaction, before, after, suggestions)?;
        transaction.commit()?;
        Ok(true)
    }

    /// Every face, rejection and the face id high-water mark.
    pub fn face_set(&self) -> StoreResult<FaceSet> {
        // One read transaction: faces and rejections of the same commit.
        let snapshot = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Deferred,
        )?;
        load(&snapshot)
    }

    /// The suggestions of the last recompute, by cluster.
    pub fn face_suggestions(&self) -> StoreResult<Vec<Suggestion>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT cluster_id, person_id, similarity FROM face_suggestions ORDER BY cluster_id",
        )?;
        let suggestions = statement
            .query_map([], |row| {
                Ok(Suggestion {
                    cluster: u64_from_db(row, 0)?,
                    person: u64_from_db(row, 1)?,
                    similarity: row.get::<_, f64>(2)? as f32,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(suggestions)
    }

    /// A new person, named by the user.
    pub fn create_person(&mut self, name: &str) -> StoreResult<PersonId> {
        self.connection
            .execute("INSERT INTO persons (name) VALUES (?1)", [name])?;
        Ok(self.connection.last_insert_rowid() as PersonId)
    }

    /// Applies the user's corrections in order, in one transaction: all of
    /// them, or none if People is off, or one names an unknown face or
    /// person, or merges into a person that no longer exists. Merged and
    /// deleted people are removed. Machine state is left for
    /// [`LibraryStore::recompute_faces`].
    pub fn apply_face_corrections(&mut self, corrections: &[Correction]) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        apply_corrections(&transaction, corrections)?;
        transaction.commit()?;
        Ok(())
    }

    /// A new person named `name`, given `faces`: one transaction, so the
    /// person exists only if every face could be given to them.
    pub fn name_faces(&mut self, name: &str, faces: &[FaceId]) -> StoreResult<PersonId> {
        let transaction = self.connection.transaction()?;
        transaction.execute("INSERT INTO persons (name) VALUES (?1)", [name])?;
        let person = transaction.last_insert_rowid() as PersonId;
        let corrections: Vec<Correction> = faces
            .iter()
            .map(|&face| Correction::Assign { face, person })
            .collect();
        apply_corrections(&transaction, &corrections)?;
        transaction.commit()?;
        Ok(person)
    }

    /// A box the user drew around a face the detector missed, in the photo
    /// `item`. Refused when People is off.
    pub fn draw_face(&mut self, item: MediaItemId, bounds: Rect) -> StoreResult<FaceId> {
        let transaction = self.connection.transaction()?;
        if !enabled(&transaction)? {
            return Err(StoreError::PeopleOff);
        }
        let before = load(&transaction)?;
        let mut after = before.clone();
        let face = after.draw(photo_id(item), bounds);
        write_faces(&transaction, &before, &after)?;
        transaction.commit()?;
        Ok(face)
    }

    /// Counts only, for `embedder`'s scan progress.
    pub fn face_stats(&self, embedder: &str) -> StoreResult<FaceStats> {
        Ok(self.connection.query_row(
            "SELECT (SELECT enabled FROM face_index), \
                    (SELECT COUNT(*) FROM media_items \
                     WHERE kind = 0 AND trashed_at_unix IS NULL), \
                    (SELECT COUNT(*) FROM face_scans JOIN media_items ON id = item_id \
                     WHERE embedder = ?1 AND failed = 0 AND kind = 0 \
                       AND trashed_at_unix IS NULL), \
                    (SELECT COUNT(*) FROM face_scans JOIN media_items ON id = item_id \
                     WHERE embedder = ?1 AND failed = 1 AND kind = 0 \
                       AND trashed_at_unix IS NULL), \
                    (SELECT COUNT(*) FROM faces), \
                    (SELECT COUNT(*) FROM persons), \
                    (SELECT COUNT(*) FROM faces WHERE assigned_by = 1 AND status = 0), \
                    (SELECT COUNT(*) FROM faces WHERE assigned_by = 0 AND status = 0), \
                    (SELECT COUNT(DISTINCT cluster_id) FROM faces), \
                    (SELECT COUNT(cluster_id) FROM faces), \
                    (SELECT COUNT(*) FROM faces WHERE status = 1), \
                    (SELECT COUNT(*) FROM faces WHERE status = 2), \
                    (SELECT COUNT(*) FROM face_rejections)",
            [embedder],
            |row| {
                Ok(FaceStats {
                    enabled: row.get(0)?,
                    photos: u64_from_db(row, 1)?,
                    scanned_photos: u64_from_db(row, 2)?,
                    failed_photos: u64_from_db(row, 3)?,
                    faces: u64_from_db(row, 4)?,
                    people: u64_from_db(row, 5)?,
                    faces_named_by_user: u64_from_db(row, 6)?,
                    faces_named_automatically: u64_from_db(row, 7)?,
                    unnamed_clusters: u64_from_db(row, 8)?,
                    faces_in_unnamed_clusters: u64_from_db(row, 9)?,
                    not_faces: u64_from_db(row, 10)?,
                    ignored_faces: u64_from_db(row, 11)?,
                    rejections: u64_from_db(row, 12)?,
                })
            },
        )?)
    }

    /// Makes `face` the one that stands for `person` in People, or, with
    /// `None`, goes back to the automatic choice. Choosing a face says it
    /// is them: it is assigned to them as the user's own fact, so no rescan,
    /// recompute or model change takes it away. The choice lasts until the
    /// user gives the face to someone else, or says it is not a face or
    /// ignores it. Machine state is left for [`LibraryStore::recompute_faces`].
    ///
    /// The face must still be a face shown as `person`: a correction stored
    /// since the user saw it, such as "Not them", stands, and nothing
    /// changes ([`StoreError::FaceChanged`]). Nothing changes either once
    /// People is off ([`StoreError::PeopleOff`]).
    pub fn set_main_face(&mut self, person: PersonId, face: Option<FaceId>) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        if !enabled(&transaction)? {
            return Err(StoreError::PeopleOff);
        }
        if !transaction
            .prepare_cached("SELECT 1 FROM persons WHERE id = ?1")?
            .exists([person as i64])?
        {
            return Err(StoreError::UnknownPerson(person));
        }
        if let Some(face) = face {
            let (status, owner): (i64, Option<i64>) = transaction
                .prepare_cached("SELECT status, person_id FROM faces WHERE id = ?1")?
                .query_row([face as i64], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?
                .ok_or(StoreError::UnknownFace(face))?;
            if status != 0 || owner != Some(person as i64) {
                return Err(StoreError::FaceChanged(face));
            }
            apply_corrections(&transaction, &[Correction::Assign { face, person }])?;
        }
        transaction.execute(
            "UPDATE persons SET main_face_id = ?2 WHERE id = ?1",
            params![person as i64, face.map(|face| face as i64)],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Deletes every face, person, correction, suggestion and scan record,
    /// in one transaction, and turns People off. Deleted rows are
    /// overwritten with zeros (`secure_delete`, on for every connection),
    /// then the write-ahead log is emptied. Only the face id high-water mark
    /// stays: ids are never reused.
    ///
    /// Returns `false` when another connection was reading, e.g. an open
    /// window: the log then keeps older pages until a later checkpoint.
    pub fn delete_all_face_data(&mut self) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        transaction.execute_batch(
            "DELETE FROM face_suggestions;
             DELETE FROM face_rejections;
             DELETE FROM faces;
             DELETE FROM persons;
             DELETE FROM face_scans;
             UPDATE face_index SET enabled = 0;",
        )?;
        transaction.commit()?;
        // (busy, log frames, checkpointed frames).
        let busy: bool =
            self.connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        Ok(!busy)
    }
}

/// Applies the user's corrections in order, in `transaction`: all of them,
/// or an error if People is off or one names an unknown face or person.
fn apply_corrections(transaction: &Transaction<'_>, corrections: &[Correction]) -> StoreResult<()> {
    if !enabled(transaction)? {
        return Err(StoreError::PeopleOff);
    }
    let before = load(transaction)?;
    let mut after = before.clone();
    for &correction in corrections {
        // The other corrections' people are checked by foreign keys.
        if let Correction::Merge { into, .. } = correction
            && !transaction
                .prepare_cached("SELECT 1 FROM persons WHERE id = ?1")?
                .exists([into as i64])?
        {
            return Err(StoreError::UnknownPerson(into));
        }
        after
            .apply(correction)
            .map_err(|unknown| StoreError::UnknownFace(unknown.0))?;
    }
    write_faces(transaction, &before, &after)?;
    let mut delete = transaction.prepare_cached("DELETE FROM persons WHERE id = ?1")?;
    for correction in corrections {
        match *correction {
            Correction::Merge { from, into } if from != into => {
                delete.execute([from as i64])?;
            }
            Correction::DeletePerson { person } => {
                delete.execute([person as i64])?;
            }
            _ => {}
        }
    }
    // A main face given to someone else, "not a face" or ignored no longer
    // stands for the person: back to the automatic choice.
    transaction.execute(
        "UPDATE persons SET main_face_id = NULL \
         WHERE main_face_id IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM faces WHERE faces.id = persons.main_face_id \
                             AND faces.person_id = persons.id AND faces.status = 0)",
        [],
    )?;
    Ok(())
}

fn enabled(transaction: &Transaction<'_>) -> StoreResult<bool> {
    Ok(transaction.query_row("SELECT enabled FROM face_index", [], |row| row.get(0))?)
}

fn photo_id(item: MediaItemId) -> u64 {
    item.get() as u64
}

fn u64_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

/// The face set as stored: one query per table.
pub(crate) fn load(connection: &rusqlite::Connection) -> StoreResult<FaceSet> {
    let next_face_id: i64 =
        connection.query_row("SELECT next_face_id FROM face_index", [], |row| row.get(0))?;
    let mut set = FaceSet::with_next_face_id(next_face_id as FaceId);
    let mut statement = connection.prepare_cached(
        "SELECT id, item_id, x, y, width, height, origin, status, person_id, assigned_by, \
                cluster_id, embedder, landmarks, score, size, sharpness, frontality, embedding \
         FROM faces",
    )?;
    let faces = statement
        .query_map([], face_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for face in faces {
        set.insert(face);
    }
    let mut statement =
        connection.prepare_cached("SELECT face_id, person_id FROM face_rejections")?;
    let rejections = statement
        .query_map([], |row| Ok((u64_from_db(row, 0)?, u64_from_db(row, 1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (face, person) in rejections {
        set.insert_rejection(face, person);
    }
    Ok(set)
}

fn face_from_row(row: &Row<'_>) -> rusqlite::Result<StoredFace> {
    let real = |index: usize| -> rusqlite::Result<f32> { Ok(row.get::<_, f64>(index)? as f32) };
    let bounds = Rect {
        x: real(2)?,
        y: real(3)?,
        width: real(4)?,
        height: real(5)?,
    };
    let origin = match row.get::<_, i64>(6)? {
        0 => Origin::Detector,
        1 => Origin::User,
        value => return Err(rusqlite::Error::IntegralValueOutOfRange(6, value)),
    };
    let status = match row.get::<_, i64>(7)? {
        0 => Status::Face,
        1 => Status::NotAFace,
        2 => Status::Ignored,
        value => return Err(rusqlite::Error::IntegralValueOutOfRange(7, value)),
    };
    let assignment = match row.get::<_, Option<i64>>(9)? {
        None => None,
        Some(by) => Some(Assignment {
            person: u64_from_db(row, 8)?,
            by: match by {
                0 => AssignedBy::Machine,
                1 => AssignedBy::User,
                value => return Err(rusqlite::Error::IntegralValueOutOfRange(9, value)),
            },
        }),
    };
    let analysis = match row.get::<_, Option<String>>(11)? {
        None => None,
        Some(embedder) => {
            let points = floats_from_db(row, 12)?;
            if points.len() != 10 {
                return Err(rusqlite::Error::FromSqlConversionFailure(
                    12,
                    Type::Blob,
                    "not five landmarks".into(),
                ));
            }
            let landmarks: [Point; 5] = std::array::from_fn(|i| Point {
                x: points[2 * i],
                y: points[2 * i + 1],
            });
            Some(Analysis {
                embedder,
                face: Face {
                    bounds,
                    landmarks,
                    score: real(13)?,
                    quality: Quality {
                        size: real(14)?,
                        sharpness: real(15)?,
                        frontality: real(16)?,
                    },
                    embedding: Embedding::from_stored(floats_from_db(row, 17)?),
                },
            })
        }
    };
    Ok(StoredFace {
        id: u64_from_db(row, 0)?,
        photo: u64_from_db(row, 1)?,
        bounds,
        origin,
        status,
        assignment,
        cluster: row.get::<_, Option<i64>>(10)?.map(|cluster| cluster as u64),
        analysis,
    })
}

/// Little-endian f32 values.
fn floats_to_db(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn floats_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<Vec<f32>> {
    let bytes: Vec<u8> = row.get(index)?;
    if !bytes.len().is_multiple_of(4) {
        return Err(rusqlite::Error::FromSqlConversionFailure(
            index,
            Type::Blob,
            "not a whole number of f32 values".into(),
        ));
    }
    Ok(bytes
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect())
}

/// Writes the faces of a machine pass: refused if it changed a user fact.
fn write_machine_faces(
    transaction: &Transaction<'_>,
    before: &FaceSet,
    after: &FaceSet,
) -> StoreResult<()> {
    if after.user_facts() != before.user_facts() {
        return Err(StoreError::MachinePassChangedUserFacts);
    }
    write_faces(transaction, before, after)
}

/// Writes a recompute: its faces, as [`write_machine_faces`], and its
/// suggestions.
fn write_machine_pass(
    transaction: &Transaction<'_>,
    before: &FaceSet,
    after: &FaceSet,
    suggestions: &[Suggestion],
) -> StoreResult<()> {
    write_machine_faces(transaction, before, after)?;
    transaction.execute("DELETE FROM face_suggestions", [])?;
    let mut insert = transaction.prepare_cached(
        "INSERT INTO face_suggestions (cluster_id, person_id, similarity) VALUES (?1, ?2, ?3)",
    )?;
    for suggestion in suggestions {
        insert.execute(params![
            suggestion.cluster as i64,
            suggestion.person as i64,
            f64::from(suggestion.similarity)
        ])?;
    }
    Ok(())
}

/// Writes what differs between `before`, as loaded, and `after`: only the
/// faces and rejections that changed, and the face id high-water mark.
pub(crate) fn write_faces(
    transaction: &Transaction<'_>,
    before: &FaceSet,
    after: &FaceSet,
) -> StoreResult<()> {
    let old: BTreeMap<FaceId, &StoredFace> = before.faces().map(|face| (face.id, face)).collect();
    let new: BTreeMap<FaceId, &StoredFace> = after.faces().map(|face| (face.id, face)).collect();
    {
        // Rejections first: they reference faces about to go.
        let mut delete = transaction
            .prepare_cached("DELETE FROM face_rejections WHERE face_id = ?1 AND person_id = ?2")?;
        for &(face, person) in before.rejections().difference(after.rejections()) {
            delete.execute([face as i64, person as i64])?;
        }
        let mut delete = transaction.prepare_cached("DELETE FROM faces WHERE id = ?1")?;
        for id in old.keys().filter(|id| !new.contains_key(id)) {
            delete.execute([*id as i64])?;
        }
        let mut upsert = transaction.prepare_cached(
            "INSERT INTO faces (id, item_id, x, y, width, height, origin, status, person_id, \
                                assigned_by, cluster_id, embedder, landmarks, score, size, \
                                sharpness, frontality, embedding) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
                     ?17, ?18) \
             ON CONFLICT (id) DO UPDATE SET \
                item_id = excluded.item_id, x = excluded.x, y = excluded.y, \
                width = excluded.width, height = excluded.height, origin = excluded.origin, \
                status = excluded.status, person_id = excluded.person_id, \
                assigned_by = excluded.assigned_by, cluster_id = excluded.cluster_id, \
                embedder = excluded.embedder, landmarks = excluded.landmarks, \
                score = excluded.score, size = excluded.size, sharpness = excluded.sharpness, \
                frontality = excluded.frontality, embedding = excluded.embedding",
        )?;
        for (id, face) in &new {
            if old.get(id) != Some(face) {
                upsert_face(&mut upsert, face)?;
            }
        }
        let mut insert = transaction
            .prepare_cached("INSERT INTO face_rejections (face_id, person_id) VALUES (?1, ?2)")?;
        for &(face, person) in after.rejections().difference(before.rejections()) {
            insert.execute([face as i64, person as i64])?;
        }
    }
    transaction.execute(
        "UPDATE face_index SET next_face_id = ?1",
        [after.next_face_id() as i64],
    )?;
    Ok(())
}

fn upsert_face(
    statement: &mut rusqlite::CachedStatement<'_>,
    face: &StoredFace,
) -> StoreResult<()> {
    let real = |value: f32| f64::from(value);
    let analysis = face.analysis.as_ref();
    let measured = analysis.map(|analysis| &analysis.face);
    statement.execute(params![
        face.id as i64,
        face.photo as i64,
        real(face.bounds.x),
        real(face.bounds.y),
        real(face.bounds.width),
        real(face.bounds.height),
        match face.origin {
            Origin::Detector => 0,
            Origin::User => 1,
        },
        match face.status {
            Status::Face => 0,
            Status::NotAFace => 1,
            Status::Ignored => 2,
        },
        face.assignment.map(|assignment| assignment.person as i64),
        face.assignment.map(|assignment| match assignment.by {
            AssignedBy::Machine => 0,
            AssignedBy::User => 1,
        }),
        face.cluster.map(|cluster| cluster as i64),
        analysis.map(|analysis| analysis.embedder.as_str()),
        measured.map(|face| {
            let points: Vec<f32> = face.landmarks.iter().flat_map(|p| [p.x, p.y]).collect();
            floats_to_db(&points)
        }),
        measured.map(|face| real(face.score)),
        measured.map(|face| real(face.quality.size)),
        measured.map(|face| real(face.quality.sharpness)),
        measured.map(|face| real(face.quality.frontality)),
        measured.map(|face| floats_to_db(face.embedding.as_slice())),
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests;
