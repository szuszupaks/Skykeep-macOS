//! Google Drive as a mirror's target, and the sign-in that opens it.
//!
//! - Sign-in: Google's flow for desktop apps. The system browser opens Google's page; Google
//!   sends the answer to a one-off listener on 127.0.0.1; PKCE (S256) and a `state` tie the
//!   answer to this request. What is kept is the refresh token, in the system's keychain.
//! - Scope `drive.file` only (Google: non-sensitive): the app sees only what it made itself.
//!   So it keeps its copy in a folder of its own, `Skykeep`, at the top of My Drive, found again
//!   by name each run (with `drive.file` only the app's own folder answers to the name).
//! - Uploads are resumable, in 8 MiB parts, each spent from the speed limit; a dropped
//!   connection asks Google how far it got and carries on from there.
//! - Dates are kept (`modifiedTime`), so the date and size decide as on a disk.
//! - Never deletes: there is no delete here.
//!
//! Google's rules, checked in its documentation (2026-11-19): a project left in "Testing"
//! gets refresh tokens that end after 7 days; "In production" ones don't.

use crate::target::{Entry, Target, Trouble};
use base64::Engine as _;
use futures_util::future::BoxFuture;
use reqwest::{Method, StatusCode};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

pub const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3";
const FOLDER: &str = "application/vnd.google-apps.folder";
/// The folder the copy is kept in, at the top of My Drive.
pub const ROOT_NAME: &str = "Skykeep";
/// A resumable upload's part: Google asks for multiples of 256 KiB.
const PART: usize = 8 * 1024 * 1024;
/// Up to this size a file goes up in one request (Google: up to 5 MB); larger ones resumably.
const SMALL: u64 = 5 * 1024 * 1024;
/// Uploads at once: each small file waits mostly on a round trip, not on the line
/// (2026-11-19: one at a time, a 2 MB photo took 2.5 s).
const AT_ONCE: usize = 4;

/// The OAuth client the person made in Google Cloud ("Desktop app"). Its secret is not one
/// for a desktop app (Google: public clients), but it is kept with the token all the same.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub client_id: String,
}

impl Place {
    /// The keychain entry holding `client secret \n refresh token`.
    pub fn secret_name(&self) -> String {
        format!("gdrive {}", self.client_id)
    }
}

/// Where Google is: the real addresses, or a stand-in's in tests.
#[derive(Clone)]
struct Ends {
    auth: String,
    token: String,
    api: String,
    upload: String,
}

impl Default for Ends {
    fn default() -> Self {
        Ends {
            auth: AUTH.into(),
            token: TOKEN.into(),
            api: API.into(),
            upload: UPLOAD.into(),
        }
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(!cfg!(test))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

fn random_text(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

// ── Sign-in ──────────────────────────────────────────────────────────────────────────────────

/// A sign-in under way: the page to open in the browser, and what the answer is checked by.
pub struct SignIn {
    pub url: String,
    listener: tokio::net::TcpListener,
    redirect: String,
    verifier: String,
    state: String,
}

/// The first half of signing in: a listener on 127.0.0.1 and Google's page to open.
pub async fn begin(place: &Place) -> Result<SignIn, String> {
    begin_at(place, &Ends::default()).await
}

async fn begin_at(place: &Place, ends: &Ends) -> Result<SignIn, String> {
    use sha2::Digest;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Couldn't wait for Google's answer on this Mac: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = random_text(48);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()));
    let state = random_text(24);
    let mut url = reqwest::Url::parse(&ends.auth).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("client_id", place.client_id.trim())
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    Ok(SignIn {
        url: url.to_string(),
        listener,
        redirect,
        verifier,
        state,
    })
}

/// The second half: Google's answer taken (within five minutes), the code exchanged, and the
/// refresh token given back for the keychain.
pub async fn finish(place: &Place, secret: &str, pending: SignIn) -> Result<String, String> {
    finish_at(place, secret, pending, &Ends::default()).await
}

async fn finish_at(
    place: &Place,
    secret: &str,
    pending: SignIn,
    ends: &Ends,
) -> Result<String, String> {
    let code = tokio::time::timeout(Duration::from_secs(300), answer(&pending))
        .await
        .map_err(|_| {
            "Google's sign-in wasn't finished in five minutes. Try again.".to_string()
        })??;
    let mut form = vec![
        ("client_id", place.client_id.trim().to_string()),
        ("code", code),
        ("code_verifier", pending.verifier.clone()),
        ("grant_type", "authorization_code".into()),
        ("redirect_uri", pending.redirect.clone()),
    ];
    if !secret.trim().is_empty() {
        form.push(("client_secret", secret.trim().to_string()));
    }
    let resp = client()?
        .post(&ends.token)
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("Google didn't answer: {e}"))?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Google refused the sign-in: {}",
            body["error_description"]
                .as_str()
                .or(body["error"].as_str())
                .unwrap_or(status.as_str())
        ));
    }
    body["refresh_token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Google gave no lasting access. Try signing in again.".into())
}

/// The browser's one request to the listener: the code, if the `state` is ours.
async fn answer(pending: &SignIn) -> Result<String, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        let (mut stream, _) = pending.listener.accept().await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let target = request
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("/");
        let url =
            reqwest::Url::parse(&format!("http://127.0.0.1{target}")).map_err(|e| e.to_string())?;
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        // A browser's own request (a favicon) carries none of it: waited past.
        if !q.contains_key("code") && !q.contains_key("error") {
            let _ = stream
                // Closed, and said so: a browser (or client) that kept the connection for its
                // next request would send Google's answer into one already gone.
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            continue;
        }
        let ok = q.get("state") == Some(&pending.state) && q.contains_key("code");
        let page = if ok {
            "Skykeep: a Google Drive bejelentkezés kész. Visszatérhetsz az appba. / Signed in to Google Drive. You can return to Skykeep."
        } else {
            "Skykeep: a bejelentkezés nem sikerült. / The sign-in didn't work."
        };
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        let _ = stream.write_all(reply.as_bytes()).await;
        if let Some(e) = q.get("error") {
            return Err(format!("Google's sign-in was not given: {e}"));
        }
        if q.get("state") != Some(&pending.state) {
            return Err("Google's answer didn't match this sign-in. Try again.".into());
        }
        return Ok(q["code"].clone());
    }
}

// ── The target ───────────────────────────────────────────────────────────────────────────────

pub struct GDrive {
    http: reqwest::Client,
    ends: Ends,
    client_id: String,
    secret: String,
    refresh: String,
    access: Mutex<Option<(String, Instant)>>,
    /// Folder ids by path under the Skykeep folder ("" is the Skykeep folder itself).
    folders: tokio::sync::Mutex<HashMap<PathBuf, String>>,
    /// File ids as listed, by (folder, composed name): a file there is updated, not doubled.
    files: Mutex<HashMap<(PathBuf, String), String>>,
}

impl GDrive {
    /// From what the keychain keeps: `client secret \n refresh token`.
    pub fn new(place: &Place, kept: &str) -> Result<GDrive, String> {
        let (secret, refresh) = kept.split_once('\n').unwrap_or(("", kept));
        if refresh.trim().is_empty() {
            return Err("Sign in to Google Drive again.".into());
        }
        Ok(GDrive {
            http: client()?,
            ends: Ends::default(),
            client_id: place.client_id.trim().to_string(),
            secret: secret.trim().to_string(),
            refresh: refresh.trim().to_string(),
            access: Mutex::new(None),
            folders: tokio::sync::Mutex::new(HashMap::new()),
            files: Mutex::new(HashMap::new()),
        })
    }

    /// An access token, fresh enough: asked for again a minute before it ends.
    async fn token(&self) -> Result<String, String> {
        if let Some((t, until)) = self.access.lock().ok().and_then(|a| a.clone()) {
            if Instant::now() + Duration::from_secs(60) < until {
                return Ok(t);
            }
        }
        let mut form = vec![
            ("client_id", self.client_id.clone()),
            ("refresh_token", self.refresh.clone()),
            ("grant_type", "refresh_token".to_string()),
        ];
        if !self.secret.is_empty() {
            form.push(("client_secret", self.secret.clone()));
        }
        let resp = self
            .http
            .post(&self.ends.token)
            .form(&form)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| unreachable(&e))?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            return Err(if body["error"] == "invalid_grant" {
                "Google Drive's sign-in has ended (revoked, unused for six months, or a project left in Testing). Sign in to Google Drive again.".into()
            } else {
                format!("Google refused the access: {}", body["error"])
            });
        }
        let t = body["access_token"]
            .as_str()
            .ok_or("Google gave no access.")?
            .to_string();
        let secs = body["expires_in"].as_u64().unwrap_or(3000);
        if let Ok(mut a) = self.access.lock() {
            *a = Some((t.clone(), Instant::now() + Duration::from_secs(secs)));
        }
        Ok(t)
    }

    async fn call(&self, method: Method, url: &str) -> Result<reqwest::RequestBuilder, String> {
        Ok(self
            .http
            .request(method, url)
            .bearer_auth(self.token().await?)
            .timeout(Duration::from_secs(120)))
    }

    /// Every item of one query, page after page.
    async fn query(&self, q: &str) -> Result<Vec<serde_json::Value>, String> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let mut req = self
                .call(Method::GET, &format!("{}/files", self.ends.api))
                .await?
                .query(&[
                    ("q", q),
                    (
                        "fields",
                        "nextPageToken,files(id,name,mimeType,size,modifiedTime)",
                    ),
                    ("pageSize", "1000"),
                    ("spaces", "drive"),
                ]);
            if let Some(p) = &page {
                req = req.query(&[("pageToken", p.as_str())]);
            }
            let resp = req.send().await.map_err(|e| unreachable(&e))?;
            let status = resp.status();
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            if !status.is_success() {
                return Err(refused(status, &body, "listing a folder"));
            }
            out.extend(body["files"].as_array().cloned().unwrap_or_default());
            match body["nextPageToken"].as_str() {
                Some(p) => page = Some(p.to_string()),
                None => return Ok(out),
            }
        }
    }

    /// The id of the folder at `rel` under Skykeep's own; made when `make` and missing.
    async fn folder(&self, rel: &Path, make: bool) -> Result<Option<String>, String> {
        let mut known = self.folders.lock().await;
        if let Some(id) = known.get(rel) {
            return Ok(Some(id.clone()));
        }
        // From the top: Skykeep's own folder, then each part below it.
        let mut at = PathBuf::new();
        let mut parent: Option<String> = None;
        let parts: Vec<String> = std::iter::once(String::new())
            .chain(rel.iter().map(|p| p.to_string_lossy().into_owned()))
            .collect();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                at.push(part);
            }
            if let Some(id) = known.get(&at) {
                parent = Some(id.clone());
                continue;
            }
            let (name, inside) = if i == 0 {
                (ROOT_NAME.to_string(), "root".to_string())
            } else {
                (part.clone(), parent.clone().unwrap_or_default())
            };
            let q = format!(
                "name = '{}' and '{}' in parents and mimeType = '{FOLDER}' and trashed = false",
                quoted(&name),
                quoted(&inside)
            );
            let found = self.query(&q).await?;
            let id = match found.first().and_then(|f| f["id"].as_str()) {
                Some(id) => id.to_string(),
                None if make => self.make_folder(&name, &inside).await?,
                None => return Ok(None),
            };
            known.insert(at.clone(), id.clone());
            parent = Some(id);
        }
        Ok(parent)
    }

    async fn make_folder(&self, name: &str, inside: &str) -> Result<String, String> {
        let resp = self
            .call(Method::POST, &format!("{}/files", self.ends.api))
            .await?
            .query(&[("fields", "id")])
            .json(&serde_json::json!({ "name": name, "mimeType": FOLDER, "parents": [inside] }))
            .send()
            .await
            .map_err(|e| unreachable(&e))?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            return Err(refused(status, &body, "making a folder"));
        }
        body["id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "Google made the folder but gave no id.".into())
    }

    /// A resumable upload of `src`: a new file in `parent`, or a new version of `existing`.
    async fn upload(
        &self,
        src: &Path,
        name: &str,
        parent: &str,
        existing: Option<&str>,
        modified: Option<SystemTime>,
    ) -> Result<(), Trouble> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let target = Trouble::Target;
        let mut file = tokio::fs::File::open(src)
            .await
            .map_err(|_| Trouble::Source)?;
        let len = file.metadata().await.map_err(|_| Trouble::Source)?.len();
        if len <= SMALL {
            return self
                .upload_small(&mut file, len, name, parent, existing, modified)
                .await;
        }
        let mut meta = serde_json::Map::new();
        if let Some(t) = modified.and_then(rfc3339) {
            meta.insert("modifiedTime".into(), t.into());
        }
        let (method, url) = match existing {
            Some(id) => (Method::PATCH, format!("{}/files/{id}", self.ends.upload)),
            None => {
                meta.insert("name".into(), name.into());
                meta.insert("parents".into(), serde_json::json!([parent]));
                (Method::POST, format!("{}/files", self.ends.upload))
            }
        };
        let resp = self
            .call(method, &url)
            .await
            .map_err(target)?
            .query(&[("uploadType", "resumable"), ("fields", "id")])
            .header("X-Upload-Content-Length", len)
            .json(&serde_json::Value::Object(meta))
            .send()
            .await
            .map_err(|e| target(unreachable(&e)))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            return Err(target(refused(status, &body, "starting an upload")));
        }
        let session = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| target("Google gave no upload address.".into()))?
            .to_string();

        let mut sent: u64 = 0;
        let mut tries = 0;
        let mut buf = vec![0u8; PART];
        loop {
            let want = ((len - sent) as usize).min(PART);
            file.seek(std::io::SeekFrom::Start(sent))
                .await
                .map_err(|_| Trouble::Source)?;
            file.read_exact(&mut buf[..want])
                .await
                .map_err(|_| Trouble::Source)?;
            crate::pace::spend(want as u64).await;
            let range = if len == 0 {
                "bytes */0".to_string()
            } else {
                format!("bytes {sent}-{}/{len}", sent + want as u64 - 1)
            };
            let put = self
                .http
                .put(&session)
                .timeout(Duration::from_secs(600))
                .header("Content-Range", range)
                .body(buf[..want].to_vec())
                .send()
                .await;
            let resp = match put {
                Ok(r) => r,
                // A dropped part: Google is asked how far it got, and the rest goes from there.
                Err(e) => {
                    tries += 1;
                    if tries > 3 {
                        return Err(target(unreachable(&e)));
                    }
                    sent = self.how_far(&session, len).await.map_err(target)?;
                    continue;
                }
            };
            match resp.status().as_u16() {
                200 | 201 => return Ok(()),
                // Part taken: Google says up to which byte it has.
                308 => {
                    sent = resp
                        .headers()
                        .get("range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|r| r.rsplit('-').next())
                        .and_then(|n| n.parse::<u64>().ok())
                        .map_or(0, |last| last + 1);
                    tries = 0;
                }
                s if s >= 500 => {
                    tries += 1;
                    if tries > 3 {
                        return Err(target(format!("Google's servers kept failing ({s}).")));
                    }
                    tokio::time::sleep(Duration::from_secs(2 * tries)).await;
                    sent = self.how_far(&session, len).await.map_err(target)?;
                }
                _ => {
                    let status = resp.status();
                    let body: serde_json::Value = resp.json().await.unwrap_or_default();
                    return Err(target(refused(status, &body, "uploading")));
                }
            }
        }
    }

    /// A small file in one request: its details and its bytes together (`multipart`).
    async fn upload_small(
        &self,
        file: &mut tokio::fs::File,
        len: u64,
        name: &str,
        parent: &str,
        existing: Option<&str>,
        modified: Option<SystemTime>,
    ) -> Result<(), Trouble> {
        use tokio::io::AsyncReadExt;
        let mut bytes = Vec::with_capacity(len as usize);
        file.read_to_end(&mut bytes)
            .await
            .map_err(|_| Trouble::Source)?;
        crate::pace::spend(bytes.len() as u64).await;
        let mut meta = serde_json::Map::new();
        if let Some(t) = modified.and_then(rfc3339) {
            meta.insert("modifiedTime".into(), t.into());
        }
        let (method, url) = match existing {
            Some(id) => (Method::PATCH, format!("{}/files/{id}", self.ends.upload)),
            None => {
                meta.insert("name".into(), name.into());
                meta.insert("parents".into(), serde_json::json!([parent]));
                (Method::POST, format!("{}/files", self.ends.upload))
            }
        };
        let boundary = format!("skykeep-{}", random_text(12));
        let mut body = Vec::with_capacity(bytes.len() + 512);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n",
                serde_json::Value::Object(meta)
            )
            .as_bytes(),
        );
        body.extend_from_slice(&bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let resp = self
            .call(method, &url)
            .await
            .map_err(Trouble::Target)?
            .query(&[("uploadType", "multipart"), ("fields", "id")])
            .header(
                "Content-Type",
                format!("multipart/related; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .map_err(|e| Trouble::Target(unreachable(&e)))?;
        if resp.status().is_success() {
            return Ok(());
        }
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        Err(Trouble::Target(refused(status, &body, "uploading")))
    }

    /// How many bytes of an upload Google has (`bytes */len`).
    async fn how_far(&self, session: &str, len: u64) -> Result<u64, String> {
        let resp = self
            .http
            .put(session)
            .timeout(Duration::from_secs(60))
            .header("Content-Range", format!("bytes */{len}"))
            .send()
            .await
            .map_err(|e| unreachable(&e))?;
        Ok(resp
            .headers()
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|r| r.rsplit('-').next())
            .and_then(|n| n.parse::<u64>().ok())
            .map_or(0, |last| last + 1))
    }
}

impl Target for GDrive {
    fn parallel(&self) -> usize {
        AT_ONCE
    }

    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.folder(Path::new(""), true).await.map(|_| ()) })
    }

    fn listing<'a>(
        &'a self,
        dir: &'a Path,
    ) -> BoxFuture<'a, Result<HashMap<String, Entry>, String>> {
        Box::pin(async move {
            let Some(id) = self.folder(dir, false).await? else {
                return Ok(HashMap::new());
            };
            let q = format!(
                "'{}' in parents and trashed = false and mimeType != '{FOLDER}'",
                quoted(&id)
            );
            let found = self.query(&q).await?;
            let mut out = HashMap::new();
            let mut ids = self.files.lock().map_err(|e| e.to_string())?;
            for f in found {
                let (Some(name), Some(file_id)) = (f["name"].as_str(), f["id"].as_str()) else {
                    continue;
                };
                let name = crate::folder_download::composed(name);
                let size = f["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                let modified = f["modifiedTime"]
                    .as_str()
                    .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                    .map(SystemTime::from);
                ids.insert((dir.to_path_buf(), name.clone()), file_id.to_string());
                out.insert(name, Entry { size, modified });
            }
            Ok(out)
        })
    }

    fn put<'a>(
        &'a self,
        src: &'a Path,
        rel: &'a Path,
        modified: Option<SystemTime>,
    ) -> BoxFuture<'a, Result<(), Trouble>> {
        Box::pin(async move {
            let dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
            let name = rel
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let parent = self
                .folder(&dir, true)
                .await
                .map_err(Trouble::Target)?
                .ok_or_else(|| Trouble::Target("Google Drive's folder couldn't be made.".into()))?;
            let existing = self.files.lock().ok().and_then(|f| {
                f.get(&(dir, crate::folder_download::composed(&name)))
                    .cloned()
            });
            self.upload(src, &name, &parent, existing.as_deref(), modified)
                .await
        })
    }

    /// Into Google Drive's own bin (kept there 30 days); `bin` is not needed.
    fn trash<'a>(&'a self, rel: &'a Path, _bin: &'a Path) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
            let name = crate::folder_download::composed(
                &rel.file_name().unwrap_or_default().to_string_lossy(),
            );
            let key = (dir.clone(), name);
            let known = |files: &Mutex<HashMap<(PathBuf, String), String>>| {
                files.lock().ok().and_then(|f| f.get(&key).cloned())
            };
            let id = match known(&self.files) {
                Some(id) => Some(id),
                None => {
                    self.listing(&dir).await?;
                    known(&self.files)
                }
            };
            // Not there (any more): nothing to set aside.
            let Some(id) = id else { return Ok(()) };
            let resp = self
                .call(Method::PATCH, &format!("{}/files/{}", self.ends.api, id))
                .await?
                .query(&[("fields", "id")])
                .json(&serde_json::json!({ "trashed": true }))
                .send()
                .await
                .map_err(|e| unreachable(&e))?;
            let status = resp.status();
            if status.is_success() || status == StatusCode::NOT_FOUND {
                if let Ok(mut f) = self.files.lock() {
                    f.remove(&key);
                }
                return Ok(());
            }
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            Err(refused(status, &body, "moving a file to the bin"))
        })
    }
}

/// A value inside a Drive query's quotes.
fn quoted(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn rfc3339(t: SystemTime) -> Option<String> {
    jiff::Timestamp::try_from(t).ok().map(|t| t.to_string())
}

fn unreachable(e: &reqwest::Error) -> String {
    let mut why = e.to_string();
    let mut cause = std::error::Error::source(e);
    while let Some(c) = cause {
        why.push_str(": ");
        why.push_str(&c.to_string());
        cause = c.source();
    }
    format!("Google Drive isn't answering ({why}).")
}

fn refused(status: StatusCode, body: &serde_json::Value, step: &str) -> String {
    let said = body["error"]["message"].as_str().unwrap_or(status.as_str());
    match status {
        StatusCode::UNAUTHORIZED => {
            "Google Drive's sign-in has ended. Sign in to Google Drive again.".into()
        }
        StatusCode::FORBIDDEN
            if said.contains("storageQuotaExceeded") || said.contains("quota") =>
        {
            "Google Drive is full.".into()
        }
        _ => format!("Google Drive refused: {step} – {said}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn drive(server: &MockServer) -> GDrive {
        let mut d = GDrive::new(
            &Place {
                client_id: "id.apps.googleusercontent.com".into(),
            },
            "secret\nrefresh-1",
        )
        .unwrap();
        d.ends = Ends {
            auth: format!("{}/auth", server.uri()),
            token: format!("{}/token", server.uri()),
            api: format!("{}/drive/v3", server.uri()),
            upload: format!("{}/upload/drive/v3", server.uri()),
        };
        d
    }

    #[test]
    fn query_values_are_quoted_and_dates_are_rfc3339() {
        assert_eq!(quoted("Tom's \\ folder"), "Tom\\'s \\\\ folder");
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(rfc3339(t).unwrap(), "2023-11-14T22:13:20Z");
    }

    #[tokio::test]
    async fn sign_in_takes_googles_answer_and_trades_the_code_with_pkce() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=the-code"))
            .and(body_string_contains("code_verifier="))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "access_token": "a", "refresh_token": "r-1", "expires_in": 3599 }),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let ends = Ends {
            auth: format!("{}/auth", server.uri()),
            token: format!("{}/token", server.uri()),
            api: String::new(),
            upload: String::new(),
        };
        let place = Place {
            client_id: "id".into(),
        };
        let pending = begin_at(&place, &ends).await.unwrap();
        assert!(pending.url.contains("code_challenge_method=S256"));
        assert!(pending.url.contains("drive.file"));
        let (redirect, state) = (pending.redirect.clone(), pending.state.clone());
        // The browser: a favicon first (waited past), then Google's answer.
        let browser = tokio::spawn(async move {
            let http = reqwest::Client::new();
            let _ = http.get(format!("{redirect}/favicon.ico")).send().await;
            http.get(format!("{redirect}/?state={state}&code=the-code"))
                .send()
                .await
                .unwrap()
                .status()
        });
        let token = finish_at(&place, "", pending, &ends).await.unwrap();
        assert_eq!(token, "r-1");
        assert_eq!(browser.await.unwrap(), 200);
    }

    #[tokio::test]
    async fn an_answer_for_another_sign_in_is_refused() {
        let ends = Ends::default();
        let place = Place {
            client_id: "id".into(),
        };
        let pending = begin_at(&place, &ends).await.unwrap();
        let redirect = pending.redirect.clone();
        tokio::spawn(async move {
            let _ = reqwest::get(format!("{redirect}/?state=not-ours&code=x")).await;
        });
        assert!(finish_at(&place, "", pending, &ends).await.is_err());
    }

    /// A file new to Drive: the Skykeep folder found, the month's folders made, the upload in
    /// parts (308 between them), dated.
    #[tokio::test]
    async fn a_new_file_goes_up_in_parts_into_folders_made_for_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "access_token": "acc", "expires_in": 3599 }),
                ),
            )
            .mount(&server)
            .await;
        // Lists: Skykeep exists; no "Photos" yet.
        Mock::given(method("GET"))
            .and(path("/drive/v3/files"))
            .and(query_param("q", format!("name = 'Skykeep' and 'root' in parents and mimeType = '{FOLDER}' and trashed = false")))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "files": [{ "id": "root-id", "name": "Skykeep" }] }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "files": [] })),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/drive/v3/files"))
            .and(header("authorization", "Bearer acc"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "dir" })),
            )
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/upload/drive/v3/files"))
            .and(query_param("uploadType", "resumable"))
            .and(body_string_contains(
                "\"modifiedTime\":\"2023-11-14T22:13:20Z\"",
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("location", format!("{}/session", server.uri()).as_str()),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/session"))
            .and(header(
                "content-range",
                format!("bytes 0-{}/{}", PART - 1, PART + 10).as_str(),
            ))
            .respond_with(
                ResponseTemplate::new(308)
                    .insert_header("range", format!("bytes=0-{}", PART - 1).as_str()),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/session"))
            .and(header(
                "content-range",
                format!("bytes {PART}-{}/{}", PART + 9, PART + 10).as_str(),
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "f" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let gd = drive(&server);
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.jpg");
        std::fs::write(&src, vec![1u8; PART + 10]).unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert!(gd.check().await.is_ok());
        assert!(gd
            .put(&src, Path::new("Photos/2023/a.jpg"), Some(when))
            .await
            .is_ok());
    }

    /// A small file: one request with its details and bytes, dated, into the right folder.
    #[tokio::test]
    async fn a_small_file_goes_up_in_one_request() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "access_token": "acc", "expires_in": 3599 }),
                ),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "files": [{ "id": "folder-id", "name": "x" }] }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/upload/drive/v3/files"))
            .and(query_param("uploadType", "multipart"))
            .and(body_string_contains(
                "\"modifiedTime\":\"2023-11-14T22:13:20Z\"",
            ))
            .and(body_string_contains("\"parents\":[\"folder-id\"]"))
            .and(body_string_contains("small-bytes"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "f" })),
            )
            .expect(1)
            .mount(&server)
            .await;
        let gd = drive(&server);
        assert_eq!(gd.parallel(), AT_ONCE);
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("b.jpg");
        std::fs::write(&src, b"small-bytes").unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert!(gd
            .put(&src, Path::new("Photos/b.jpg"), Some(when))
            .await
            .is_ok());
    }

    /// Set aside: the file's id found by listing its folder, then marked as in Drive's bin.
    #[tokio::test]
    async fn a_file_is_set_aside_into_drives_own_bin() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "access_token": "acc", "expires_in": 3599 }),
                ),
            )
            .mount(&server)
            .await;
        // Every folder found, and the month's folder holds the file.
        Mock::given(method("GET"))
            .and(path("/drive/v3/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "files": [{ "id": "file-id", "name": "a 2.jpg", "size": "5" }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/drive/v3/files/file-id"))
            .and(body_string_contains("\"trashed\":true"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "file-id" })),
            )
            .expect(1)
            .mount(&server)
            .await;
        let gd = drive(&server);
        assert!(gd
            .trash(Path::new("Photos/2023/a 2.jpg"), Path::new("unused"))
            .await
            .is_ok());
        // Not in its folder: nothing to set aside, no request.
        assert!(gd
            .trash(Path::new("Photos/2023/not-there.jpg"), Path::new("unused"))
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn an_ended_sign_in_says_to_sign_in_again() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(serde_json::json!({ "error": "invalid_grant" })),
            )
            .mount(&server)
            .await;
        let gd = drive(&server);
        let e = gd.check().await.unwrap_err();
        assert!(e.contains("Sign in to Google Drive again"), "{e}");
    }
}
