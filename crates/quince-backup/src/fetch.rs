//! Files from iCloud streamed to disk whole or not at all. Moved from the desktop app
//! (photos.rs, main.rs) to be shared with the Mac app.

/// Why a file from iCloud didn't arrive: Apple's answer when it gave one, or the disk's
/// trouble, so a caller can tell one photo's problem from an outage.
#[derive(Debug)]
pub struct Fetch {
    /// The HTTP status Apple answered with; `None` when the connection broke or never formed.
    pub status: Option<u16>,
    /// The disk refused the write (full, gone, not ours to write).
    pub disk: Option<std::io::ErrorKind>,
    pub message: String,
}

impl From<Fetch> for String {
    fn from(f: Fetch) -> String {
        f.message
    }
}

pub fn disk(e: &std::io::Error) -> Fetch {
    Fetch {
        status: None,
        disk: Some(e.kind()),
        message: e.to_string(),
    }
}

/// A file from iCloud written to `path`, which must not exist: streamed into a `.part` beside
/// it (a large video never sits in memory) and named only once whole, so a broken download
/// leaves no half file under the real name. Answers how many bytes it holds.
pub async fn stream_to_new_file(
    http: &reqwest::Client,
    url: &str,
    path: &std::path::Path,
) -> Result<u64, Fetch> {
    stream(http, url, path, false).await
}

/// [`stream_to_new_file`], held to the backup's speed limit ([`crate::pace`]) as it arrives.
pub async fn stream_to_new_file_paced(
    http: &reqwest::Client,
    url: &str,
    path: &std::path::Path,
) -> Result<u64, Fetch> {
    stream(http, url, path, true).await
}

async fn stream(
    http: &reqwest::Client,
    url: &str,
    path: &std::path::Path,
    paced: bool,
) -> Result<u64, Fetch> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let part = part_of(path);
    let response = http.get(url).send().await.map_err(|e| Fetch {
        status: e.status().map(|s| s.as_u16()),
        disk: None,
        message: format!("iCloud did not send the file: {e}"),
    })?;
    if let Err(e) = response.error_for_status_ref() {
        return Err(Fetch {
            status: e.status().map(|s| s.as_u16()),
            disk: None,
            message: format!("iCloud did not send the file: {e}"),
        });
    }
    // A file of its own, never one already there (nor a link left in its place).
    let mut out = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .await
        .map_err(|e| disk(&e))?;
    let mut body = response.bytes_stream();
    let mut len = 0u64;
    let written: Result<(), Fetch> = async {
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| Fetch {
                status: None,
                disk: None,
                message: format!("The download broke off: {e}"),
            })?;
            len += chunk.len() as u64;
            out.write_all(&chunk).await.map_err(|e| disk(&e))?;
            if paced {
                crate::pace::spend(chunk.len() as u64).await;
            }
        }
        out.flush().await.map_err(|e| disk(&e))
    }
    .await;
    if let Err(e) = written {
        tokio::fs::remove_file(&part).await.ok();
        return Err(e);
    }
    drop(out);
    move_into_place(&part, path).await.map_err(|e| disk(&e))?;
    Ok(len)
}

/// Where a download of `path` is written until whole: `name.ext.part` beside it.
pub fn part_of(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension(format!(
        "{}.part",
        path.extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default()
    ))
}

/// A file just written renamed to its own name, waiting while Windows holds it — the virus
/// scanner looks at each new file as it is closed, and a rename meanwhile is refused
/// (quince_core::files). Off the async threads: the wait is a sleep.
pub async fn move_into_place(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || quince_core::files::rename(&from, &to))
        .await
        .map_err(std::io::Error::other)?
}
