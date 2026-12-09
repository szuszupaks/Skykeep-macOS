//! What the person chose, saved into a folder they pick, apart from the backup: photos (a few
//! from the grid, a month, a year, an album — [`run`]) or iCloud Drive files and folders
//! ([`run_drive`]). One download at a time; the window asks [`progress`] how far it has got.
//!
//! iCloud Drive is [`crate::folder_download`]'s own download (any size, safe names, whole files,
//! resumed into the same folder from its journal), into the chosen folder. Photos:
//!
//! - **The original, as captured,** and a Live Photo's video beside it — the backup's own files.
//! - **Where it goes.** By the day it was taken, `<year>/<month>/` ([`Layout::YearMonth`]),
//!   the backup's layout without its `Photos/`; or all in the folder itself ([`Layout::Flat`]).
//!   Nothing already there is written over: a name taken is numbered (`IMG_1 2.HEIC`), the
//!   same way the backup numbers one, and every file is checked to sit directly in its folder.
//! - **From the backup first.** A photo already in the backup, its files there whole (the size
//!   recorded), is copied from the backup drive: no internet, at the disk's speed. Any other
//!   comes from iCloud, the backup's way: links looked up a round at a time, a refused (expired)
//!   link asked for again, the speed limit kept.
//! - **Again, on into the same folder.** A file already there for a photo, of its size, is
//!   taken as it is: a download stopped part way, asked for again, goes on where it stopped.
//! - **Stopping.** [`cancel`] stops at once: what is arriving is dropped (its `.part` cleared
//!   the next time), what arrived stays, dated the day it was taken.

use crate::backup::{copy_round, dated, year_month, Host, Names, Outcome, ROUND, TRIES};
use futures_util::future::{AbortHandle, Abortable};
use quince_core::backup::{Copied, ORIGINAL, PHOTOS};
use quince_core::photos::Photo;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

/// How the downloaded files are laid out in the chosen folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Layout {
    /// `<year>/<month>/`, by the day each was taken (the backup's layout).
    YearMonth,
    /// All in the chosen folder itself.
    Flat,
}

impl Layout {
    fn dir_of(self) -> fn(i64) -> String {
        match self {
            Layout::YearMonth => year_month,
            Layout::Flat => |_| String::new(),
        }
    }
}

/// How the download is going.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Progress {
    pub running: bool,
    /// Photos asked for (a burst's photos counted each), or Drive files found.
    pub total: usize,
    /// Photos or files saved (from the backup or from iCloud).
    pub done: usize,
    /// Of those, copied from the backup drive.
    pub from_backup: usize,
    /// Photos iCloud has no file of any more, or kept refusing; Drive files that didn't arrive.
    pub failed: usize,
    /// Bytes saved.
    pub bytes: u64,
    /// Bytes in all, once known (Drive); 0 for photos, whose sizes are learnt as they come.
    pub bytes_total: u64,
    /// Photos left out: another photo asked for shows the same original (an asset made twice
    /// of one file, as an import done twice leaves), so it came once.
    pub duplicates: usize,
    /// Where it goes.
    pub into: Option<PathBuf>,
    /// Why it stopped before the end (offline, the disk full, …); `None` when it finished or
    /// was cancelled.
    pub problem: Option<String>,
    pub cancelled: bool,
    /// The photos' own files saved (or found already there), in full: what the window may
    /// convert (JPEG, a smaller size). Not a Live Photo's video; not Drive files.
    pub saved: Vec<PathBuf>,
}

static STATE: LazyLock<Mutex<Progress>> = LazyLock::new(|| Mutex::new(Progress::default()));
static STOP: Mutex<Option<AbortHandle>> = Mutex::new(None);
static DRIVE_STOP: Mutex<Option<crate::folder_download::Stop>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Progress> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How the last (or the running) download is going.
pub fn progress() -> Progress {
    state().clone()
}

/// Stops the running download at once.
pub fn cancel() {
    state().cancelled = true;
    if let Some(stop) = STOP.lock().unwrap_or_else(PoisonError::into_inner).take() {
        stop.abort();
    }
    if let Some(stop) = DRIVE_STOP
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        stop.stop();
    }
}

/// A download begun into `into`, unless one is running or the folder is not there.
fn begin(into: &Path) -> Result<(), String> {
    if !into.is_dir() {
        return Err("The folder to save into isn\u{2019}t there.".into());
    }
    let mut s = state();
    if s.running {
        return Err("A download is already running.".into());
    }
    *s = Progress {
        running: true,
        into: Some(into.to_path_buf()),
        ..Progress::default()
    };
    Ok(())
}

/// The download ended: why, when it stopped short on its own.
fn finish(result: Result<(), String>) -> Progress {
    let mut s = state();
    s.running = false;
    if let Err(e) = result {
        if !s.cancelled {
            s.problem = Some(e);
        }
    }
    s.clone()
}

/// The first time this photo, or another showing the same original, comes up.
fn first(ids: &mut HashSet<String>, masters: &mut HashSet<String>, id: &str, master: &str) -> bool {
    if !ids.insert(id.to_string()) {
        return false;
    }
    master.is_empty() || masters.insert(master.to_string())
}

/// Saves the photos `ids` into `into` (a folder the person chose, so theirs to write). Answers
/// how it went; `Err` only when it could not start (no such folder, one already running).
pub async fn run<H: Host>(
    host: &H,
    ids: Vec<String>,
    into: PathBuf,
    layout: Layout,
) -> Result<Progress, String> {
    begin(&into)?;
    Ok(finish(save(host, ids, &into, layout).await))
}

/// Saves the iCloud Drive items `ids` (files and folders, by `drivewsid`) into `into`: each
/// file as a file there, each folder as a folder with everything in it. The same choice asked
/// for again goes on into what it saved then (`journal`, a folder of the app's own data).
pub async fn run_drive<H: Host>(
    host: &H,
    ids: Vec<String>,
    into: PathBuf,
    journal: PathBuf,
) -> Result<Progress, String> {
    begin(&into)?;
    Ok(finish(save_drive(host, ids, &into, journal).await))
}

async fn save_drive<H: Host>(
    host: &H,
    ids: Vec<String>,
    into: &Path,
    journal: PathBuf,
) -> Result<(), String> {
    use crate::folder_download as fd;
    let items = {
        let library = host.library().lock().await;
        let mut items = Vec::new();
        for id in &ids {
            if let Some(item) = library.drive_item(id).map_err(|e| e.to_string())? {
                items.push(item);
            }
        }
        items
    };
    if items.is_empty() {
        return Err("Those items are no longer in iCloud Drive.".into());
    }
    let title = match items.as_slice() {
        [one] => one.name.clone(),
        many => format!("{} items", many.len()),
    };
    let ((http, drivews, params), docws) = host.drive().await?;
    let drive = fd::Drive {
        http,
        drivews,
        docws,
        params,
        retry_after: std::time::Duration::from_secs(1),
        free_space: fd::free_space,
        room_every: fd::ROOM_EVERY,
        paced: true,
    };
    let stop = fd::Stop::default();
    {
        if state().cancelled {
            return Ok(());
        }
        *DRIVE_STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(stop.clone());
    }
    let counting: fd::Emit = Arc::new(|e: fd::DownloadEvent| {
        let mut s = state();
        match e.state {
            "found" | "planned" => {
                s.total = usize::try_from(e.sent).unwrap_or(usize::MAX);
                s.bytes_total = e.total;
            }
            "done" if !e.folder => {
                s.done += 1;
                s.bytes += e.total;
            }
            "failed" => s.failed += 1,
            _ => {}
        }
    });
    let journal = fd::Journal::new(journal);
    let request = fd::Request {
        batch: "download",
        title: &title,
        items,
        into,
        journal: Some(&journal),
        backup: None,
    };
    let report = fd::run(&drive, request, counting, &stop).await;
    DRIVE_STOP
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let report = report?;
    match report.problem {
        Some(problem) if !report.cancelled => Err(problem),
        _ => Ok(()),
    }
}

async fn save<H: Host>(
    host: &H,
    ids: Vec<String>,
    into: &Path,
    layout: Layout,
) -> Result<(), String> {
    let (photos, recorded) = {
        let library = host.library().lock().await;
        let (mut ids_seen, mut masters_seen) = (HashSet::new(), HashSet::new());
        let asked = library.photos_by_ids(&ids).map_err(|e| e.to_string())?;
        let mut duplicates = 0;
        let photos: Vec<Photo> = asked
            .into_iter()
            .filter(|p| {
                let new = !ids_seen.contains(&p.id);
                let keep = first(&mut ids_seen, &mut masters_seen, &p.id, &p.master);
                if new && !keep {
                    duplicates += 1;
                }
                keep
            })
            .collect();
        state().duplicates = duplicates;
        let recorded = library.backup_files().map_err(|e| e.to_string())?;
        (photos, recorded)
    };
    state().total = photos.len();
    let dir_of = layout.dir_of();
    let taken = Arc::new(Mutex::new(Names::new(HashSet::new())));

    // From the backup drive: every photo whose recorded files are there whole.
    let backup = crate::backup::folder(host).await.filter(|f| f.is_dir());
    let mut in_backup: HashMap<String, Vec<Copied>> = HashMap::new();
    if backup.is_some() {
        for c in recorded.into_iter().filter(|c| c.source == PHOTOS) {
            in_backup.entry(c.item.clone()).or_default().push(c);
        }
    }
    let mut from_icloud = Vec::new();
    for photo in photos {
        if state().cancelled {
            return Ok(());
        }
        let local = backup
            .as_deref()
            .zip(in_backup.get(&photo.id))
            .filter(|(root, files)| whole_in(root, files));
        match local {
            Some((root, files)) => {
                let bytes =
                    copy_from_backup(root, files, into, &dir_of(photo.taken_at), &taken).await?;
                dated_all(&bytes.1, photo.taken_at).await;
                let mut s = state();
                s.done += 1;
                s.from_backup += 1;
                s.bytes += bytes.0;
                // The original is copied first (copy_from_backup).
                s.saved.extend(bytes.1.first().cloned());
            }
            None => from_icloud.push(photo),
        }
    }

    // From iCloud, a round at a time, a photo whose link was refused tried again.
    let mut tries: HashMap<String, u8> = HashMap::new();
    while !from_icloud.is_empty() {
        let round: Vec<Photo> = from_icloud.drain(..from_icloud.len().min(ROUND)).collect();
        let by_id: HashMap<String, Photo> =
            round.iter().map(|p| (p.id.clone(), p.clone())).collect();
        let (stop, registration) = AbortHandle::new_pair();
        {
            if state().cancelled {
                return Ok(());
            }
            *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(stop);
        }
        let work = copy_round(host, into, round, &taken, dir_of);
        let Ok(outcomes) = Abortable::new(work, registration).await else {
            return Ok(()); // cancelled
        };
        for (id, outcome) in outcomes? {
            let mut s = state();
            match outcome {
                Outcome::Copied(files) => {
                    s.done += 1;
                    s.bytes += files.iter().map(|f| f.size.max(0) as u64).sum::<u64>();
                    s.saved.extend(
                        files
                            .iter()
                            .filter(|f| f.part == ORIGINAL)
                            .map(|f| into.join(&f.path)),
                    );
                }
                Outcome::Refreshed => {
                    let n = tries.entry(id.clone()).or_default();
                    *n += 1;
                    match by_id.get(&id) {
                        Some(photo) if *n < TRIES => from_icloud.push(photo.clone()),
                        _ => s.failed += 1,
                    }
                }
                Outcome::Skipped => s.failed += 1,
            }
        }
    }
    STOP.lock().unwrap_or_else(PoisonError::into_inner).take();
    Ok(())
}

/// Every recorded file of the photo is in the backup, of the size recorded.
fn whole_in(root: &Path, files: &[Copied]) -> bool {
    !files.is_empty()
        && files.iter().any(|c| c.part == ORIGINAL)
        && files.iter().all(|c| {
            std::fs::metadata(root.join(&c.path))
                .map(|m| m.len() as i64)
                .ok()
                == Some(c.size)
        })
}

/// A photo's files copied from the backup into `dir` under `into`: each under its name in the
/// backup, or numbered when that is taken; one already there of its size taken as it is.
/// Answers the bytes copied and the files' paths.
async fn copy_from_backup(
    root: &Path,
    files: &[Copied],
    into: &Path,
    dir: &str,
    taken: &Arc<Mutex<Names>>,
) -> Result<(u64, Vec<PathBuf>), String> {
    // The original first, so a Live Photo's video takes the name beside it.
    let mut files = files.to_vec();
    files.sort_by_key(|c| c.part != ORIGINAL);
    let folder = if dir.is_empty() {
        into.to_path_buf()
    } else {
        into.join(dir)
    };
    let mut bytes = 0;
    let mut paths = Vec::new();
    for c in files {
        let source = root.join(&c.path);
        let name = Path::new(&c.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size = c.size.max(0) as u64;
        let (rel, there) = {
            let mut names = taken.lock().unwrap_or_else(PoisonError::into_inner);
            match names.adopt(into, dir, &name, size) {
                Some(rel) => (rel, true),
                None => (names.reserve(into, dir, &name), false),
            }
        };
        if there {
            paths.push(into.join(rel));
            continue;
        }
        let path = into.join(&rel);
        if !crate::saving::directly_in(&folder, &path) {
            continue;
        }
        let (from, to, folder) = (source.clone(), path.clone(), folder.clone());
        tokio::task::spawn_blocking(move || -> std::io::Result<u64> {
            std::fs::create_dir_all(&folder)?;
            let part = crate::fetch::part_of(&to);
            let _ = std::fs::remove_file(&part);
            let n = std::fs::copy(&from, &part)?;
            std::fs::rename(&part, &to)?;
            Ok(n)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| trouble(&e, into))?;
        bytes += size;
        paths.push(path);
    }
    Ok((bytes, paths))
}

async fn dated_all(paths: &[PathBuf], taken_at: i64) {
    for p in paths {
        dated(p, taken_at).await;
    }
}

/// The disk's trouble, in words a person can act on.
fn trouble(e: &std::io::Error, into: &Path) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => format!(
            "The drive is full. Free up space on it, or choose another folder. ({})",
            into.display()
        ),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => format!(
            "Skykeep can\u{2019}t write to {}. Choose another folder.",
            into.display()
        ),
        _ => format!("A photo couldn\u{2019}t be copied: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same photo asked twice comes once; two photos of one original come once, and that
    /// one is counted as left out; a photo without a known original is never merged.
    #[test]
    fn a_photo_showing_the_same_original_comes_once() {
        let (mut ids, mut masters) = (HashSet::new(), HashSet::new());
        assert!(first(&mut ids, &mut masters, "a", "M1"));
        assert!(!first(&mut ids, &mut masters, "a", "M1"));
        assert!(!first(&mut ids, &mut masters, "b", "M1"));
        assert!(first(&mut ids, &mut masters, "c", "M2"));
        assert!(first(&mut ids, &mut masters, "d", ""));
        assert!(first(&mut ids, &mut masters, "e", ""));
    }

    fn copied(item: &str, part: &str, path: &str, size: i64) -> Copied {
        Copied {
            source: PHOTOS.into(),
            item: item.into(),
            part: part.into(),
            path: path.into(),
            size,
            version: None,
        }
    }

    /// A photo in the backup is copied from it, by year and month or all in one folder; one
    /// already there is taken as it is (a download asked for again goes on), another file of
    /// the same name is left alone and the photo numbered beside it.
    #[tokio::test]
    async fn a_photo_in_the_backup_is_copied_from_it() {
        let backup = tempfile::tempdir().unwrap();
        let month = backup.path().join("Photos/2026/11");
        std::fs::create_dir_all(&month).unwrap();
        std::fs::write(month.join("IMG_1.HEIC"), b"photo").unwrap();
        std::fs::write(month.join("IMG_1.MOV"), b"video!").unwrap();
        let files = vec![
            copied(
                "a",
                quince_core::backup::LIVE,
                "Photos/2026/11/IMG_1.MOV",
                6,
            ),
            copied("a", ORIGINAL, "Photos/2026/11/IMG_1.HEIC", 5),
        ];
        assert!(whole_in(backup.path(), &files));

        let into = tempfile::tempdir().unwrap();
        let taken = Arc::new(Mutex::new(Names::new(HashSet::new())));
        let (bytes, paths) =
            copy_from_backup(backup.path(), &files, into.path(), "2026/11", &taken)
                .await
                .unwrap();
        assert_eq!(bytes, 11);
        assert_eq!(paths[0], into.path().join("2026/11/IMG_1.HEIC"));
        assert_eq!(std::fs::read(&paths[1]).unwrap(), b"video!");
        assert!(!crate::fetch::part_of(&paths[0]).exists());

        // Again, into the same folder: taken as it is, nothing numbered.
        let taken = Arc::new(Mutex::new(Names::new(HashSet::new())));
        let (bytes, again) =
            copy_from_backup(backup.path(), &files, into.path(), "2026/11", &taken)
                .await
                .unwrap();
        assert_eq!((bytes, again), (0, paths));

        // All in one folder, where another file has the name already.
        let flat = tempfile::tempdir().unwrap();
        std::fs::write(flat.path().join("IMG_1.HEIC"), b"someone else's").unwrap();
        let taken = Arc::new(Mutex::new(Names::new(HashSet::new())));
        let (_, paths) = copy_from_backup(backup.path(), &files, flat.path(), "", &taken)
            .await
            .unwrap();
        assert_eq!(paths[0], flat.path().join("IMG_1 2.HEIC"));
        assert_eq!(
            std::fs::read(flat.path().join("IMG_1.HEIC")).unwrap(),
            b"someone else's"
        );
    }

    /// A photo whose backup file is gone or another size comes from iCloud instead.
    #[test]
    fn a_backup_file_not_whole_is_not_used() {
        let backup = tempfile::tempdir().unwrap();
        std::fs::write(backup.path().join("IMG_2.JPG"), b"half").unwrap();
        assert!(!whole_in(
            backup.path(),
            &[copied("b", ORIGINAL, "IMG_2.JPG", 9)]
        ));
        assert!(!whole_in(
            backup.path(),
            &[copied("b", ORIGINAL, "missing.JPG", 4)]
        ));
        assert!(!whole_in(backup.path(), &[]));
    }

    /// One download at a time, into a folder that is there; Cancel is remembered, and a
    /// problem is kept only when it wasn't cancelled.
    #[test]
    fn one_download_at_a_time() {
        let into = tempfile::tempdir().unwrap();
        assert!(begin(&into.path().join("missing")).is_err());
        begin(into.path()).unwrap();
        assert!(begin(into.path()).is_err());
        assert!(progress().running);
        cancel();
        let end = finish(Err("offline".into()));
        assert!(!end.running && end.cancelled && end.problem.is_none());
        begin(into.path()).unwrap();
        let end = finish(Err("offline".into()));
        assert_eq!(end.problem.as_deref(), Some("offline"));
        assert!(!end.cancelled);
    }

    #[test]
    fn the_layouts_folders() {
        assert!(Layout::YearMonth.dir_of()(1_752_580_800).ends_with("2025/07"));
        assert!(!Layout::YearMonth.dir_of()(1_752_580_800).starts_with("Photos"));
        assert_eq!(Layout::Flat.dir_of()(1_752_580_800), "");
    }
}
