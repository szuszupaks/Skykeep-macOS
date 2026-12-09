//! Mirrors: the backup folder copied as it is to further places (a NAS share, a second drive),
//! each at its own speed limit. Nothing is fetched from Apple for a mirror: the backup folder is
//! the source, so a mirror costs only the copy.
//!
//! - Same layout as the backup folder; a file is copied when it is missing on the mirror or
//!   another size or date, through a `.part` named only when whole, and dated as its source.
//! - Never deletes on the mirror.
//! - A mirror that isn't there (unplugged, the NAS offline) is left until the next pass; the
//!   others carry on. With the backup folder itself missing, every mirror waits.
//! - The list is kept in the library's state (`backup.mirrors`, JSON): no table of its own, the
//!   mirror's own files are its record.

use crate::backup::{self, Host};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

pub(crate) const MIRRORS_KEY: &str = "backup.mirrors";

/// One mirror: where, and its speed limit in megabytes a second (0: none).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mirror {
    /// A folder's path; for a server, its address (what the window shows, and the mirror's key).
    pub path: String,
    pub limit_mbps: u32,
    /// A WebDAV server instead of a folder; its password is in the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webdav: Option<crate::webdav::Place>,
    /// Google Drive instead of a folder; the sign-in is in the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gdrive: Option<crate::gdrive::Place>,
    /// Copied to only while on: the person's switch. A list saved before it had one is on.
    #[serde(default = "on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

/// How a mirror is: its files and bytes on it of all there are (as the pass goes, or as the
/// last one this run ended), and why it stopped, if it did.
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorStatus {
    pub path: String,
    /// Where on a WebDAV server, for a mirror there (so a list saved again keeps it).
    pub webdav: Option<crate::webdav::Place>,
    /// Google Drive's client, for a mirror there.
    pub gdrive: Option<crate::gdrive::Place>,
    pub limit_mbps: u32,
    pub running: bool,
    /// The person's switch: off, nothing is copied to it.
    pub enabled: bool,
    pub files: u64,
    pub bytes: u64,
    pub files_total: u64,
    pub bytes_total: u64,
    pub problem: Option<String>,
}

/// Something new in the backup folder (or the list changed): mirrored on the next pass.
static DUE: AtomicBool = AtomicBool::new(true);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Bumped when the list changes or backup is turned off: a mirror pass under way stops.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Each mirror's counts this run, by path.
static NOW: Mutex<Option<HashMap<String, MirrorStatus>>> = Mutex::new(None);

pub(crate) fn due() {
    DUE.store(true, Ordering::SeqCst);
}

pub(crate) fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// A pass under way stops at its next file.
pub(crate) fn stop() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn parse(stored: Option<&str>) -> Vec<Mirror> {
    stored
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}

/// The list, with each mirror's counts this run.
pub(crate) fn statuses(mirrors: &[Mirror]) -> Vec<MirrorStatus> {
    let now = NOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    mirrors
        .iter()
        .map(|m| {
            let mut s = now
                .as_ref()
                .and_then(|n| n.get(&m.path).cloned())
                .unwrap_or_default();
            s.path = m.path.clone();
            s.limit_mbps = m.limit_mbps;
            s.webdav = m.webdav.clone();
            s.gdrive = m.gdrive.clone();
            s.enabled = m.enabled;
            s
        })
        .collect()
}

fn update(path: &str, change: impl FnOnce(&mut MirrorStatus)) {
    let mut now = NOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    change(
        now.get_or_insert_with(HashMap::new)
            .entry(path.to_string())
            .or_default(),
    );
}

/// A mirror may be neither the backup folder nor inside it, nor hold it: a copy would copy
/// itself. Paths as the person chose them, compared whole components.
pub(crate) fn check(mirrors: &[Mirror], folder: Option<&Path>) -> Result<(), String> {
    for (i, m) in mirrors.iter().enumerate() {
        // A server is no folder of this computer: nothing to overlap, but listed once only.
        if m.webdav.is_some() || m.gdrive.is_some() {
            if mirrors[..i].iter().any(|o| o.path == m.path) {
                return Err("Two mirrors can't share a folder. Choose another folder.".into());
            }
            continue;
        }
        let path = Path::new(&m.path);
        if !path.is_absolute() {
            return Err("Choose a folder for the mirror.".into());
        }
        if let Some(folder) = folder {
            if path.starts_with(folder) || folder.starts_with(path) {
                return Err(
                    "A mirror can't be the backup folder, inside it, or hold it. Choose another folder."
                        .into(),
                );
            }
        }
        for other in &mirrors[..i] {
            let o = Path::new(&other.path);
            if path.starts_with(o) || o.starts_with(path) {
                return Err("Two mirrors can't share a folder. Choose another folder.".into());
            }
        }
    }
    Ok(())
}

/// One mirror pass, when due: every mirror brought up to the backup folder, one after another.
/// `limit` is the backup's own speed limit, given back to it after.
pub(crate) async fn run<H: Host>(host: &H, folder: &Path, mirrors: &[Mirror], limit: u32) {
    if mirrors.is_empty() || !DUE.swap(false, Ordering::SeqCst) {
        return;
    }
    let generation = GENERATION.load(Ordering::SeqCst);
    RUNNING.store(true, Ordering::SeqCst);
    let files = {
        let folder = folder.to_path_buf();
        tokio::task::spawn_blocking(move || list(&folder))
            .await
            .unwrap_or_default()
    };
    for mirror in mirrors {
        if GENERATION.load(Ordering::SeqCst) != generation {
            break;
        }
        // Switched off: left as it is, its last count and problem cleared.
        if !mirror.enabled {
            update(&mirror.path, |s| *s = MirrorStatus::default());
            continue;
        }
        crate::pace::set_limit(mirror.limit_mbps);
        let ended = one(host, folder, mirror, &files, generation).await;
        update(&mirror.path, |s| {
            s.running = false;
            s.problem = ended.err();
            if s.problem.is_some() {
                DUE.store(true, Ordering::SeqCst);
            }
        });
        host.tell(backup::status(host).await);
    }
    crate::pace::set_limit(limit);
    RUNNING.store(false, Ordering::SeqCst);
}

/// One mirror brought up to the backup folder's `files`.
async fn one<H: Host>(
    host: &H,
    folder: &Path,
    mirror: &Mirror,
    files: &[Source],
    generation: u64,
) -> Result<(), String> {
    use crate::target::{same, Trouble};
    let target = open(host, mirror).await?;
    update(&mirror.path, |s| {
        *s = MirrorStatus {
            running: true,
            files_total: files.len() as u64,
            bytes_total: files.iter().map(|f| f.size).sum(),
            ..MirrorStatus::default()
        };
    });
    target.check().await?;
    let mut shown = Instant::now();
    // First what is missing or different, the target read a folder at a time (one request each
    // on a server), in the order the files come: sorted, so each folder's files come together.
    // What is already there counts at once.
    let mut listed: Option<(PathBuf, HashMap<String, crate::target::Entry>)> = None;
    let mut todo: Vec<&Source> = Vec::new();
    for file in files {
        if GENERATION.load(Ordering::SeqCst) != generation {
            return Ok(());
        }
        let dir = file.rel.parent().unwrap_or(Path::new("")).to_path_buf();
        if listed.as_ref().is_none_or(|(d, _)| *d != dir) {
            listed = Some((dir.clone(), target.listing(&dir).await?));
        }
        let name = file.rel.file_name().unwrap_or_default().to_string_lossy();
        // A server may give names back composed (NFC): looked up both ways.
        let there = listed.as_ref().and_then(|(_, l)| {
            l.get(name.as_ref())
                .or_else(|| l.get(&crate::folder_download::composed(&name)))
        });
        if same(there, file.size, file.modified) {
            update(&mirror.path, |s| {
                s.files += 1;
                s.bytes += file.size;
            });
        } else {
            todo.push(file);
        }
        if shown.elapsed() > Duration::from_secs(1) {
            host.tell(backup::status(host).await);
            shown = Instant::now();
        }
    }
    // Then the copies, as many at once as the target takes well (a cloud several, a disk one);
    // the speed limit holds for all of them together.
    use futures_util::stream::FuturesUnordered;
    use futures_util::StreamExt;
    let at_once = target.parallel().max(1);
    let mut waiting = todo.into_iter();
    let mut running = FuturesUnordered::new();
    loop {
        while running.len() < at_once {
            match waiting.next() {
                Some(file) => running.push(put_one(target.as_ref(), folder, file, generation)),
                None => break,
            }
        }
        let Some((file, put)) = running.next().await else {
            break;
        };
        match put {
            Ok(true) => update(&mirror.path, |s| {
                s.files += 1;
                s.bytes += file.size;
            }),
            // Stopped (switched off, the list changed): the rest is left for next time.
            Ok(false) => return Ok(()),
            // Gone from the backup folder since it was listed: nothing to copy.
            Err(Trouble::Source) => {}
            Err(Trouble::Target(e)) => {
                return Err(format!(
                    "The mirror couldn't be written: {} ({e})",
                    mirror.path
                ))
            }
        }
        if shown.elapsed() > Duration::from_secs(1) {
            host.tell(backup::status(host).await);
            shown = Instant::now();
        }
    }
    Ok(())
}

/// The mirror's target: a folder, a WebDAV server or Google Drive, signed in from the keychain.
pub(crate) async fn open<H: Host>(
    host: &H,
    mirror: &Mirror,
) -> Result<Box<dyn crate::target::Target>, String> {
    use crate::target::Target;
    let target: Box<dyn Target> = match (&mirror.webdav, &mirror.gdrive) {
        (None, Some(place)) => {
            let (host2, name) = (host.clone(), place.secret_name());
            let kept = tokio::task::spawn_blocking(move || host2.secret(&name))
                .await
                .ok()
                .flatten()
                .ok_or(
                    "Google Drive's sign-in isn't in the keychain. Sign in to Google Drive again.",
                )?;
            Box::new(crate::gdrive::GDrive::new(place, &kept)?)
        }
        (None, None) => Box::new(crate::target::Folder(PathBuf::from(&mirror.path))),
        (Some(place), _) => {
            let (host2, name) = (host.clone(), place.secret_name());
            let password = tokio::task::spawn_blocking(move || host2.secret(&name))
                .await
                .ok()
                .flatten()
                .ok_or("The WebDAV password isn't in the keychain. Add the place again.")?;
            Box::new(crate::webdav::WebDav::new(place, &password)?)
        }
    };
    Ok(target)
}

/// One copy onto the target; `Ok(false)` when stopped before it began.
async fn put_one<'a>(
    target: &'a dyn crate::target::Target,
    folder: &'a Path,
    file: &'a Source,
    generation: u64,
) -> (&'a Source, Result<bool, crate::target::Trouble>) {
    if GENERATION.load(Ordering::SeqCst) != generation {
        return (file, Ok(false));
    }
    let put = target
        .put(&folder.join(&file.rel), &file.rel, file.modified)
        .await;
    (file, put.map(|()| true))
}

/// A file in the backup folder: its path under it, size and date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) rel: PathBuf,
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
}

/// Every whole file under `folder`: no `.part` (still arriving), nothing hidden, no links
/// followed.
pub(crate) fn list(folder: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(folder.join(&dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let text = name.to_string_lossy();
            if text.starts_with('.') || text.ends_with(".part") {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let rel = dir.join(&name);
            if kind.is_dir() {
                dirs.push(rel);
            } else if kind.is_file() {
                if let Ok(meta) = entry.metadata() {
                    out.push(Source {
                        rel,
                        size: meta.len(),
                        modified: meta.modified().ok(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{same, Folder, Target, CHUNK};

    fn mirror(path: &str) -> Mirror {
        Mirror {
            path: path.into(),
            limit_mbps: 0,
            webdav: None,
            gdrive: None,
            enabled: true,
        }
    }

    /// On a real network share: `SKYKEEP_MIRROR_TEST_DIR=/Volumes/<share>/<empty folder>
    /// cargo test -p quince-backup -- --ignored on_a_share`. Files keep their date there too.
    #[tokio::test]
    #[ignore]
    async fn on_a_share_a_copy_keeps_its_date() {
        let Some(share) = std::env::var_os("SKYKEEP_MIRROR_TEST_DIR").map(PathBuf::from) else {
            return;
        };
        let local = tempfile::tempdir().unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let target = Folder(share);
        let dir = Path::new("Photos/2023/11");
        for (name, len) in [("small.jpg", 10), ("big.mov", 5 * CHUNK + 3)] {
            let src = local.path().join(name);
            std::fs::write(&src, vec![1u8; len]).unwrap();
            assert!(target.put(&src, &dir.join(name), Some(when)).await.is_ok());
            let listed = target.listing(dir).await.unwrap();
            assert!(
                same(listed.get(name), len as u64, Some(when)),
                "{name} dated as its source"
            );
        }
    }

    #[test]
    fn a_mirror_never_overlaps_the_backup_or_another_mirror() {
        let folder = Path::new("/Volumes/USB/Backup");
        assert!(check(&[mirror("/Volumes/NAS/Backup")], Some(folder)).is_ok());
        assert!(check(&[mirror("/Volumes/USB/Backup")], Some(folder)).is_err());
        assert!(check(&[mirror("/Volumes/USB/Backup/Photos")], Some(folder)).is_err());
        assert!(check(&[mirror("/Volumes/USB")], Some(folder)).is_err());
        // A sibling whose name only starts the same is a different folder.
        assert!(check(&[mirror("/Volumes/USB/Backup 2")], Some(folder)).is_ok());
        assert!(check(&[mirror("/a/b"), mirror("/a/b/c")], None).is_err());
        assert!(check(&[mirror("relative")], None).is_err());
    }

    #[test]
    fn the_list_survives_a_round_trip_and_bad_text_is_no_mirrors() {
        let list = vec![
            Mirror {
                path: "/Volumes/NAS".into(),
                limit_mbps: 60,
                webdav: None,
                gdrive: None,
                enabled: true,
            },
            Mirror {
                path: "https://nas:5006/Share/Skykeep".into(),
                limit_mbps: 60,
                webdav: Some(crate::webdav::Place {
                    url: "https://nas:5006/Share/Skykeep".into(),
                    user: "u".into(),
                    local: Some("192.168.1.10".into()),
                }),
                gdrive: None,
                enabled: false,
            },
        ];
        // A list saved before WebDAV (no `webdav` field) still reads.
        assert_eq!(
            parse(Some(r#"[{"path":"/Volumes/NAS","limitMbps":60}]"#)),
            list[..1]
        );
        let text = serde_json::to_string(&list).unwrap();
        assert_eq!(parse(Some(&text)), list);
        assert!(parse(Some("not json")).is_empty());
        assert!(parse(None).is_empty());
    }

    #[tokio::test]
    async fn a_mirror_gets_whole_dated_files_skips_parts_and_never_deletes() {
        let root = tempfile::tempdir().unwrap();
        let (src, dst) = (root.path().join("src"), root.path().join("dst"));
        std::fs::create_dir_all(src.join("Photos/2024/05")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("Photos/2024/05/a.jpg"), vec![7u8; 3 * CHUNK + 5]).unwrap();
        std::fs::write(src.join("Photos/2024/05/b.jpg.part"), b"half").unwrap();
        std::fs::write(src.join(".DS_Store"), b"x").unwrap();
        std::fs::write(dst.join("only-here.txt"), b"keep me").unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(src.join("Photos/2024/05/a.jpg"))
            .unwrap()
            .set_modified(when)
            .unwrap();

        let files = list(&src);
        assert_eq!(files.len(), 1, "{files:?}");
        let file = &files[0];
        let target = Folder(dst.clone());
        let dir = file.rel.parent().unwrap();
        assert!(!same(
            target.listing(dir).await.unwrap().get("a.jpg"),
            file.size,
            file.modified
        ));
        assert!(target
            .put(&src.join(&file.rel), &file.rel, file.modified)
            .await
            .is_ok());
        assert!(
            same(
                target.listing(dir).await.unwrap().get("a.jpg"),
                file.size,
                file.modified
            ),
            "copied whole and dated"
        );
        let dest = dst.join(&file.rel);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 3 * CHUNK + 5);
        assert!(!dest.with_file_name("a.jpg.part").exists());
        assert!(dst.join("only-here.txt").exists(), "never deletes");
    }
}
