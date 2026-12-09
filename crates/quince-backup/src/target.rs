//! Where a mirror puts its copy: a folder (a second drive, a NAS share mounted on this computer)
//! today, and a server (WebDAV, then Google Drive) next. The mirror only lists, checks and puts:
//! a mirror pass never takes anything away. Only a tidy-up the person asks for
//! ([`crate::clean`]) sets files aside, and then into a bin, never for good.
//!
//! Platform-free on purpose: the same targets serve the Mac app and, later, a phone that copies
//! from iCloud straight to a target with no folder of its own in between.

use futures_util::future::BoxFuture;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Bytes read and written at a time, each spent from the speed limit.
pub(crate) const CHUNK: usize = 1024 * 1024;

/// A file on a target: its size, and its date where the target keeps the one it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub size: u64,
    /// `None`: the target dates files itself (when they arrived), so the date says nothing.
    pub modified: Option<SystemTime>,
}

/// Why a put failed: the source went (gone from the backup folder since it was listed: nothing
/// to copy), or the target refused (unplugged, full, the server said no: the pass stops).
#[derive(Debug)]
pub enum Trouble {
    Source,
    Target(String),
}

pub trait Target: Send + Sync {
    /// Reachable now (a drive connected, a server answering); `Err` says why not, in words.
    fn check(&self) -> BoxFuture<'_, Result<(), String>>;
    /// The files directly in `dir` (relative to the target), by name. A folder not there yet is
    /// empty.
    fn listing<'a>(
        &'a self,
        dir: &'a Path,
    ) -> BoxFuture<'a, Result<HashMap<String, Entry>, String>>;
    /// `src` put at `rel` whole (never a half file under its own name), paced by the speed
    /// limit, dated `modified` where the target keeps dates.
    fn put<'a>(
        &'a self,
        src: &'a Path,
        rel: &'a Path,
        modified: Option<SystemTime>,
    ) -> BoxFuture<'a, Result<(), Trouble>>;
    /// How many puts may run at once: one for a disk (its head moves for each), more for a
    /// cloud, where each file waits on a round trip rather than on the line.
    fn parallel(&self) -> usize {
        1
    }
    /// `rel` set aside: into the target's own bin where it has one (Google Drive's), else
    /// moved under `bin` (a hidden folder at the top), its path kept. Already gone is fine.
    /// Only for a tidy-up the person asked for ([`crate::clean`]), never by a mirror pass.
    fn trash<'a>(&'a self, rel: &'a Path, bin: &'a Path) -> BoxFuture<'a, Result<(), String>>;
}

/// Seconds since 1970: what every target can keep (a NAS keeps no finer).
pub(crate) fn seconds(t: Option<SystemTime>) -> Option<u64> {
    t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// Already on the target as it is in the backup folder: the same size, and the same date where
/// the target keeps dates. Where it doesn't, the size decides: a photo never changes, and an
/// iCloud Drive file changed in place to exactly the same size is the one case missed.
pub(crate) fn same(on_target: Option<&Entry>, size: u64, modified: Option<SystemTime>) -> bool {
    match on_target {
        Some(e) => {
            e.size == size && (e.modified.is_none() || seconds(e.modified) == seconds(modified))
        }
        None => false,
    }
}

/// A folder on this computer: a second drive, or a NAS share mounted here (SMB).
pub struct Folder(pub PathBuf);

impl Target for Folder {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if self.0.is_dir() {
                Ok(())
            } else {
                Err(format!(
                    "The mirror isn't there: {}. Connect it and it carries on.",
                    self.0.display()
                ))
            }
        })
    }

    fn listing<'a>(
        &'a self,
        dir: &'a Path,
    ) -> BoxFuture<'a, Result<HashMap<String, Entry>, String>> {
        let (root, dir) = (self.0.clone(), dir.to_path_buf());
        Box::pin(async move {
            Ok(tokio::task::spawn_blocking(move || {
                let mut out = HashMap::new();
                let at = on_disk(&root, &dir);
                let Ok(entries) = std::fs::read_dir(&at) else {
                    return out;
                };
                for entry in entries.flatten() {
                    let Ok(meta) = entry.metadata() else { continue };
                    if meta.is_file() {
                        // Composed (NFC): a NAS share (SMB) gives names back decomposed
                        // (NFD) while the backup folder holds them composed, and a name
                        // not found was copied again onto itself ("File exists").
                        out.insert(
                            crate::folder_download::composed(&entry.file_name().to_string_lossy()),
                            Entry {
                                size: meta.len(),
                                modified: meta.modified().ok(),
                            },
                        );
                    }
                }
                out
            })
            .await
            .unwrap_or_default())
        })
    }

    fn put<'a>(
        &'a self,
        src: &'a Path,
        rel: &'a Path,
        modified: Option<SystemTime>,
    ) -> BoxFuture<'a, Result<(), Trouble>> {
        Box::pin(async move {
            let (root, rel) = (self.0.clone(), rel.to_path_buf());
            let dest = tokio::task::spawn_blocking(move || on_disk(&root, &rel))
                .await
                .map_err(|e| Trouble::Target(e.to_string()))?;
            copy(src, dest, modified).await
        })
    }

    fn trash<'a>(&'a self, rel: &'a Path, bin: &'a Path) -> BoxFuture<'a, Result<(), String>> {
        let (root, rel, bin) = (self.0.clone(), rel.to_path_buf(), bin.to_path_buf());
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let from = on_disk(&root, &rel);
                if std::fs::symlink_metadata(&from).is_err() {
                    return Ok(());
                }
                let to = root.join(&bin).join(&rel);
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::rename(&from, &to).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        })
    }
}

/// `rel` under `root`, each part spelt as it is on disk where it is there already (composed or
/// decomposed); the parts not there yet as given. A folder or file written into keeps its own
/// name, never a second one beside it under the other spelling.
///
/// A NAS over SMB (macOS's client, a Synology) stores names composed but shows and finds them
/// decomposed, and a lookup by the composed spelling may fail outright, at times and not at
/// others: a folder taken for missing was listed as empty, its files copied again, and the
/// share refused to make the folder that was there ("File exists"; 2026-11-19, twice).
fn on_disk(root: &Path, rel: &Path) -> PathBuf {
    let mut at = root.to_path_buf();
    for part in rel.iter() {
        let direct = at.join(part);
        if std::fs::symlink_metadata(&direct).is_ok() {
            at = direct;
            continue;
        }
        let wanted = crate::folder_download::composed(&part.to_string_lossy());
        let found = std::fs::read_dir(&at).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name())
                .find(|n| crate::folder_download::composed(&n.to_string_lossy()) == wanted)
        });
        at = match found {
            Some(name) => at.join(name),
            None => direct,
        };
    }
    at
}

/// `src` onto `dest` through `dest.part`, paced, dated as `src`, named only when whole.
async fn copy(src: &Path, dest: PathBuf, modified: Option<SystemTime>) -> Result<(), Trouble> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let target = |e: std::io::Error| Trouble::Target(e.to_string());
    let mut from = tokio::fs::File::open(src)
        .await
        .map_err(|_| Trouble::Source)?;
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(target)?;
    }
    let mut part_name = dest.file_name().unwrap_or_default().to_os_string();
    part_name.push(".part");
    let part = dest.with_file_name(part_name);
    let mut to = tokio::fs::File::create(&part).await.map_err(target)?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match from.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                drop(to);
                tokio::fs::remove_file(&part).await.ok();
                return Err(Trouble::Source);
            }
        };
        if let Err(e) = to.write_all(&buf[..n]).await {
            drop(to);
            tokio::fs::remove_file(&part).await.ok();
            return Err(target(e));
        }
        crate::pace::spend(n as u64).await;
    }
    to.flush().await.map_err(target)?;
    to.sync_all().await.map_err(target)?;
    drop(to);
    tokio::fs::rename(&part, &dest).await.map_err(target)?;
    // Dated only once closed and named: on a network share (SMB) the last writes reach the
    // server when the file is closed, and the server dates the file then, over a date set
    // while it was open (2026-11-18: every file on the NAS dated the day it was copied, so
    // each pass would have copied everything again).
    if let Some(when) = modified {
        let _ = tokio::task::spawn_blocking(move || {
            std::fs::File::options()
                .write(true)
                .open(&dest)
                .and_then(|f| f.set_modified(when))
        })
        .await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_size_decides_where_the_target_keeps_no_dates() {
        let when = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let later = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
        let dated = |size, modified| Entry { size, modified };
        assert!(same(Some(&dated(5, when)), 5, when));
        assert!(!same(Some(&dated(5, later)), 5, when), "another date");
        assert!(!same(Some(&dated(6, when)), 5, when), "another size");
        assert!(
            same(Some(&dated(5, None)), 5, when),
            "no dates kept: the size decides"
        );
        assert!(!same(Some(&dated(6, None)), 5, when));
        assert!(!same(None, 5, when), "not there");
    }

    #[tokio::test]
    async fn a_name_spelt_decomposed_on_the_target_is_found_and_written_over_in_place() {
        let root = tempfile::tempdir().unwrap();
        let dst = root.path().join("dst");
        let dir = dst.join("Desktop");
        std::fs::create_dir_all(&dir).unwrap();
        // On the target the name is decomposed (as a NAS gives it over SMB); in the backup,
        // composed.
        let composed = crate::folder_download::composed("Képernyőfotó.png");
        let decomposed: String = composed.replace('é', "e\u{301}").replace('ő', "o\u{30b}");
        assert_ne!(composed, decomposed);
        std::fs::write(dir.join(&decomposed), b"old").unwrap();

        let target = Folder(dst.clone());
        let listed = target.listing(Path::new("Desktop")).await.unwrap();
        assert_eq!(listed.get(&composed).map(|e| e.size), Some(3), "{listed:?}");

        let src = root.path().join("new.png");
        std::fs::write(&src, b"newer").unwrap();
        assert!(target
            .put(&src, &Path::new("Desktop").join(&composed), None)
            .await
            .is_ok());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1, "never a second file beside it: {names:?}");
        assert_eq!(std::fs::read(dir.join(&decomposed)).unwrap(), b"newer");
    }

    /// On a real share, read only: `SKYKEEP_SHARE_LIST=<mirror folder>|<folder under it, composed>`
    /// `cargo test -p quince-backup -- --ignored on_a_share_a_folder`. The folder is listed by
    /// its composed name, as the mirror asks for it, however the share spells it.
    #[tokio::test]
    #[ignore]
    async fn on_a_share_a_folder_is_found_by_its_composed_name() {
        let Some(spec) = std::env::var("SKYKEEP_SHARE_LIST").ok() else {
            return;
        };
        let (root, dir) = spec.split_once('|').unwrap();
        let dir = crate::folder_download::composed(dir);
        let listed = Folder(PathBuf::from(root))
            .listing(Path::new(&dir))
            .await
            .unwrap();
        assert!(!listed.is_empty(), "{dir} listed as empty");
    }

    #[tokio::test]
    async fn a_folder_gets_whole_dated_files_and_lists_them() {
        let root = tempfile::tempdir().unwrap();
        let (src, dst) = (root.path().join("src"), root.path().join("dst"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let file = src.join("a.jpg");
        std::fs::write(&file, vec![7u8; 3 * CHUNK + 5]).unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let target = Folder(dst.clone());
        assert!(target.check().await.is_ok());
        let dir = Path::new("Photos/2024/05");
        assert!(
            target.listing(dir).await.unwrap().is_empty(),
            "not there yet"
        );
        assert!(target
            .put(&file, &dir.join("a.jpg"), Some(when))
            .await
            .is_ok());
        let listed = target.listing(dir).await.unwrap();
        assert!(same(listed.get("a.jpg"), 3 * CHUNK as u64 + 5, Some(when)));
        assert!(!dst.join("Photos/2024/05/a.jpg.part").exists());

        // Gone from the source: nothing to copy, not the target's fault.
        assert!(matches!(
            target
                .put(&src.join("gone.jpg"), Path::new("gone.jpg"), None)
                .await,
            Err(Trouble::Source)
        ));
        assert!(Folder(root.path().join("unplugged")).check().await.is_err());
    }
}
