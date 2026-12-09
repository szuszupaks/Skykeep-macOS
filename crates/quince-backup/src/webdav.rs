//! A WebDAV server as a mirror's target: a Synology NAS (its WebDAV Server package), Nextcloud,
//! ownCloud, or any host that speaks it.
//!
//! - HTTPS only, the certificate checked. A NAS whose name points outside (its DDNS name) while
//!   the computer sits beside it is reached at its local address, still checked against its
//!   name: `local` sends the name's connections there.
//! - The client reaches that one server and nothing else, and follows no redirect.
//! - Each file goes up as `name.part` and is moved onto its name only once whole (MOVE), so a
//!   half file never sits under the real name. A `.part` a cut-off upload left is written over
//!   by the next try.
//! - Never deletes: there is no DELETE here, except the test's own probe ([`test`]).
//! - Dates: WebDAV gives no portable way to set one, so the server's own date says nothing and
//!   the size decides ([`crate::target::same`]).

use crate::target::{Entry, Target, Trouble, CHUNK};
use futures_util::future::BoxFuture;
use reqwest::{Method, StatusCode, Url};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The limit of every request but an upload.
const SHORT: Duration = Duration::from_secs(120);

/// How long an upload of `len` bytes may take in all: ten minutes for the server to answer,
/// plus the bytes at 2 MB/s (far below any speed limit offered), so only a stall ends it.
fn upload_time(len: u64) -> Duration {
    Duration::from_secs(600 + len / (2 * 1024 * 1024))
}

/// Where a WebDAV mirror is: the folder's address, the user, and (optionally) the server's
/// address on this network. The password is kept apart, in the system's keychain.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub url: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<String>,
}

impl Place {
    /// The keychain entry's name for this place's password.
    pub fn secret_name(&self) -> String {
        format!("webdav {} {}", self.user, self.url)
    }
}

pub struct WebDav {
    http: reqwest::Client,
    /// The folder, ending in `/`.
    base: Url,
    user: String,
    password: String,
    /// Folders known to be there this run: each made once.
    made: Mutex<HashSet<String>>,
}

impl WebDav {
    pub fn new(place: &Place, password: &str) -> Result<WebDav, String> {
        let mut base = Url::parse(place.url.trim())
            .map_err(|_| "That isn't a WebDAV address: it starts with https://.".to_string())?;
        if base.scheme() != "https" {
            return Err("Only an https:// WebDAV address is used: http would send the password unencrypted.".into());
        }
        let host = base
            .host_str()
            .ok_or("That isn't a WebDAV address: it starts with https://.")?
            .to_string();
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let mut http = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            // No read timeout for the whole client: after the last byte of a large upload a NAS
            // may take minutes to answer while it writes the file out (2026-11-19: an 8.5 GB
            // video failed at the old 120 s). Each request has its own limit instead.
            .connect_timeout(Duration::from_secs(10));
        if let Some(local) = place
            .local
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            let ip: IpAddr = local
                .parse()
                .map_err(|_| format!("That isn't an IP address: {local}"))?;
            let port = base.port_or_known_default().unwrap_or(443);
            http = http.resolve(&host, SocketAddr::new(ip, port));
        }
        Ok(WebDav {
            http: http.build().map_err(|e| e.to_string())?,
            base,
            user: place.user.clone(),
            password: password.to_string(),
            made: Mutex::new(HashSet::new()),
        })
    }

    /// The address of `rel` under the folder, each part encoded; a folder's ends in `/`.
    fn url(&self, rel: &Path, folder: bool) -> Url {
        let mut url = self.base.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .expect("an https address has a path");
            segments.pop_if_empty();
            for part in rel.iter() {
                segments.push(&part.to_string_lossy());
            }
            if folder {
                segments.push("");
            }
        }
        url
    }

    /// A request with the password, limited to two minutes in all (an upload sets its own).
    fn request(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        self.http
            .request(method, url)
            .basic_auth(&self.user, Some(&self.password))
            .timeout(SHORT)
    }

    async fn propfind(&self, url: Url, depth: &str) -> Result<(StatusCode, String), String> {
        let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/></d:prop></d:propfind>"#;
        let resp = self
            .request(Method::from_bytes(b"PROPFIND").expect("a method"), url)
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        Ok((status, text))
    }

    /// Why a request got no answer, with every cause underneath (\"error sending request\"
    /// alone says nothing: a timeout, a dropped connection and a refused TLS look the same).
    fn unreachable(&self, e: &reqwest::Error) -> String {
        let mut why = e.to_string();
        let mut cause = std::error::Error::source(e);
        while let Some(c) = cause {
            why.push_str(": ");
            why.push_str(&c.to_string());
            cause = c.source();
        }
        if e.is_timeout() {
            why.push_str(" (timed out)");
        }
        format!(
            "The WebDAV server isn't answering: {} ({why}).",
            self.base.host_str().unwrap_or_default()
        )
    }

    /// The server's no, in words, with the step it said it to. A write the server answers
    /// 405 is one this user may not make: Synology's WebDAV says so for a read-only folder
    /// (2026-11-19: every write 405 while reads worked, until the user could write).
    fn refused(&self, status: StatusCode, step: &str, writes: bool) -> String {
        match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                "The WebDAV server didn't accept the user name or password.".into()
            }
            StatusCode::METHOD_NOT_ALLOWED if writes => {
                "The WebDAV server doesn't let this user write to the folder: give the user read and write permission on it.".into()
            }
            StatusCode::INSUFFICIENT_STORAGE => "The WebDAV server is full.".into(),
            s => format!("The WebDAV server refused: {step} – {s}."),
        }
    }

    /// Every folder down to `dir` made, top first; one already there is fine.
    async fn make_folders(&self, dir: &Path) -> Result<(), String> {
        let mut at = std::path::PathBuf::new();
        for part in dir.iter() {
            at.push(part);
            let key = at.to_string_lossy().into_owned();
            if self.made.lock().map(|m| m.contains(&key)).unwrap_or(false) {
                continue;
            }
            let resp = self
                .request(
                    Method::from_bytes(b"MKCOL").expect("a method"),
                    self.url(&at, true),
                )
                .send()
                .await
                .map_err(|e| self.unreachable(&e))?;
            // 201 made; 405 already there.
            match resp.status() {
                StatusCode::CREATED | StatusCode::METHOD_NOT_ALLOWED => {}
                s => return Err(self.refused(s, "making a folder (MKCOL)", true)),
            }
            if let Ok(mut m) = self.made.lock() {
                m.insert(key);
            }
        }
        Ok(())
    }

    /// `src`'s bytes sent to `url`, paced, as one request of known length.
    async fn send_file(&self, src: &Path, url: Url) -> Result<(), Trouble> {
        use tokio::io::AsyncReadExt;
        let file = tokio::fs::File::open(src)
            .await
            .map_err(|_| Trouble::Source)?;
        let len = file.metadata().await.map_err(|_| Trouble::Source)?.len();
        let stream = futures_util::stream::unfold(file, |mut file| async move {
            let mut buf = vec![0u8; CHUNK];
            match file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    crate::pace::spend(n as u64).await;
                    Some((Ok::<_, std::io::Error>(buf), file))
                }
                Err(e) => Some((Err(e), file)),
            }
        });
        let resp = self
            .request(Method::PUT, url)
            .timeout(upload_time(len))
            .header("Content-Length", len)
            .body(reqwest::Body::wrap_stream(stream))
            .send()
            .await
            .map_err(|e| Trouble::Target(self.unreachable(&e)))?;
        match resp.status() {
            s if s.is_success() => Ok(()),
            s => Err(Trouble::Target(self.refused(s, "uploading (PUT)", true))),
        }
    }
}

impl Target for WebDav {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (status, _) = self.propfind(self.base.clone(), "0").await?;
            match status {
                StatusCode::MULTI_STATUS | StatusCode::OK => Ok(()),
                StatusCode::NOT_FOUND => Err(format!(
                    "The WebDAV folder isn't there: {}. Make it on the server first.",
                    self.base
                )),
                s => Err(self.refused(s, "reading the folder (PROPFIND)", false)),
            }
        })
    }

    fn listing<'a>(
        &'a self,
        dir: &'a Path,
    ) -> BoxFuture<'a, Result<HashMap<String, Entry>, String>> {
        Box::pin(async move {
            let (status, body) = self.propfind(self.url(dir, true), "1").await?;
            match status {
                StatusCode::MULTI_STATUS => Ok(files_in(&body)),
                // Not made yet: nothing in it.
                StatusCode::NOT_FOUND => Ok(HashMap::new()),
                s => Err(self.refused(s, "reading the folder (PROPFIND)", false)),
            }
        })
    }

    fn put<'a>(
        &'a self,
        src: &'a Path,
        rel: &'a Path,
        _modified: Option<SystemTime>,
    ) -> BoxFuture<'a, Result<(), Trouble>> {
        Box::pin(async move {
            if let Some(dir) = rel.parent() {
                self.make_folders(dir).await.map_err(Trouble::Target)?;
            }
            let mut part_name = rel.file_name().unwrap_or_default().to_os_string();
            part_name.push(".part");
            let part = rel.with_file_name(part_name);
            self.send_file(src, self.url(&part, false)).await?;
            let resp = self
                .request(
                    Method::from_bytes(b"MOVE").expect("a method"),
                    self.url(&part, false),
                )
                .header("Destination", self.url(rel, false).as_str())
                .header("Overwrite", "T")
                // Moving a large file may be a copy on the server's side.
                .timeout(upload_time(0))
                .send()
                .await
                .map_err(|e| Trouble::Target(self.unreachable(&e)))?;
            match resp.status() {
                s if s.is_success() => Ok(()),
                s => Err(Trouble::Target(self.refused(
                    s,
                    "naming the file (MOVE)",
                    true,
                ))),
            }
        })
    }

    /// Moved on the server into `bin`, its path kept: nothing sent again.
    fn trash<'a>(&'a self, rel: &'a Path, bin: &'a Path) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let to = bin.join(rel);
            if let Some(dir) = to.parent() {
                self.make_folders(dir).await?;
            }
            let resp = self
                .request(
                    Method::from_bytes(b"MOVE").expect("a method"),
                    self.url(rel, false),
                )
                .header("Destination", self.url(&to, false).as_str())
                .header("Overwrite", "F")
                .send()
                .await
                .map_err(|e| self.unreachable(&e))?;
            match resp.status() {
                s if s.is_success() => Ok(()),
                StatusCode::NOT_FOUND => Ok(()),
                s => Err(self.refused(s, "setting the file aside (MOVE)", true)),
            }
        })
    }
}

/// The files (not folders) a PROPFIND answer lists, by name (composed, NFC), with their size.
/// The first entry is the folder itself and is a collection, so it is left out with the rest.
fn files_in(body: &str) -> HashMap<String, Entry> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(body);
    reader.config_mut().trim_text(false);
    let mut out = HashMap::new();
    let (mut href, mut size, mut folder) = (String::new(), None::<u64>, false);
    // The element whose text is being read: "href", "size", or none.
    let mut field = "";
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref().to_ascii_lowercase().as_str() {
                "response" => {
                    href.clear();
                    size = None;
                    folder = false;
                }
                "href" => (field, text) = ("href", String::new()),
                "getcontentlength" => (field, text) = ("size", String::new()),
                "collection" => folder = true,
                _ => {}
            },
            Ok(Event::Empty(e)) if e.local_name().as_ref().eq_ignore_ascii_case("collection") => {
                folder = true
            }
            Ok(Event::Text(t)) if !field.is_empty() => text.push_str(&t.xml10_content()),
            // `&amp;` and the like arrive on their own.
            Ok(Event::GeneralRef(r)) if !field.is_empty() => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    text.push(c);
                } else {
                    text.push_str(match r.xml10_content().as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref().to_ascii_lowercase().as_str() {
                "href" => {
                    href = std::mem::take(&mut text);
                    field = "";
                }
                "getcontentlength" => {
                    size = text.trim().parse().ok();
                    field = "";
                }
                "response" if !folder => {
                    if let (Some(name), Some(size)) = (last_name(&href), size) {
                        out.insert(
                            name,
                            Entry {
                                size,
                                modified: None,
                            },
                        );
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// The last part of an href, decoded and composed.
fn last_name(href: &str) -> Option<String> {
    let last = href.trim().trim_end_matches('/').rsplit('/').next()?;
    let decoded = percent_encoding::percent_decode_str(last)
        .decode_utf8()
        .ok()?
        .into_owned();
    (!decoded.is_empty()).then(|| crate::folder_download::composed(&decoded))
}

/// A WebDAV place tried as the person adds it: the folder reachable with that password, a small
/// probe file written into it, seen in its listing, and deleted again (the one delete here, and
/// only of the probe's own name).
pub async fn test(place: &Place, password: &str) -> Result<(), String> {
    let dav = WebDav::new(place, password)?;
    dav.check().await?;
    let probe = Path::new(".skykeep-probe");
    let dir = tempfile_dir()?;
    let src = dir.join("probe");
    tokio::fs::write(&src, b"Skykeep")
        .await
        .map_err(|e| e.to_string())?;
    let put = dav.put(&src, probe, None).await;
    tokio::fs::remove_dir_all(&dir).await.ok();
    match put {
        Ok(()) => {}
        Err(Trouble::Target(e)) => return Err(e),
        Err(Trouble::Source) => return Err("The probe file couldn't be read back.".into()),
    }
    let seen = dav.listing(Path::new("")).await?;
    let ok = seen.get(".skykeep-probe").is_some_and(|e| e.size == 7);
    let _ = dav
        .request(Method::DELETE, dav.url(probe, false))
        .send()
        .await;
    if ok {
        Ok(())
    } else {
        Err(
            "The WebDAV server took the probe file but didn't list it. Check the folder's address."
                .into(),
        )
    }
}

fn tempfile_dir() -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("skykeep-webdav-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const LISTING: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
 <D:response><D:href>/backup/Photos/2024/05/</D:href><D:propstat><D:prop>
   <D:resourcetype><D:collection/></D:resourcetype></D:prop>
   <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
 <D:response><D:href>/backup/Photos/2024/05/IMG_0001.JPG</D:href><D:propstat><D:prop>
   <D:resourcetype/><D:getcontentlength>12345</D:getcontentlength></D:prop>
   <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
 <D:response><D:href>/backup/Photos/2024/05/K%C3%A9p%20egy.heic</D:href><D:propstat><D:prop>
   <D:resourcetype/><D:getcontentlength>7</D:getcontentlength></D:prop>
   <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
 <D:response><D:href>/backup/Photos/2024/05/Tom &amp; Jerry.png</D:href><D:propstat><D:prop>
   <D:resourcetype/><D:getcontentlength>3</D:getcontentlength></D:prop>
   <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
 <D:response><D:href>/backup/Photos/2024/05/Live/</D:href><D:propstat><D:prop>
   <D:resourcetype><D:collection/></D:resourcetype></D:prop>
   <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
</D:multistatus>"#;

    #[test]
    fn a_listing_gives_files_by_composed_name_and_leaves_folders_out() {
        let files = files_in(LISTING);
        assert_eq!(files.len(), 3, "{files:?}");
        assert_eq!(files["Tom & Jerry.png"].size, 3);
        assert_eq!(files["IMG_0001.JPG"].size, 12345);
        // A name sent decomposed (e + combining acute) is found composed.
        assert_eq!(
            files[&crate::folder_download::composed("Kép egy.heic")].size,
            7
        );
        assert!(files.values().all(|e| e.modified.is_none()));
    }

    #[test]
    fn only_https_and_a_real_ip_are_taken() {
        let place = |url: &str, local: Option<&str>| Place {
            url: url.into(),
            user: "u".into(),
            local: local.map(Into::into),
        };
        assert!(WebDav::new(&place("http://nas:5005/x", None), "p").is_err());
        assert!(WebDav::new(&place("https://nas:5006/x", Some("not-an-ip")), "p").is_err());
        let dav = WebDav::new(
            &place("https://nas:5006/Share/Skykeep", Some("192.168.1.10")),
            "p",
        )
        .unwrap();
        assert_eq!(
            dav.url(Path::new("Photos/2024/Kép egy.heic"), false)
                .as_str(),
            "https://nas:5006/Share/Skykeep/Photos/2024/K%C3%A9p%20egy.heic"
        );
        assert_eq!(
            dav.url(Path::new("Photos/2024"), true).as_str(),
            "https://nas:5006/Share/Skykeep/Photos/2024/"
        );
    }

    #[test]
    fn a_large_upload_has_time_enough() {
        // 8.5 GB: over an hour and a quarter, where 60 MB/s needs under three minutes.
        assert!(upload_time(8_552_995_317) > Duration::from_secs(4_000));
        assert_eq!(upload_time(0), Duration::from_secs(600));
    }

    #[test]
    fn a_write_refused_with_405_says_the_user_may_only_read() {
        let place = Place {
            url: "https://nas:5006/Share/Skykeep".into(),
            user: "u".into(),
            local: None,
        };
        let dav = WebDav::new(&place, "p").unwrap();
        let said = dav.refused(StatusCode::METHOD_NOT_ALLOWED, "uploading (PUT)", true);
        assert!(said.contains("doesn't let this user write"), "{said}");
        let said = dav.refused(
            StatusCode::METHOD_NOT_ALLOWED,
            "reading the folder (PROPFIND)",
            false,
        );
        assert!(said.contains("reading the folder (PROPFIND)"), "{said}");
    }

    /// The upload's steps against a stand-in server: folders made, the bytes sent to `.part`
    /// with the password, then moved onto the name. (Plain http here: the stand-in has no
    /// certificate, so the client is built by hand.)
    #[tokio::test]
    async fn a_file_goes_up_as_part_then_is_moved_onto_its_name() {
        let server = MockServer::start().await;
        Mock::given(method("MKCOL"))
            .respond_with(ResponseTemplate::new(201))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/base/Photos/2024/a.jpg.part"))
            .and(header("authorization", "Basic dTpw"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("MOVE"))
            .and(path("/base/Photos/2024/a.jpg.part"))
            .and(header(
                "destination",
                format!("{}/base/Photos/2024/a.jpg", server.uri()).as_str(),
            ))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;
        let dav = WebDav {
            http: reqwest::Client::new(),
            base: Url::parse(&format!("{}/base/", server.uri())).unwrap(),
            user: "u".into(),
            password: "p".into(),
            made: Mutex::new(HashSet::new()),
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.jpg");
        std::fs::write(&src, vec![1u8; 2 * CHUNK + 1]).unwrap();
        assert!(dav
            .put(&src, Path::new("Photos/2024/a.jpg"), None)
            .await
            .is_ok());
        let sent = server.received_requests().await.unwrap();
        let put = sent.iter().find(|r| r.method.as_str() == "PUT").unwrap();
        assert_eq!(put.body.len(), 2 * CHUNK + 1);
    }

    /// Set aside on the server: the bin's folders made, the file moved there, never over
    /// another; one already gone is fine.
    #[tokio::test]
    async fn a_file_is_set_aside_by_a_move_into_the_bin() {
        let server = MockServer::start().await;
        Mock::given(method("MKCOL"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;
        Mock::given(method("MOVE"))
            .and(path("/base/Photos/2024/a%202.jpg"))
            .and(header(
                "destination",
                format!(
                    "{}/base/.Skykeep-Kuka/d/Photos/2024/a%202.jpg",
                    server.uri()
                )
                .as_str(),
            ))
            .and(header("overwrite", "F"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("MOVE"))
            .and(path("/base/Photos/2024/gone.jpg"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let dav = WebDav {
            http: reqwest::Client::new(),
            base: Url::parse(&format!("{}/base/", server.uri())).unwrap(),
            user: "u".into(),
            password: "p".into(),
            made: Mutex::new(HashSet::new()),
        };
        let bin = Path::new(".Skykeep-Kuka/d");
        assert!(dav
            .trash(Path::new("Photos/2024/a 2.jpg"), bin)
            .await
            .is_ok());
        assert!(dav
            .trash(Path::new("Photos/2024/gone.jpg"), bin)
            .await
            .is_ok());
        let made: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.method.as_str() == "MKCOL")
            .map(|r| r.url.path().to_string())
            .collect();
        assert_eq!(
            made,
            [
                "/base/.Skykeep-Kuka/",
                "/base/.Skykeep-Kuka/d/",
                "/base/.Skykeep-Kuka/d/Photos/",
                "/base/.Skykeep-Kuka/d/Photos/2024/"
            ]
        );
    }
}
