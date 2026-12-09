//! Backup's record: every file copied into the backup folder, where, and how large (migration
//! 53, `backup_files`). One row per file: a photo's original (`part` "original"), its Live Photo
//! video ("live"); later phases add rows (an edited version, iCloud Drive's files), never tables.
//!
//! The folder itself is the truth: src-tauri/src/backup.rs checks each row against the file it
//! names and lets go of any whose file is missing or another size, so the next pass copies that
//! photo again.
//!
//! What is backed up: every photo and video in the library, the personal library and the
//! Shared Library; Recently Deleted never (it is on its way out of iCloud); Hidden only when
//! asked for; every photo of a burst, not only the one Photos shows.

use crate::photos::{row_to_photo, Photo, COLUMNS};
use crate::{Library, Result};
use rusqlite::params;

/// Where a backed-up file came from.
pub const PHOTOS: &str = "photos";
/// A photo deleted in iCloud whose files were kept in the backup on purpose.
pub const KEPT: &str = "photos.kept";
/// The parts of a photo that are copied.
pub const ORIGINAL: &str = "original";
pub const LIVE: &str = "live";

/// One file in the backup folder: its path relative to the folder, and its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    pub source: String,
    pub item: String,
    pub part: String,
    pub path: String,
    pub size: i64,
    pub version: Option<String>,
}

/// How far a backup is: photos copied of all there are to copy, and their bytes (a Live Photo's
/// video counted with its still).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct Progress {
    pub copied: i64,
    pub total: i64,
    pub copied_bytes: i64,
    pub total_bytes: i64,
}

fn wanted(hidden: bool) -> &'static str {
    if hidden {
        "deleted = 0"
    } else {
        "deleted = 0 AND hidden = 0"
    }
}

/// The photos to back up, one of each original: `rep` holds every wanted photo with `n = 1`
/// for the one that stands for its original (the one already copied, else the first by id) and
/// `done` when its original is copied. Several assets made of one file (an import done twice,
/// a photo duplicated in Photos) are one file in the folder.
fn one_of_each(hidden: bool) -> String {
    format!(
        "WITH w AS (
             SELECT id, taken_at, size, live_size,
                    COALESCE(NULLIF(master, ''), id) AS k,
                    EXISTS (SELECT 1 FROM backup_files b
                            WHERE b.source = '{PHOTOS}' AND b.item = photos.id
                              AND b.part = '{ORIGINAL}') AS done
             FROM photos WHERE {}),
         rep AS (SELECT *, ROW_NUMBER() OVER (PARTITION BY k ORDER BY done DESC, id) AS n
                 FROM w)",
        wanted(hidden)
    )
}

impl Library {
    /// Up to `limit` photos whose original is not copied yet, newest first: what was just taken
    /// is safe soonest. `skip`: photos left alone this run.
    pub fn backup_pending(
        &self,
        hidden: bool,
        limit: usize,
        skip: &[String],
    ) -> Result<Vec<Photo>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{}
             SELECT {COLUMNS} FROM photos
             WHERE id IN (SELECT id FROM rep WHERE n = 1 AND NOT done)
             ORDER BY taken_at DESC, id
             LIMIT ?1",
            one_of_each(hidden)
        ))?;
        let rows = stmt.query_map(params![(limit + skip.len()) as i64], row_to_photo)?;
        let mut out = Vec::new();
        for row in rows {
            let photo = row?;
            if !skip.contains(&photo.id) {
                out.push(photo);
            }
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    }

    /// Files copied, recorded together: a photo's original and its Live video are one step.
    pub fn backup_copied(&mut self, files: &[Copied]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO backup_files (source, item, part, path, size, version)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (source, item, part) DO UPDATE SET path = excluded.path,
                     size = excluded.size, version = excluded.version",
            )?;
            for f in files {
                stmt.execute(params![f.source, f.item, f.part, f.path, f.size, f.version])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Every file recorded as copied, to be checked against the folder.
    pub fn backup_files(&self) -> Result<Vec<Copied>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT source, item, part, path, size, version FROM backup_files")?;
        let rows = stmt.query_map([], |r| {
            Ok(Copied {
                source: r.get(0)?,
                item: r.get(1)?,
                part: r.get(2)?,
                path: r.get(3)?,
                size: r.get(4)?,
                version: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Items no longer whole in the folder (a file gone or changed): every part of each let go
    /// of, so the item is copied again whole.
    pub fn backup_forget(&mut self, items: &[(String, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt =
                tx.prepare_cached("DELETE FROM backup_files WHERE source = ?1 AND item = ?2")?;
            for (source, item) in items {
                stmt.execute(params![source, item])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A new backup folder: nothing is copied there yet.
    pub fn backup_clear(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM backup_files", [])?;
        Ok(())
    }

    /// Every path used in the folder, lower-cased: a new file never takes another's name, on
    /// disks where case doesn't tell names apart either.
    pub fn backup_paths(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT path FROM backup_files")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = std::collections::HashSet::new();
        for path in rows {
            out.insert(path?.to_lowercase());
        }
        Ok(out)
    }

    /// Files in the backup whose photo was deleted in iCloud since: in Recently Deleted
    /// (`deleted = 1`) or gone for good (no row). With whether it is still in Recently Deleted.
    /// None while the library holds no photos at all (signed out, not synced yet): then nothing
    /// is known to be deleted.
    pub fn backup_gone(&self) -> Result<Vec<(Copied, bool)>> {
        let any: i64 = self
            .conn
            .query_row("SELECT EXISTS (SELECT 1 FROM photos)", [], |r| r.get(0))?;
        if any == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT b.source, b.item, b.part, b.path, b.size, b.version, p.id IS NOT NULL
             FROM backup_files b LEFT JOIN photos p ON p.id = b.item
             WHERE b.source = '{PHOTOS}' AND (p.id IS NULL OR p.deleted = 1)
             ORDER BY b.path"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                Copied {
                    source: r.get(0)?,
                    item: r.get(1)?,
                    part: r.get(2)?,
                    path: r.get(3)?,
                    size: r.get(4)?,
                    version: r.get(5)?,
                },
                r.get(6)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Photos deleted in iCloud whose files the person chose to keep in the backup: no longer
    /// asked about, their names still taken.
    pub fn backup_keep(&mut self, items: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(&format!(
                "UPDATE backup_files SET source = '{KEPT}' WHERE source = '{PHOTOS}' AND item = ?1"
            ))?;
            for item in items {
                stmt.execute(params![item])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The backed-up files of photos not copied themselves because another photo of the same
    /// original was: each such photo's id with that photo's file, so it shows as backed up and
    /// opens from the folder too.
    pub fn backup_shared(&self) -> Result<Vec<Copied>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT DISTINCT b.source, p.id, b.part, b.path, b.size, b.version
             FROM photos p
             JOIN photos q ON q.master = p.master AND q.id <> p.id
             JOIN backup_files b ON b.source = '{PHOTOS}' AND b.item = q.id
             WHERE p.master <> ''
               AND NOT EXISTS (SELECT 1 FROM backup_files c
                               WHERE c.source = '{PHOTOS}' AND c.item = p.id)
             ORDER BY p.id, b.part"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(Copied {
                source: r.get(0)?,
                item: r.get(1)?,
                part: r.get(2)?,
                path: r.get(3)?,
                size: r.get(4)?,
                version: r.get(5)?,
            })
        })?;
        let mut out: Vec<Copied> = rows.collect::<rusqlite::Result<_>>()?;
        // Several copies of one original before this: one of them is enough.
        out.dedup_by(|a, b| a.item == b.item && a.part == b.part);
        Ok(out)
    }

    /// How many other photos, not deleted, show the same original as `id` (an import done
    /// twice, a photo duplicated in Photos).
    pub fn photo_copies(&self, id: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM photos q JOIN photos p ON p.id = ?1
             WHERE q.master = p.master AND p.master <> '' AND q.id <> p.id AND q.deleted = 0",
            params![id],
            |r| r.get(0),
        )?)
    }

    /// Photos copied of all there are to copy, one of each original.
    pub fn backup_progress(&self, hidden: bool) -> Result<Progress> {
        let (copied, total, total_bytes) = self.conn.query_row(
            &format!(
                "{}
                 SELECT COALESCE(SUM(done), 0), COUNT(*),
                        COALESCE(SUM(COALESCE(size, 0) + COALESCE(live_size, 0)), 0)
                 FROM rep WHERE n = 1",
                one_of_each(hidden)
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let copied_bytes = self.conn.query_row(
            &format!(
                "{}
                 SELECT COALESCE(SUM(b.size), 0) FROM backup_files b
                 JOIN rep ON rep.id = b.item AND rep.n = 1
                 WHERE b.source = '{PHOTOS}'",
                one_of_each(hidden)
            ),
            [],
            |r| r.get(0),
        )?;
        Ok(Progress {
            copied,
            total,
            copied_bytes,
            total_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photos::tests::photo;

    fn file(item: &str, part: &str) -> Copied {
        Copied {
            source: PHOTOS.into(),
            item: item.into(),
            part: part.into(),
            path: format!("Photos/2026/11/{item}-{part}"),
            size: 10,
            version: None,
        }
    }

    #[test]
    fn what_is_left_to_copy_newest_first_never_deleted_hidden_when_asked() {
        let mut lib = Library::in_memory().unwrap();
        let mut hidden = photo("hidden", 50);
        hidden.hidden = true;
        let mut gone = photo("gone", 60);
        gone.deleted = true;
        lib.put_photos(&[photo("old", 10), photo("new", 90), hidden, gone])
            .unwrap();
        let ids = |lib: &Library, hidden, skip: &[String]| {
            lib.backup_pending(hidden, 10, skip)
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&lib, false, &[]), ["new", "old"]);
        assert_eq!(ids(&lib, true, &[]), ["new", "hidden", "old"]);
        assert_eq!(
            ids(&lib, false, &["new".into()]),
            ["old"],
            "left alone this run"
        );
        assert_eq!(
            lib.backup_progress(false).unwrap(),
            Progress {
                copied: 0,
                total: 2,
                copied_bytes: 0,
                total_bytes: 2_000_000
            }
        );

        // An original and its Live video, one step; a Live video alone never counts as copied.
        lib.backup_copied(&[file("new", ORIGINAL), file("new", LIVE)])
            .unwrap();
        lib.backup_copied(&[file("old", LIVE)]).unwrap();
        assert_eq!(ids(&lib, false, &[]), ["old"]);
        assert_eq!(
            lib.backup_progress(false).unwrap(),
            Progress {
                copied: 1,
                total: 2,
                // Every file in the folder counts: `new`'s still and video, and `old`'s video.
                copied_bytes: 30,
                total_bytes: 2_000_000
            }
        );
        assert!(lib
            .backup_paths()
            .unwrap()
            .contains("photos/2026/11/new-live"));

        // A file of it gone from the folder: the whole photo copied again.
        lib.backup_forget(&[(PHOTOS.into(), "new".into())]).unwrap();
        assert_eq!(ids(&lib, false, &[]), ["new", "old"]);
        assert!(lib.backup_files().unwrap().iter().all(|f| f.item != "new"));
        lib.backup_clear().unwrap();
        assert!(lib.backup_files().unwrap().is_empty());
    }

    /// Two assets of one original (an import done twice): one is copied, and the progress
    /// counts the original once; one already copied stands for it, whichever it is.
    #[test]
    fn one_original_shown_twice_is_copied_once() {
        let mut lib = Library::in_memory().unwrap();
        let (mut a, mut b) = (photo("a", 10), photo("b", 10));
        a.master = "M".into();
        b.master = "M".into();
        lib.put_photos(&[a, b, photo("c", 5)]).unwrap();
        let ids = |lib: &Library| {
            lib.backup_pending(false, 10, &[])
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&lib), ["a", "c"]);
        assert_eq!(lib.backup_progress(false).unwrap().total, 2);

        // The second one copied before (by an older version): it stands for the original.
        lib.backup_copied(&[file("b", ORIGINAL)]).unwrap();
        assert_eq!(ids(&lib), ["c"]);
        let p = lib.backup_progress(false).unwrap();
        assert_eq!((p.copied, p.total, p.copied_bytes), (1, 2, 10));

        assert_eq!(lib.photo_copies("a").unwrap(), 1);
        assert_eq!(lib.photo_copies("c").unwrap(), 0);

        // `a`, not copied itself, shows with `b`'s file.
        let shared = lib.backup_shared().unwrap();
        assert_eq!(shared.len(), 1);
        assert_eq!(
            (shared[0].item.as_str(), shared[0].path.as_str()),
            ("a", "Photos/2026/11/b-original")
        );

        // Both copied (as before this change): counted once, bytes too.
        lib.backup_copied(&[file("a", ORIGINAL)]).unwrap();
        let p = lib.backup_progress(false).unwrap();
        assert_eq!((p.copied, p.total, p.copied_bytes), (1, 2, 10));
    }

    #[test]
    fn photos_deleted_in_icloud_are_found_and_once_kept_never_asked_again() {
        let mut lib = Library::in_memory().unwrap();
        // No photos at all (signed out, not synced): nothing is known to be deleted.
        lib.backup_copied(&[file("a", ORIGINAL)]).unwrap();
        assert!(lib.backup_gone().unwrap().is_empty());

        let mut binned = photo("binned", 20);
        binned.deleted = true;
        lib.put_photos(&[photo("here", 10), binned]).unwrap();
        lib.backup_copied(&[
            file("here", ORIGINAL),
            file("binned", ORIGINAL),
            file("gone", ORIGINAL),
            file("gone", LIVE),
        ])
        .unwrap();
        let gone = |lib: &Library| {
            lib.backup_gone()
                .unwrap()
                .into_iter()
                .map(|(c, recently)| (c.item, c.part, recently))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            gone(&lib),
            [
                ("a".into(), ORIGINAL.into(), false),
                ("binned".into(), ORIGINAL.into(), true),
                ("gone".into(), LIVE.into(), false),
                ("gone".into(), ORIGINAL.into(), false),
            ]
        );

        lib.backup_keep(&["gone".into(), "a".into()]).unwrap();
        assert_eq!(gone(&lib), [("binned".into(), ORIGINAL.into(), true)]);
        // Kept files still hold their names.
        assert!(lib
            .backup_paths()
            .unwrap()
            .contains("photos/2026/11/gone-live"));
    }
}
