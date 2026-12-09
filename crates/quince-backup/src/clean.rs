//! A mirror tidied, when the person asks: the photos the backup folder no longer holds (a photo
//! copied twice, then taken out of the backup) set aside on the mirror. A mirror pass never
//! does this; only these two steps, one after the other, each the person's click.
//!
//! - **First a look** ([`look`]): what is on the mirror under `Photos/` and not in the same
//!   folder of the backup. Nothing is touched; the window shows the list.
//! - **Then the bin** ([`trash`]): the list the look found, each file into the target's bin
//!   (Google Drive's own, kept 30 days), or into [`BIN`] at the top of a folder or a WebDAV
//!   server, its path kept. Never deleted for good.
//! - **Only `Photos/`.** iCloud Drive and its earlier versions are left: there the mirror may
//!   hold the only copy.
//! - **Guards.** Not with the backup folder away (its marker missing), not with no photos in
//!   it, not when fewer than half the mirror's photos are in it (more likely the backup
//!   folder is wrong than that so much is extra), not while the mirror is being copied to.
//!   A file back in the backup folder by the time it would go is left.

use crate::backup::Host;
use crate::mirror::Mirror;
use crate::target::Entry;
use futures_util::future::{AbortHandle, Abortable};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

/// The folder files are set aside in, at the top of a folder or WebDAV mirror.
pub const BIN: &str = ".Skykeep-Kuka";
/// Only the photos are tidied.
const PHOTOS: &str = "Photos";

/// A file on the mirror the backup folder no longer holds.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Extra {
    /// Under the mirror, `/` between parts.
    pub path: String,
    pub size: u64,
}

/// What a look found on one mirror.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Found {
    pub place: String,
    pub files: Vec<Extra>,
    pub bytes: u64,
    /// The photos on the mirror in all.
    pub on_mirror: usize,
}

/// How the look or the tidy-up is going.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Progress {
    pub running: bool,
    /// `looking` or `trashing`.
    pub step: String,
    pub place: String,
    pub total: usize,
    pub done: usize,
    pub bytes: u64,
    pub bytes_total: u64,
    /// Back in the backup folder by the time it would go: left.
    pub kept: usize,
    /// Where they went: the bin folder, or empty for Google Drive's own.
    pub bin: String,
    pub problem: Option<String>,
    pub cancelled: bool,
}

static STATE: LazyLock<Mutex<Progress>> = LazyLock::new(|| Mutex::new(Progress::default()));
static FOUND: Mutex<Option<Found>> = Mutex::new(None);
static STOP: Mutex<Option<AbortHandle>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Progress> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn progress() -> Progress {
    state().clone()
}

/// Stops the running look or tidy-up at once; what went to the bin stays there.
pub fn cancel() {
    state().cancelled = true;
    if let Some(stop) = STOP.lock().unwrap_or_else(PoisonError::into_inner).take() {
        stop.abort();
    }
}

/// What on the mirror `place` (its path, as the list keeps it) the backup folder no longer
/// holds. Touches nothing; [`trash`] then sets aside what this found.
pub async fn look<H: Host>(host: &H, place: String) -> Result<Found, String> {
    let mirror = mirror_at(host, &place).await?;
    let folder = backup_folder(host).await?;
    begin("looking", &place)?;
    FOUND.lock().unwrap_or_else(PoisonError::into_inner).take();
    let result = stoppable(find(host, &mirror, &folder)).await;
    let mut s = state();
    s.running = false;
    match result {
        Ok(found) => {
            *FOUND.lock().unwrap_or_else(PoisonError::into_inner) = Some(found.clone());
            Ok(found)
        }
        Err(e) => {
            if !s.cancelled {
                s.problem = Some(e.clone());
            }
            Err(e)
        }
    }
}

/// What the last [`look`] at `place` found, into the bin. Answers how it went; `Err` only
/// when it could not start.
pub async fn trash<H: Host>(host: &H, place: String) -> Result<Progress, String> {
    let found = FOUND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .filter(|f| f.place == place)
        .ok_or("Look at the mirror first.")?;
    let mirror = mirror_at(host, &place).await?;
    let folder = backup_folder(host).await?;
    begin("trashing", &place)?;
    let bin = PathBuf::from(BIN).join(jiff::Zoned::now().strftime("%Y-%m-%d %H.%M").to_string());
    {
        let mut s = state();
        s.total = found.files.len();
        s.bytes_total = found.bytes;
        s.bin = if mirror.gdrive.is_some() {
            String::new()
        } else {
            bin.display().to_string()
        };
    }
    let result = stoppable(set_aside(host, &mirror, &folder, &found, &bin)).await;
    FOUND.lock().unwrap_or_else(PoisonError::into_inner).take();
    let mut s = state();
    s.running = false;
    if let Err(e) = result {
        if !s.cancelled {
            s.problem = Some(e);
        }
    }
    Ok(s.clone())
}

fn begin(step: &str, place: &str) -> Result<(), String> {
    if crate::mirror::running() {
        return Err("The mirrors are being copied to now. Try again when that is done.".into());
    }
    let mut s = state();
    if s.running {
        return Err("A mirror is already being tidied.".into());
    }
    *s = Progress {
        running: true,
        step: step.into(),
        place: place.into(),
        ..Progress::default()
    };
    Ok(())
}

/// `work`, stopped at once by [`cancel`] (then `Ok` with nothing more done).
async fn stoppable<T: Default>(
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let (stop, registration) = AbortHandle::new_pair();
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(stop);
    let result = Abortable::new(work, registration)
        .await
        .unwrap_or_else(|_| Ok(T::default()));
    STOP.lock().unwrap_or_else(PoisonError::into_inner).take();
    result
}

async fn mirror_at<H: Host>(host: &H, place: &str) -> Result<Mirror, String> {
    crate::upload::places(host)
        .await
        .into_iter()
        .find(|m| m.path == place)
        .ok_or_else(|| "That place isn\u{2019}t in the mirror list any more.".into())
}

/// The backup folder, there and Skykeep's (its marker in it).
async fn backup_folder<H: Host>(host: &H) -> Result<PathBuf, String> {
    let folder = crate::backup::folder(host)
        .await
        .ok_or("Choose the backup folder first.")?;
    if !folder.join(crate::backup::MARKER).is_file() {
        return Err(format!(
            "The backup folder isn't there: {}. Connect its drive and try again.",
            folder.display()
        ));
    }
    Ok(folder)
}

async fn find<H: Host>(host: &H, mirror: &Mirror, folder: &Path) -> Result<Found, String> {
    let here = {
        let photos = folder.join(PHOTOS);
        tokio::task::spawn_blocking(move || folders(&photos))
            .await
            .unwrap_or_default()
    };
    if here.values().all(HashSet::is_empty) {
        return Err("The backup folder holds no photos: nothing is tidied.".into());
    }
    let target = crate::mirror::open(host, mirror).await?;
    target.check().await?;
    state().total = here.len();
    let mut found = Found {
        place: mirror.path.clone(),
        ..Found::default()
    };
    for (dir, names) in &here {
        let dir = Path::new(PHOTOS).join(dir);
        let there = target.listing(&dir).await?;
        let (on_mirror, extra) = extras_in(&dir, &there, names);
        found.on_mirror += on_mirror;
        found.bytes += extra.iter().map(|e| e.size).sum::<u64>();
        found.files.extend(extra);
        state().done += 1;
    }
    if too_many(found.on_mirror, found.files.len()) {
        return Err(format!(
            "{} of the {} photos on the mirror aren't in the backup folder: more likely the backup folder is the wrong one. Nothing is tidied.",
            found.files.len(),
            found.on_mirror
        ));
    }
    found.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

async fn set_aside<H: Host>(
    host: &H,
    mirror: &Mirror,
    folder: &Path,
    found: &Found,
    bin: &Path,
) -> Result<(), String> {
    use futures_util::stream::FuturesUnordered;
    use futures_util::StreamExt;
    let target = crate::mirror::open(host, mirror).await?;
    target.check().await?;
    let target = target.as_ref();
    let one = |file: &Extra| {
        let rel = PathBuf::from(&file.path);
        let size = file.size;
        let back = folder.join(&rel).exists();
        async move {
            if back {
                return (size, Ok(false));
            }
            (size, target.trash(&rel, bin).await.map(|()| true))
        }
    };
    let mut waiting = found.files.iter();
    let mut running = FuturesUnordered::new();
    loop {
        while running.len() < target.parallel().max(1) {
            match waiting.next() {
                Some(file) => running.push(one(file)),
                None => break,
            }
        }
        let Some((size, done)) = running.next().await else {
            return Ok(());
        };
        let mut s = state();
        match done {
            Ok(true) => {
                s.done += 1;
                s.bytes += size;
            }
            Ok(false) => s.kept += 1,
            Err(e) => {
                return Err(format!(
                    "The mirror's files couldn't be set aside: {} ({e})",
                    mirror.path
                ))
            }
        }
    }
}

/// Every folder under `photos` (relative to it, itself as ""), empty ones too, with the names
/// of the whole files in it, composed (NFC). Nothing hidden.
fn folders(photos: &Path) -> BTreeMap<PathBuf, HashSet<String>> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(photos.join(&dir)) else {
            continue;
        };
        let mut names = HashSet::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(dir.join(&name)),
                Ok(t) if t.is_file() => {
                    names.insert(crate::folder_download::composed(&name));
                }
                _ => {}
            }
        }
        out.insert(dir, names);
    }
    out
}

/// In one folder: how many files the mirror holds, and those of them the backup's same
/// folder (`here`) doesn't. Hidden files and `.part`s on the mirror aren't counted.
fn extras_in(
    dir: &Path,
    there: &HashMap<String, Entry>,
    here: &HashSet<String>,
) -> (usize, Vec<Extra>) {
    let mut on_mirror = 0;
    let mut out = Vec::new();
    for (name, entry) in there {
        if name.starts_with('.') || name.ends_with(".part") {
            continue;
        }
        on_mirror += 1;
        let name = crate::folder_download::composed(name);
        if !here.contains(&name) {
            out.push(Extra {
                path: dir.join(&name).to_string_lossy().into_owned(),
                size: entry.size,
            });
        }
    }
    (on_mirror, out)
}

/// More than half the mirror's photos missing from the backup: the backup is likelier wrong.
fn too_many(on_mirror: usize, extra: usize) -> bool {
    extra * 2 > on_mirror
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{Folder, Target};

    fn entry(size: u64) -> Entry {
        Entry {
            size,
            modified: None,
        }
    }

    #[test]
    fn only_what_the_backup_folder_lacks_is_extra() {
        let there: HashMap<String, Entry> = [
            ("IMG_1.JPG", 10),
            ("IMG_1 2.JPG", 10),
            (".DS_Store", 1),
            ("IMG_3.JPG.part", 5),
            // Decomposed on the mirror, composed in the backup: the same file.
            ("Ke\u{301}p.JPG", 7),
        ]
        .into_iter()
        .map(|(n, s)| (n.to_string(), entry(s)))
        .collect();
        let here: HashSet<String> = ["IMG_1.JPG", "Kép.JPG"].map(String::from).into();
        let (on_mirror, extra) = extras_in(Path::new("Photos/2023/05"), &there, &here);
        assert_eq!(on_mirror, 3);
        assert_eq!(
            extra,
            vec![Extra {
                path: "Photos/2023/05/IMG_1 2.JPG".into(),
                size: 10
            }]
        );
    }

    #[test]
    fn more_than_half_missing_is_refused() {
        assert!(!too_many(10, 5));
        assert!(too_many(10, 6));
        assert!(too_many(1, 1));
        assert!(!too_many(0, 0));
    }

    #[test]
    fn every_photo_folder_is_listed_empty_ones_too_hidden_ones_not() {
        let root = tempfile::tempdir().unwrap();
        let photos = root.path().join("Photos");
        std::fs::create_dir_all(photos.join("2023/05")).unwrap();
        std::fs::create_dir_all(photos.join("2024/01")).unwrap();
        std::fs::create_dir_all(photos.join(".hidden")).unwrap();
        std::fs::write(photos.join("2023/05/a.jpg"), b"a").unwrap();
        std::fs::write(photos.join("2023/05/.DS_Store"), b"x").unwrap();
        let found = folders(&photos);
        assert_eq!(
            found.keys().cloned().collect::<Vec<_>>(),
            ["", "2023", "2023/05", "2024", "2024/01"].map(PathBuf::from)
        );
        assert_eq!(
            found[Path::new("2023/05")],
            HashSet::from(["a.jpg".to_string()])
        );
        assert!(found[Path::new("2024/01")].is_empty());
    }

    #[tokio::test]
    async fn a_folder_mirror_sets_files_aside_in_its_bin_path_kept() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Photos/2023/05");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("IMG_1 2.JPG"), b"photo").unwrap();
        let target = Folder(root.path().to_path_buf());
        let bin = Path::new(BIN).join("2026-11-21 18.00");
        let rel = Path::new("Photos/2023/05/IMG_1 2.JPG");
        target.trash(rel, &bin).await.unwrap();
        assert!(!dir.join("IMG_1 2.JPG").exists());
        assert_eq!(
            std::fs::read(root.path().join(&bin).join(rel)).unwrap(),
            b"photo"
        );
        // Gone already: fine.
        assert!(target.trash(rel, &bin).await.is_ok());
        // The bin is hidden: a mirror pass and a look leave it.
        assert!(crate::mirror::list(root.path()).is_empty());
    }
}
