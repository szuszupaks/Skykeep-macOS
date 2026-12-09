//! A download sent on to one of the mirrors' places (a folder, a WebDAV server, Google Drive)
//! instead of staying on this computer: the files the window gathered in a folder of its own
//! ([`crate::download`], then any converting) put under a folder the person names on that
//! place, then the gathered folder cleared. One at a time; the window asks [`progress`].
//!
//! - **Through the mirror's own target,** signed in from the keychain the same way, at the
//!   speed limit that holds now.
//! - **Nothing written over.** A file already there of the same size (and date, where the
//!   place keeps dates) counts as done: sent again, a stopped upload goes on. A name taken by
//!   something else is numbered (`IMG_1 2.HEIC`).
//! - **Stopping.** [`cancel`] stops at once; what arrived stays, whole.

use crate::backup::Host;
use crate::mirror::{Mirror, Source};
use crate::target::{same, Entry, Trouble};
use futures_util::future::{AbortHandle, Abortable};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

/// How the upload is going.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Progress {
    pub running: bool,
    pub total: usize,
    /// Put there, or already there as it is.
    pub done: usize,
    pub bytes: u64,
    pub bytes_total: u64,
    /// Where: the place (as the mirror list shows it) and the folder on it.
    pub place: String,
    pub problem: Option<String>,
    pub cancelled: bool,
}

static STATE: LazyLock<Mutex<Progress>> = LazyLock::new(|| Mutex::new(Progress::default()));
static STOP: Mutex<Option<AbortHandle>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Progress> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How the last (or the running) upload is going.
pub fn progress() -> Progress {
    state().clone()
}

/// Stops the running upload at once.
pub fn cancel() {
    state().cancelled = true;
    if let Some(stop) = STOP.lock().unwrap_or_else(PoisonError::into_inner).take() {
        stop.abort();
    }
}

/// The places an upload may go: the mirrors in the list (on or off: the switch is for the
/// backup's copy).
pub async fn places<H: Host>(host: &H) -> Vec<Mirror> {
    let library = host.library().lock().await;
    crate::mirror::parse(
        library
            .state(crate::mirror::MIRRORS_KEY)
            .ok()
            .flatten()
            .as_deref(),
    )
}

/// The files under `from` put under `into` (a folder on it, `/` between parts) on the mirror
/// `place` (its path, as the list keeps it). Answers how it went; `Err` only when it could not
/// start. `from` is left for the caller to clear.
pub async fn run<H: Host>(
    host: &H,
    from: PathBuf,
    place: String,
    into: String,
) -> Result<Progress, String> {
    let into = clean(&into)?;
    let mirror = places(host)
        .await
        .into_iter()
        .find(|m| m.path == place)
        .ok_or("That place isn\u{2019}t in the mirror list any more.")?;
    {
        let mut s = state();
        if s.running {
            return Err("A download is already running.".into());
        }
        *s = Progress {
            running: true,
            place: format!("{}/{}", place.trim_end_matches('/'), into.display()),
            ..Progress::default()
        };
    }
    let (stop, registration) = AbortHandle::new_pair();
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(stop);
    let result = Abortable::new(send(host, &mirror, &from, &into), registration)
        .await
        .unwrap_or(Ok(()));
    STOP.lock().unwrap_or_else(PoisonError::into_inner).take();
    let mut s = state();
    s.running = false;
    if let Err(e) = result {
        if !s.cancelled {
            s.problem = Some(e);
        }
    }
    Ok(s.clone())
}

/// The folder on the place, made safe: parts without `..`, empty ones dropped.
fn clean(into: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = into
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return Err("Name a folder to put the files in.".into());
    }
    Ok(parts.iter().collect())
}

async fn send<H: Host>(host: &H, mirror: &Mirror, from: &Path, into: &Path) -> Result<(), String> {
    let target = crate::mirror::open(host, mirror).await?;
    target.check().await?;
    let files = {
        let from = from.to_path_buf();
        tokio::task::spawn_blocking(move || crate::mirror::list(&from))
            .await
            .unwrap_or_default()
    };
    {
        let mut s = state();
        s.total = files.len();
        s.bytes_total = files.iter().map(|f| f.size).sum();
    }
    let mut listed: HashMap<PathBuf, HashMap<String, Entry>> = HashMap::new();
    for file in &files {
        let rel = into.join(&file.rel);
        let dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
        if !listed.contains_key(&dir) {
            listed.insert(dir.clone(), target.listing(&dir).await?);
        }
        let there = listed.get_mut(&dir).expect("listed above");
        let Some(name) = free(there, file) else {
            count(file);
            continue;
        };
        match target
            .put(&from.join(&file.rel), &dir.join(&name), file.modified)
            .await
        {
            Ok(()) => {
                there.insert(
                    name,
                    Entry {
                        size: file.size,
                        modified: file.modified,
                    },
                );
                count(file);
            }
            // Gone from the gathered folder since it was listed: nothing to send.
            Err(Trouble::Source) => {}
            Err(Trouble::Target(e)) => {
                return Err(format!(
                    "The files couldn't be put there: {} ({e})",
                    mirror.path
                ))
            }
        }
    }
    Ok(())
}

fn count(file: &Source) {
    let mut s = state();
    s.done += 1;
    s.bytes += file.size;
}

/// The name to put `file` under in a folder holding `there`; `None` when it is there already
/// as it is. A name taken by something else is numbered, ignoring case.
fn free(there: &HashMap<String, Entry>, file: &Source) -> Option<String> {
    let name = file
        .rel
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let lower: HashMap<String, &Entry> = there
        .iter()
        .map(|(k, v)| (crate::folder_download::composed(k).to_lowercase(), v))
        .collect();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            name.clone()
        } else {
            format!("{stem} {n}{ext}")
        };
        match lower.get(&crate::folder_download::composed(&candidate).to_lowercase()) {
            None => return Some(candidate),
            Some(e) if same(Some(e), file.size, file.modified) => return None,
            Some(_) => n += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn source(name: &str, size: u64) -> Source {
        Source {
            rel: PathBuf::from("2026/11").join(name),
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        }
    }

    #[test]
    fn a_folder_name_is_made_safe() {
        assert_eq!(
            clean(" Letöltés / 2026 ").unwrap(),
            PathBuf::from("Letöltés/2026")
        );
        assert_eq!(clean("/a//b/").unwrap(), PathBuf::from("a/b"));
        assert!(clean("").is_err());
        assert!(clean("a/../b").is_err());
    }

    #[test]
    fn the_same_file_is_left_and_another_numbered() {
        let file = source("IMG_1.HEIC", 10);
        let mut there = HashMap::new();
        assert_eq!(free(&there, &file).as_deref(), Some("IMG_1.HEIC"));
        there.insert(
            "img_1.heic".to_string(),
            Entry {
                size: 10,
                modified: file.modified,
            },
        );
        assert_eq!(free(&there, &file), None, "already there as it is");
        there.insert(
            "img_1.heic".to_string(),
            Entry {
                size: 99,
                modified: None,
            },
        );
        assert_eq!(free(&there, &file).as_deref(), Some("IMG_1 2.HEIC"));
    }

    #[tokio::test]
    async fn files_go_whole_and_dated_into_the_named_folder() {
        use crate::target::{Folder, Target};
        let root = tempfile::tempdir().unwrap();
        let (from, place) = (root.path().join("from"), root.path().join("place"));
        std::fs::create_dir_all(from.join("2026/11")).unwrap();
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(from.join("2026/11/a.jpg"), b"photo").unwrap();
        let files = crate::mirror::list(&from);
        let target = Folder(place.clone());
        let into = clean("Letöltés").unwrap();
        for file in &files {
            let rel = into.join(&file.rel);
            let there = target.listing(rel.parent().unwrap()).await.unwrap();
            let name = free(&there, file).unwrap();
            target
                .put(
                    &from.join(&file.rel),
                    &rel.with_file_name(name),
                    file.modified,
                )
                .await
                .unwrap();
        }
        assert_eq!(
            std::fs::read(place.join("Letöltés/2026/11/a.jpg")).unwrap(),
            b"photo"
        );
    }
}
