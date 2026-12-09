//! The Mac app's own calls (macOS only; the Android app never sees them).
//!
//! On Android, Contacts and Calendar live in the phone's own providers and the engine only
//! hands them across. The Mac has no such providers, and its backup and export read the
//! library, so here they are stored in the library as the desktop app stores them
//! (src-tauri/src/refresh.rs): the same fetch, the same `apply`, through the same
//! `quince_sync::pass::store`. The Mac app only reads for now, so nothing waits in the outbox
//! to be laid back over what a pass brings.

use crate::{failed, runtime, Account, EngineError, Method};
use quince_sync::pass;
use tokio::sync::Mutex;

/// One Contacts pass at a time, and one Calendar pass.
static CONTACTS_PASS: Mutex<()> = Mutex::const_new(());
static CALENDAR_PASS: Mutex<()> = Mutex::const_new(());

/// A card as the Mac's Contacts list and card show it.
#[derive(uniffi::Record)]
pub struct MacContact {
    pub guid: String,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub company: Option<String>,
    pub is_company: bool,
    pub birthday: Option<String>,
    pub notes: Option<String>,
    pub methods: Vec<Method>,
}

#[derive(uniffi::Record)]
pub struct MacCalendar {
    pub guid: String,
    pub title: String,
    pub colour: Option<String>,
}

#[derive(uniffi::Record)]
pub struct MacEvent {
    pub guid: String,
    pub calendar_guid: String,
    pub title: String,
    pub location: Option<String>,
    /// Unix seconds, UTC.
    pub starts_at: i64,
    pub ends_at: i64,
    pub all_day: bool,
    pub url: Option<String>,
    pub notes: Option<String>,
}

/// The months a Calendar pass reads, as the desktop reads them: from the start of last month
/// to the end of the month three months on, in this Mac's time zone.
fn window() -> (String, String, String) {
    let zone = jiff::tz::TimeZone::system();
    let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
    let start = today
        .first_of_month()
        .checked_sub(jiff::Span::new().months(1))
        .unwrap_or(today);
    let end = today
        .checked_add(jiff::Span::new().months(3))
        .unwrap_or(today)
        .last_of_month();
    (
        start.to_string(),
        end.to_string(),
        zone.iana_name().unwrap_or("UTC").to_string(),
    )
}

#[uniffi::export]
impl Account {
    /// iCloud's address book read (only when Apple says it changed) and stored in the library.
    /// Answers how many cards the library holds.
    pub fn mac_contacts_sync(&self) -> Result<u32, EngineError> {
        let apple = self.apple("contacts")?;
        let lock = self.library_of(&apple)?;
        let (http, root, params) = self
            .service("contacts")
            .ok_or_else(|| failed("Apple hasn't offered a contacts service for this account."))?;
        let hooks = pass::NoHooks;
        let ctx = pass::Ctx {
            http,
            params: params.clone(),
            cloudkit: apple.cloudkit.clone(),
            account: Some(apple.account.clone()),
            waiting: apple.waiting.clone(),
            hooks: &hooks,
        };
        let report = runtime().block_on(async {
            let _one = CONTACTS_PASS.lock().await;
            let since = pass::token(&lock, "contacts")
                .await
                .and_then(|t| quince_icloud::contacts::Tokens::from_stored(&t));
            let full = since.is_none();
            let fetched = quince_icloud::contacts::pass(&ctx.http, &root, params, since).await;
            pass::store("contacts", &lock, &ctx, fetched, move |library, read| {
                use quince_icloud::contacts::Pass;
                let tokens = match read {
                    Pass::Read(book, tokens) => {
                        quince_icloud::contacts::apply(library, book)?;
                        tokens
                    }
                    Pass::Unchanged(tokens) => tokens,
                };
                library.mark_synced("contacts", Some(&tokens.stored()))?;
                if full {
                    library.mark_full_sync("contacts")?;
                }
                Ok(String::new())
            })
            .await
        });
        crate::pass::settled(
            &report,
            "Apple hasn't offered a contacts service for this account.",
        )?;
        let n = runtime()
            .block_on(lock.read(|l| l.contacts(None).map(|c| c.len())))
            .map_err(failed)?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// iCloud's calendars and their events from last month to three months on, stored in the
    /// library. Answers how many events the library holds in that span.
    pub fn mac_calendar_sync(&self) -> Result<u32, EngineError> {
        let apple = self.apple("calendar")?;
        let lock = self.library_of(&apple)?;
        let (http, root, params) = self
            .service("calendar")
            .ok_or_else(|| failed("Apple hasn't offered a calendar service for this account."))?;
        let (from, to, zone) = window();
        let hooks = pass::NoHooks;
        let ctx = pass::Ctx {
            http,
            params: params.clone(),
            cloudkit: apple.cloudkit.clone(),
            account: Some(apple.account.clone()),
            waiting: apple.waiting.clone(),
            hooks: &hooks,
        };
        let (report, summary) = runtime().block_on(async {
            let _one = CALENDAR_PASS.lock().await;
            let fetched =
                quince_icloud::sync::fetch_calendar(&ctx.http, &root, params, &from, &to, &zone)
                    .await;
            let summary = std::sync::Arc::new(std::sync::Mutex::new(0usize));
            let counted = summary.clone();
            let report = pass::store(
                "calendar",
                &lock,
                &ctx,
                fetched,
                move |library, snapshot| {
                    let s = quince_icloud::sync::apply_calendar(library, snapshot)?;
                    if let Ok(mut n) = counted.lock() {
                        *n = s.events;
                    }
                    Ok(String::new())
                },
            )
            .await;
            let n = summary.lock().map(|n| *n).unwrap_or(0);
            (report, n)
        });
        crate::pass::settled(
            &report,
            "Apple hasn't offered a calendar service for this account.",
        )?;
        Ok(u32::try_from(summary).unwrap_or(u32::MAX))
    }

    /// The cards in the library, in Contacts' order; `search` narrows them as Contacts' search
    /// does.
    pub fn mac_contacts(&self, search: Option<String>) -> Result<Vec<MacContact>, EngineError> {
        let (lock, _) = self.library()?;
        let cards = runtime()
            .block_on(lock.read(|l| l.contacts(search.as_deref())))
            .map_err(failed)?;
        Ok(cards
            .into_iter()
            .map(|c| MacContact {
                guid: c.guid,
                first_name: c.first_name,
                last_name: c.last_name,
                company: c.company,
                is_company: c.is_company,
                birthday: c.birthday,
                notes: c.notes,
                methods: c
                    .methods
                    .into_iter()
                    .map(|m| Method {
                        kind: m.kind,
                        label: m.label,
                        value: m.value,
                    })
                    .collect(),
            })
            .collect())
    }

    /// The calendars in the library.
    pub fn mac_calendars(&self) -> Result<Vec<MacCalendar>, EngineError> {
        let (lock, _) = self.library()?;
        let calendars = runtime()
            .block_on(lock.read(|l| l.calendars()))
            .map_err(failed)?;
        Ok(calendars
            .into_iter()
            .map(|c| MacCalendar {
                guid: c.guid,
                title: c.title,
                colour: c.colour,
            })
            .collect())
    }

    /// The events between two moments (Unix seconds), as the library holds them.
    pub fn mac_events(&self, from: i64, to: i64) -> Result<Vec<MacEvent>, EngineError> {
        let (lock, _) = self.library()?;
        let events = runtime()
            .block_on(lock.read(|l| l.events_between(from, to)))
            .map_err(failed)?;
        Ok(events
            .into_iter()
            .map(|e| MacEvent {
                guid: e.guid,
                calendar_guid: e.calendar_guid,
                title: e.title,
                location: e.location,
                starts_at: e.starts_at,
                ends_at: e.ends_at,
                all_day: e.all_day,
                url: e.url,
                notes: e.notes,
            })
            .collect())
    }
}

// ── Backup and Export ───────────────────────────────────────────────────────────────────────
//
// The desktop's own code (quince-backup), given the Mac's library and session through its
// `Host`. The Hidden album is never included: the Mac app has no unlock for it yet.

use quince_backup::backup::{self as shared_backup, Host, Service, Status};
use quince_sync::library_lock::LibraryLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// How the backup is going, told to the Mac app as it goes.
#[uniffi::export(with_foreign)]
pub trait BackupListener: Send + Sync {
    fn changed(&self, status: MacBackupStatus);
}

/// How an export is going: which service (`step` of `steps`), and how far through it.
#[uniffi::export(with_foreign)]
pub trait ExportListener: Send + Sync {
    fn progress(&self, service: String, step: u32, steps: u32, done: u64, total: u64);
}

static BACKUP_LISTENER: std::sync::Mutex<Option<Arc<dyn BackupListener>>> =
    std::sync::Mutex::new(None);
static EXPORT_RUNNING: AtomicBool = AtomicBool::new(false);
static EXPORT_CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(uniffi::Record)]
pub struct MacBackupStatus {
    pub folder: Option<String>,
    pub drive: bool,
    pub running: bool,
    pub problem: Option<String>,
    pub photos_copied: i64,
    pub photos_total: i64,
    pub photos_bytes: i64,
    pub photos_bytes_total: i64,
    pub drive_running: bool,
    pub drive_note: Option<String>,
    pub drive_files: u64,
    pub drive_files_total: u64,
    pub drive_bytes: u64,
    pub drive_bytes_total: u64,
    /// The speed limit, in megabytes a second; 0 is none.
    pub limit_mbps: u32,
    /// Downloading from iCloud is paused (the person's switch).
    pub paused: bool,
    /// Further places the backup folder is copied to.
    pub mirrors: Vec<MacMirrorStatus>,
    /// Photos deleted in iCloud, still in the backup: how many, and their bytes.
    pub gone_items: u64,
    pub gone_bytes: u64,
}

/// A photo deleted in iCloud, still in the backup.
#[derive(uniffi::Record)]
pub struct MacGone {
    pub item: String,
    pub paths: Vec<String>,
    pub bytes: u64,
    pub recently_deleted: bool,
}

/// What to do with photos deleted in iCloud.
#[derive(uniffi::Enum)]
pub enum MacGoneAction {
    Move,
    Keep,
    Delete,
}

/// A mirror, as the Mac app sets it: where, and its speed limit (0: none).
#[derive(uniffi::Record)]
pub struct MacMirror {
    pub path: String,
    pub limit_mbps: u32,
    /// A WebDAV mirror: `path` is the folder's https address, and these are set.
    pub webdav_user: Option<String>,
    pub webdav_local: Option<String>,
    /// A Google Drive mirror: the OAuth client's id (its sign-in is in the keychain).
    pub gdrive_client_id: Option<String>,
    /// The person's switch: off, nothing is copied to it.
    pub enabled: bool,
}

/// How a mirror is going.
#[derive(uniffi::Record)]
pub struct MacMirrorStatus {
    pub path: String,
    pub limit_mbps: u32,
    pub webdav_user: Option<String>,
    pub webdav_local: Option<String>,
    pub gdrive_client_id: Option<String>,
    pub enabled: bool,
    pub running: bool,
    pub files: u64,
    pub bytes: u64,
    pub files_total: u64,
    pub bytes_total: u64,
    pub problem: Option<String>,
}

impl From<quince_backup::mirror::MirrorStatus> for MacMirrorStatus {
    fn from(m: quince_backup::mirror::MirrorStatus) -> Self {
        Self {
            path: m.path,
            limit_mbps: m.limit_mbps,
            webdav_user: m.webdav.as_ref().map(|w| w.user.clone()),
            webdav_local: m.webdav.and_then(|w| w.local),
            gdrive_client_id: m.gdrive.map(|g| g.client_id),
            enabled: m.enabled,
            running: m.running,
            files: m.files,
            bytes: m.bytes,
            files_total: m.files_total,
            bytes_total: m.bytes_total,
            problem: m.problem,
        }
    }
}

impl From<Status> for MacBackupStatus {
    fn from(s: Status) -> Self {
        Self {
            folder: s.folder,
            drive: s.drive,
            running: s.running,
            problem: s.problem,
            photos_copied: s.copied,
            photos_total: s.total,
            photos_bytes: s.photos_bytes,
            photos_bytes_total: s.photos_bytes_total,
            drive_running: s.drive_running,
            drive_note: s.drive_note,
            drive_files: s.drive_files,
            drive_files_total: s.drive_files_total,
            drive_bytes: s.drive_bytes,
            drive_bytes_total: s.drive_bytes_total,
            limit_mbps: s.limit_mbps,
            paused: s.paused,
            mirrors: s.mirrors.into_iter().map(Into::into).collect(),
            gone_items: s.gone_items,
            gone_bytes: s.gone_bytes,
        }
    }
}

#[derive(uniffi::Record)]
pub struct MacExportSummary {
    pub path: String,
    pub notes: u64,
    pub reminders: u64,
    pub contacts: u64,
    pub events: u64,
    pub drive_files: u64,
}

/// The Mac's side of a backup: its library, its session, its listener, its runtime.
#[derive(Clone)]
struct Mac {
    account: Arc<Account>,
    library: Arc<LibraryLock>,
}

impl Host for Mac {
    fn library(&self) -> &LibraryLock {
        &self.library
    }

    // Called from the backup's pass, on the runtime: the session is read off its workers.
    fn cloudkit(&self) -> futures_util::future::BoxFuture<'_, Result<Service, String>> {
        let account = Arc::clone(&self.account);
        Box::pin(async move {
            off_runtime(move || account.service("ckdatabasews"))
                .await
                .flatten()
                .ok_or_else(|| "Apple hasn't offered iCloud Photos for this account.".into())
        })
    }

    fn drive(&self) -> futures_util::future::BoxFuture<'_, Result<(Service, String), String>> {
        let account = Arc::clone(&self.account);
        Box::pin(async move {
            let (drive, docws) = off_runtime(move || {
                let drive = account.service("drivews");
                let docws = account.client().session().service_url("docws");
                (drive, docws)
            })
            .await
            .unwrap_or((None, None));
            let drive =
                drive.ok_or("Apple hasn't offered iCloud Drive for this account.".to_string())?;
            let docws = docws.ok_or(
                "Apple hasn't offered iCloud Drive downloads for this account.".to_string(),
            )?;
            Ok((drive, docws))
        })
    }

    fn hidden_open(&self) -> bool {
        false
    }

    fn tell(&self, status: Status) {
        let listener = BACKUP_LISTENER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(listener) = listener {
            listener.changed(status.into());
        }
    }

    fn spawn(&self, work: futures_util::future::BoxFuture<'static, ()>) {
        runtime().spawn(work);
    }

    fn secret(&self, name: &str) -> Option<String> {
        keyring::Entry::new(MIRROR_SECRETS, name)
            .and_then(|e| e.get_password())
            .ok()
    }
}

/// The keychain service a mirror's password is kept under (a WebDAV server's).
const MIRROR_SECRETS: &str = "Skykeep mirrors";

/// Google Drive's sign-in between its two halves.
static GDRIVE_SIGN_IN: std::sync::Mutex<Option<quince_backup::gdrive::SignIn>> =
    std::sync::Mutex::new(None);

/// Work that takes `Account::client` (a plain mutex), done off the runtime's own threads.
///
/// A sign-in or a session check holds that mutex across Apple's answer, and that answer is
/// driven by this same runtime, which has two workers. A task on a worker that waited on the
/// mutex blocked the worker the answer needed: the session check never finished, the mutex was
/// never let go, and every call after it waited for ever (the Mac app hung, 2026-11-18, found
/// with `sample`). On the blocking pool the wait costs no worker. `None` if the work panicked.
async fn off_runtime<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// Folders that are iCloud itself on a Mac: macOS's own iCloud Drive. Anything written there
/// would go up again.
fn icloud_folders() -> Vec<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(|home| {
            vec![std::path::Path::new(&home).join("Library/Mobile Documents/com~apple~CloudDocs")]
        })
        .unwrap_or_default()
}

impl Account {
    fn backup_host(self: &Arc<Self>) -> Result<Mac, EngineError> {
        let (library, _) = self.library()?;
        Ok(Mac {
            account: Arc::clone(self),
            library,
        })
    }
}

#[uniffi::export]
impl Account {
    /// Where backup progress is told. Once is enough; a second call replaces the first.
    pub fn mac_backup_listen(&self, listener: Arc<dyn BackupListener>) {
        *BACKUP_LISTENER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(listener);
    }

    pub fn mac_backup_status(self: Arc<Self>) -> Result<MacBackupStatus, EngineError> {
        let host = self.backup_host()?;
        Ok(runtime().block_on(shared_backup::status(&host)).into())
    }

    /// Backup on into `folder` (with iCloud Drive or without), or off (`None`). The folder is
    /// checked first: never Skykeep's own data, never iCloud itself, never a system folder.
    pub fn mac_backup_set(
        self: Arc<Self>,
        folder: Option<String>,
        drive: bool,
    ) -> Result<MacBackupStatus, EngineError> {
        let folder = match folder {
            Some(f) => Some(
                quince_backup::export::check_dest(
                    std::path::Path::new(&f),
                    &self.dir,
                    &icloud_folders(),
                )
                .map_err(failed)?
                .display()
                .to_string(),
            ),
            None => None,
        };
        let host = self.backup_host()?;
        runtime()
            .block_on(shared_backup::set(&host, folder, false, drive))
            .map(Into::into)
            .map_err(failed)
    }

    /// The backup's speed limit, in megabytes a second (0: none), held from now on.
    pub fn mac_backup_set_limit(
        self: Arc<Self>,
        mb_per_second: u32,
    ) -> Result<MacBackupStatus, EngineError> {
        let host = self.backup_host()?;
        runtime()
            .block_on(shared_backup::set_limit(&host, mb_per_second))
            .map(Into::into)
            .map_err(failed)
    }

    /// The mirrors: further places the backup folder is copied to (a NAS, a second drive). Each
    /// folder is checked first like the backup's own.
    pub fn mac_backup_set_mirrors(
        self: Arc<Self>,
        mirrors: Vec<MacMirror>,
    ) -> Result<MacBackupStatus, EngineError> {
        let mut checked = Vec::with_capacity(mirrors.len());
        for m in mirrors {
            if let Some(user) = m.webdav_user {
                checked.push(quince_backup::mirror::Mirror {
                    path: m.path.clone(),
                    limit_mbps: m.limit_mbps,
                    webdav: Some(quince_backup::webdav::Place {
                        url: m.path,
                        user,
                        local: m.webdav_local.filter(|l| !l.trim().is_empty()),
                    }),
                    gdrive: None,
                    enabled: m.enabled,
                });
                continue;
            }
            if let Some(client_id) = m.gdrive_client_id {
                checked.push(quince_backup::mirror::Mirror {
                    path: m.path,
                    limit_mbps: m.limit_mbps,
                    webdav: None,
                    gdrive: Some(quince_backup::gdrive::Place { client_id }),
                    enabled: m.enabled,
                });
                continue;
            }
            let given = std::path::Path::new(&m.path);
            // One not there now (a NAS offline) was checked when added: kept as it is, so the
            // list can still be changed.
            let path = if given.is_dir() {
                quince_backup::export::check_dest(given, &self.dir, &icloud_folders())
                    .map_err(failed)?
                    .display()
                    .to_string()
            } else {
                m.path
            };
            checked.push(quince_backup::mirror::Mirror {
                path,
                limit_mbps: m.limit_mbps,
                webdav: None,
                gdrive: None,
                enabled: m.enabled,
            });
        }
        let host = self.backup_host()?;
        // A WebDAV mirror taken off the list: its password goes from the keychain too.
        let before = runtime().block_on(shared_backup::status(&host)).mirrors;
        let status = runtime()
            .block_on(shared_backup::set_mirrors(&host, checked))
            .map_err(failed)?;
        for gone in before
            .iter()
            .filter_map(|m| m.webdav.as_ref())
            .filter(|w| !status.mirrors.iter().any(|m| m.webdav.as_ref() == Some(*w)))
        {
            if let Ok(entry) = keyring::Entry::new(MIRROR_SECRETS, &gone.secret_name()) {
                let _ = entry.delete_credential();
            }
        }
        for gone in before
            .iter()
            .filter_map(|m| m.gdrive.as_ref())
            .filter(|g| !status.mirrors.iter().any(|m| m.gdrive.as_ref() == Some(*g)))
        {
            if let Ok(entry) = keyring::Entry::new(MIRROR_SECRETS, &gone.secret_name()) {
                let _ = entry.delete_credential();
            }
        }
        Ok(status.into())
    }

    /// A WebDAV folder tried as the person adds it: reached with that password, a probe file
    /// written, listed and deleted again. Nothing is kept.
    pub fn mac_webdav_test(
        &self,
        url: String,
        user: String,
        password: String,
        local: Option<String>,
    ) -> Result<(), EngineError> {
        let place = quince_backup::webdav::Place {
            url,
            user,
            local: local.filter(|l| !l.trim().is_empty()),
        };
        runtime()
            .block_on(quince_backup::webdav::test(&place, &password))
            .map_err(failed)
    }

    /// Google Drive's sign-in, first half: a listener on 127.0.0.1, and Google's page to open in
    /// the browser (the app opens it). The second half is [`Account::mac_gdrive_finish`].
    pub fn mac_gdrive_begin(&self, client_id: String) -> Result<String, EngineError> {
        let place = quince_backup::gdrive::Place { client_id };
        let pending = runtime()
            .block_on(quince_backup::gdrive::begin(&place))
            .map_err(failed)?;
        let url = pending.url.clone();
        *GDRIVE_SIGN_IN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(pending);
        Ok(url)
    }

    /// Google Drive's sign-in, second half: waits (up to five minutes) for Google's answer in the
    /// browser, and keeps the client secret and the lasting access in the keychain.
    pub fn mac_gdrive_finish(
        &self,
        client_id: String,
        client_secret: String,
    ) -> Result<(), EngineError> {
        let place = quince_backup::gdrive::Place { client_id };
        let pending = GDRIVE_SIGN_IN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| failed("Start Google Drive's sign-in first."))?;
        let refresh = runtime()
            .block_on(quince_backup::gdrive::finish(
                &place,
                &client_secret,
                pending,
            ))
            .map_err(failed)?;
        keyring::Entry::new(MIRROR_SECRETS, &place.secret_name())
            .and_then(|e| e.set_password(&format!("{}\n{refresh}", client_secret.trim())))
            .map_err(|e| failed(e.to_string()))
    }

    /// A WebDAV folder's password kept in the keychain, under the place it opens.
    pub fn mac_webdav_keep_password(
        &self,
        url: String,
        user: String,
        password: String,
    ) -> Result<(), EngineError> {
        let place = quince_backup::webdav::Place {
            url,
            user,
            local: None,
        };
        keyring::Entry::new(MIRROR_SECRETS, &place.secret_name())
            .and_then(|e| e.set_password(&password))
            .map_err(|e| failed(e.to_string()))
    }

    /// Photos deleted in iCloud whose files are still in the backup.
    pub fn mac_backup_gone(self: Arc<Self>) -> Result<Vec<MacGone>, EngineError> {
        let host = self.backup_host()?;
        Ok(runtime()
            .block_on(shared_backup::gone(&host))
            .into_iter()
            .map(|g| MacGone {
                item: g.item,
                paths: g.paths,
                bytes: g.bytes,
                recently_deleted: g.recently_deleted,
            })
            .collect())
    }

    /// `items` (photos deleted in iCloud) moved aside, kept, or deleted from the backup.
    pub fn mac_backup_resolve_gone(
        self: Arc<Self>,
        items: Vec<String>,
        action: MacGoneAction,
    ) -> Result<MacBackupStatus, EngineError> {
        use quince_backup::backup::GoneAction;
        let action = match action {
            MacGoneAction::Move => GoneAction::Move,
            MacGoneAction::Keep => GoneAction::Keep,
            MacGoneAction::Delete => GoneAction::Delete,
        };
        let host = self.backup_host()?;
        runtime()
            .block_on(shared_backup::resolve_gone(&host, items, action))
            .map(Into::into)
            .map_err(failed)
    }

    /// Downloading from iCloud paused or carried on (the person's switch); the mirrors go on.
    pub fn mac_backup_set_paused(
        self: Arc<Self>,
        paused: bool,
    ) -> Result<MacBackupStatus, EngineError> {
        let host = self.backup_host()?;
        runtime()
            .block_on(shared_backup::set_paused(&host, paused))
            .map(Into::into)
            .map_err(failed)
    }

    /// Copy what isn't copied yet, if backup is on: after a Photos sync, and at launch.
    pub fn mac_backup_kick(self: Arc<Self>) -> Result<(), EngineError> {
        let host = self.backup_host()?;
        shared_backup::kick(&host);
        Ok(())
    }

    /// Export Everything into a new folder inside `dest`: Notes as Markdown, Reminders and
    /// Calendar as iCalendar, Contacts as vCard and CSV, and the Drive files kept on this Mac.
    /// Photos are left to the backup, which copies every original. Blocks until done; the app
    /// calls it off its main thread.
    pub fn mac_export(
        &self,
        dest: String,
        listener: Arc<dyn ExportListener>,
    ) -> Result<MacExportSummary, EngineError> {
        use quince_backup::export::{check_dest, gather, run, Sources, Stop, CANCELLED};
        if EXPORT_RUNNING.swap(true, Ordering::AcqRel) {
            return Err(failed("An export is already under way."));
        }
        struct Running;
        impl Drop for Running {
            fn drop(&mut self) {
                EXPORT_RUNNING.store(false, Ordering::Release);
            }
        }
        let _running = Running;
        EXPORT_CANCEL.store(false, Ordering::Release);
        let (lock, _) = self.library()?;
        let (snap, dest) = runtime()
            .block_on(async {
                let library = lock.lock().await;
                let dest = check_dest(std::path::Path::new(&dest), &self.dir, &icloud_folders())?;
                Ok::<_, String>((gather(&library, false)?, dest))
            })
            .map_err(failed)?;
        let sources = Sources::at(&self.dir);
        let now = jiff::Zoned::now();
        let mut tell = |p: quince_backup::export::ExportProgress| {
            listener.progress(
                p.service.to_string(),
                u32::try_from(p.step).unwrap_or(u32::MAX),
                u32::try_from(p.steps).unwrap_or(u32::MAX),
                p.done,
                p.total,
            );
        };
        match run(&snap, &sources, &dest, &now, &EXPORT_CANCEL, &mut tell) {
            Ok(s) => Ok(MacExportSummary {
                path: s.path,
                notes: s.notes as u64,
                reminders: s.reminders as u64,
                contacts: s.contacts as u64,
                events: s.events as u64,
                drive_files: s.drive_files as u64,
            }),
            Err(Stop::Cancelled) => Err(failed(CANCELLED)),
            Err(Stop::Failed(why)) => Err(failed(why)),
        }
    }

    /// Stop the export under way; what it wrote so far is removed.
    pub fn mac_export_cancel(&self) {
        if EXPORT_RUNNING.load(Ordering::Acquire) {
            EXPORT_CANCEL.store(true, Ordering::Release);
        }
    }
}

/// How the downloaded photos are laid out in the chosen folder.
#[derive(uniffi::Enum)]
pub enum MacDownloadLayout {
    /// `<year>/<month>/`, by the day each was taken.
    YearMonth,
    /// All in the chosen folder itself.
    Flat,
}

/// How a download of chosen photos or Drive items is going.
#[derive(uniffi::Record)]
pub struct MacDownloadProgress {
    pub running: bool,
    pub total: u64,
    pub done: u64,
    pub from_backup: u64,
    pub failed: u64,
    /// Photos left out: another one asked for shows the same original.
    pub duplicates: u64,
    pub bytes: u64,
    /// 0 until known (photos: not known ahead).
    pub bytes_total: u64,
    pub into: Option<String>,
    pub problem: Option<String>,
    pub cancelled: bool,
    /// The photos' own files saved, in full (for converting to JPEG or a smaller size).
    pub saved: Vec<String>,
}

impl From<quince_backup::download::Progress> for MacDownloadProgress {
    fn from(p: quince_backup::download::Progress) -> Self {
        MacDownloadProgress {
            running: p.running,
            total: p.total as u64,
            done: p.done as u64,
            from_backup: p.from_backup as u64,
            failed: p.failed as u64,
            duplicates: p.duplicates as u64,
            bytes: p.bytes,
            bytes_total: p.bytes_total,
            into: p.into.map(|i| i.display().to_string()),
            problem: p.problem,
            cancelled: p.cancelled,
            saved: p.saved.iter().map(|f| f.display().to_string()).collect(),
        }
    }
}

#[uniffi::export]
impl Account {
    /// The photos `ids` saved, as originals, into `into` (a folder the person chose: never
    /// Skykeep's own data, iCloud itself or a system folder). Blocks until done; the app calls
    /// it off its main thread and asks [`Account::mac_download_progress`] meanwhile.
    pub fn mac_download_photos(
        self: Arc<Self>,
        ids: Vec<String>,
        into: String,
        layout: MacDownloadLayout,
    ) -> Result<MacDownloadProgress, EngineError> {
        use quince_backup::download::{run, Layout};
        let into = self.download_into(&into)?;
        let host = self.backup_host()?;
        let layout = match layout {
            MacDownloadLayout::YearMonth => Layout::YearMonth,
            MacDownloadLayout::Flat => Layout::Flat,
        };
        runtime()
            .block_on(run(&host, ids, into, layout))
            .map(Into::into)
            .map_err(failed)
    }

    /// The iCloud Drive files and folders `ids` (their `drivewsid`) saved into `into`, each
    /// folder with everything in it. Blocks until done, as [`Account::mac_download_photos`].
    pub fn mac_download_drive(
        self: Arc<Self>,
        ids: Vec<String>,
        into: String,
    ) -> Result<MacDownloadProgress, EngineError> {
        let into = self.download_into(&into)?;
        let host = self.backup_host()?;
        let journal = self.dir.join("downloads");
        runtime()
            .block_on(quince_backup::download::run_drive(
                &host, ids, into, journal,
            ))
            .map(Into::into)
            .map_err(failed)
    }

    /// How the running (or the last) download is going.
    pub fn mac_download_progress(&self) -> MacDownloadProgress {
        quince_backup::download::progress().into()
    }

    /// Stops the running download at once; what arrived stays.
    pub fn mac_download_cancel(&self) {
        quince_backup::download::cancel();
    }
}

/// A place a download may be sent on to: one of the mirrors.
#[derive(uniffi::Record)]
pub struct MacUploadPlace {
    /// The mirror's path or address: what the list shows, and what to ask for.
    pub path: String,
    /// `folder`, `webdav` or `gdrive`.
    pub kind: String,
}

/// How sending a download on to a place is going.
#[derive(uniffi::Record)]
pub struct MacUploadProgress {
    pub running: bool,
    pub total: u64,
    pub done: u64,
    pub bytes: u64,
    pub bytes_total: u64,
    pub place: String,
    pub problem: Option<String>,
    pub cancelled: bool,
}

impl From<quince_backup::upload::Progress> for MacUploadProgress {
    fn from(p: quince_backup::upload::Progress) -> Self {
        MacUploadProgress {
            running: p.running,
            total: p.total as u64,
            done: p.done as u64,
            bytes: p.bytes,
            bytes_total: p.bytes_total,
            place: p.place,
            problem: p.problem,
            cancelled: p.cancelled,
        }
    }
}

#[uniffi::export]
impl Account {
    /// The places a download may be sent on to: the mirrors in the list.
    pub fn mac_upload_places(self: Arc<Self>) -> Result<Vec<MacUploadPlace>, EngineError> {
        let host = self.backup_host()?;
        let places = runtime().block_on(quince_backup::upload::places(&host));
        Ok(places
            .into_iter()
            .map(|m| MacUploadPlace {
                kind: if m.gdrive.is_some() {
                    "gdrive"
                } else if m.webdav.is_some() {
                    "webdav"
                } else {
                    "folder"
                }
                .into(),
                path: m.path,
            })
            .collect())
    }

    /// An empty folder of Skykeep's own to gather a download in before it is sent on (what
    /// was left there from before cleared). Downloads may go into it.
    pub fn mac_upload_staging(&self) -> Result<String, EngineError> {
        let dir = self.staging();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| failed(e.to_string()))?;
        Ok(dir.display().to_string())
    }

    /// What was gathered (see [`Account::mac_upload_staging`]) put under the folder `into` on
    /// the mirror `place`, then the gathered folder cleared. Blocks until done; the app asks
    /// [`Account::mac_upload_progress`] meanwhile.
    pub fn mac_upload(
        self: Arc<Self>,
        place: String,
        into: String,
    ) -> Result<MacUploadProgress, EngineError> {
        let host = self.backup_host()?;
        let from = self.staging();
        let result =
            runtime().block_on(quince_backup::upload::run(&host, from.clone(), place, into));
        let _ = std::fs::remove_dir_all(&from);
        result.map(Into::into).map_err(failed)
    }

    /// How the running (or the last) upload is going.
    pub fn mac_upload_progress(&self) -> MacUploadProgress {
        quince_backup::upload::progress().into()
    }

    /// Stops the running upload at once; what arrived stays.
    pub fn mac_upload_cancel(&self) {
        quince_backup::upload::cancel();
    }
}

/// A file on a mirror the backup folder no longer holds.
#[derive(uniffi::Record)]
pub struct MacMirrorExtra {
    pub path: String,
    pub size: u64,
}

/// What a look at a mirror found.
#[derive(uniffi::Record)]
pub struct MacMirrorFound {
    pub place: String,
    pub files: Vec<MacMirrorExtra>,
    pub bytes: u64,
    pub on_mirror: u64,
}

/// How a mirror's look or tidy-up is going.
#[derive(uniffi::Record)]
pub struct MacCleanProgress {
    pub running: bool,
    /// `looking` or `trashing`.
    pub step: String,
    pub place: String,
    pub total: u64,
    pub done: u64,
    pub bytes: u64,
    pub bytes_total: u64,
    pub kept: u64,
    /// The bin folder on the mirror; empty for Google Drive's own bin.
    pub bin: String,
    pub problem: Option<String>,
    pub cancelled: bool,
}

impl From<quince_backup::clean::Progress> for MacCleanProgress {
    fn from(p: quince_backup::clean::Progress) -> Self {
        MacCleanProgress {
            running: p.running,
            step: p.step,
            place: p.place,
            total: p.total as u64,
            done: p.done as u64,
            bytes: p.bytes,
            bytes_total: p.bytes_total,
            kept: p.kept as u64,
            bin: p.bin,
            problem: p.problem,
            cancelled: p.cancelled,
        }
    }
}

#[uniffi::export]
impl Account {
    /// What on the mirror `place` the backup folder no longer holds (photos only). Touches
    /// nothing. Blocks; the app asks [`Account::mac_mirror_clean_progress`] meanwhile.
    pub fn mac_mirror_look(self: Arc<Self>, place: String) -> Result<MacMirrorFound, EngineError> {
        let host = self.backup_host()?;
        let found = runtime()
            .block_on(quince_backup::clean::look(&host, place))
            .map_err(failed)?;
        Ok(MacMirrorFound {
            place: found.place,
            files: found
                .files
                .into_iter()
                .map(|e| MacMirrorExtra {
                    path: e.path,
                    size: e.size,
                })
                .collect(),
            bytes: found.bytes,
            on_mirror: found.on_mirror as u64,
        })
    }

    /// What the last look at `place` found, into the mirror's bin. Blocks until done.
    pub fn mac_mirror_clean(
        self: Arc<Self>,
        place: String,
    ) -> Result<MacCleanProgress, EngineError> {
        let host = self.backup_host()?;
        runtime()
            .block_on(quince_backup::clean::trash(&host, place))
            .map(Into::into)
            .map_err(failed)
    }

    pub fn mac_mirror_clean_progress(&self) -> MacCleanProgress {
        quince_backup::clean::progress().into()
    }

    /// Stops the running look or tidy-up at once; what went to the bin stays there.
    pub fn mac_mirror_clean_cancel(&self) {
        quince_backup::clean::cancel();
    }
}

impl Account {
    /// The folder a download may go into, made real — or why not (the export's own check).
    /// Skykeep's own gathering folder is allowed: it is sent on and cleared.
    fn download_into(&self, into: &str) -> Result<std::path::PathBuf, EngineError> {
        let staging = self.staging();
        if std::path::Path::new(into) == staging && staging.is_dir() {
            return Ok(staging);
        }
        quince_backup::export::check_dest(std::path::Path::new(into), &self.dir, &icloud_folders())
            .map_err(failed)
    }

    fn staging(&self) -> std::path::PathBuf {
        self.dir.join("staging")
    }
}

/// A photo already in the backup: its file there, relative to the backup folder.
#[derive(uniffi::Record)]
pub struct MacBackedUp {
    pub id: String,
    /// `original` (the photo or video itself) or `live` (a Live Photo's video).
    pub part: String,
    pub path: String,
}

#[uniffi::export]
impl Account {
    /// Every photo file the backup holds, as its record says (the folder itself is checked
    /// against the record at each launch's first pass, `quince_backup::backup::check`).
    pub fn mac_backed_up(&self) -> Result<Vec<MacBackedUp>, EngineError> {
        let (lock, _) = self.library()?;
        let files = runtime()
            .block_on(lock.read(|l| {
                let mut files = l.backup_files()?;
                files.extend(l.backup_shared()?);
                Ok::<_, quince_core::Error>(files)
            }))
            .map_err(failed)?;
        Ok(files
            .into_iter()
            .filter(|f| f.source == quince_core::backup::PHOTOS)
            .map(|f| MacBackedUp {
                id: f.item,
                part: f.part,
                path: f.path,
            })
            .collect())
    }
}

/// Everything known of one photo, for the Info panel. Its picture's own details (camera,
/// lens, exposure) are read by the app from the backed-up file.
#[derive(uniffi::Record)]
pub struct MacPhotoInfo {
    pub id: String,
    pub filename: Option<String>,
    /// The file's type (`public.heic`, `com.apple.quicktime-movie` …).
    pub uti: Option<String>,
    /// `image`, `video` or `live`.
    pub kind: String,
    pub width: i64,
    pub height: i64,
    /// Seconds, for a video.
    pub duration: Option<f64>,
    pub size: Option<i64>,
    /// A Live Photo's video.
    pub live_size: Option<i64>,
    /// Unix seconds.
    pub taken_at: i64,
    pub added_at: Option<i64>,
    pub favorite: bool,
    pub hidden: bool,
    /// In Recently Deleted.
    pub deleted: bool,
    /// When Apple deletes it for good, unix seconds.
    pub expunge_at: Option<i64>,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// Photos in its burst (0: not a burst).
    pub burst_count: i64,
    /// Other photos, not deleted, of the same original file.
    pub other_copies: i64,
    /// Its files in the backup (its own, or those of another photo of the same original).
    pub backed_up: Vec<MacBackedUp>,
}

#[uniffi::export]
impl Account {
    /// Everything known of the photo `id` in the library; `None` when it is not there (a
    /// shared album's photo).
    pub fn mac_photo_info(&self, id: String) -> Result<Option<MacPhotoInfo>, EngineError> {
        let (lock, _) = self.library()?;
        runtime()
            .block_on(lock.read(move |l| {
                let Some(p) = l.photo(&id)? else {
                    return Ok::<_, quince_core::Error>(None);
                };
                let other_copies = l.photo_copies(&id)?;
                let mut files = l.backup_files()?;
                files.extend(l.backup_shared()?);
                let backed_up = files
                    .into_iter()
                    .filter(|f| f.source == quince_core::backup::PHOTOS && f.item == id)
                    .map(|f| MacBackedUp {
                        id: f.item,
                        part: f.part,
                        path: f.path,
                    })
                    .collect();
                Ok(Some(MacPhotoInfo {
                    kind: match p.kind {
                        quince_core::photos::Kind::Video => "video",
                        quince_core::photos::Kind::Live => "live",
                        _ => "image",
                    }
                    .into(),
                    id: p.id,
                    filename: p.filename,
                    uti: p.uti,
                    width: p.width,
                    height: p.height,
                    duration: p.duration,
                    size: p.size,
                    live_size: p.live_size,
                    taken_at: p.taken_at,
                    added_at: p.added_at,
                    favorite: p.favorite,
                    hidden: p.hidden,
                    deleted: p.deleted,
                    expunge_at: p.expunge_at,
                    title: p.title,
                    caption: p.caption,
                    keywords: p.keywords,
                    latitude: p.latitude,
                    longitude: p.longitude,
                    burst_count: p.burst_count,
                    other_copies,
                    backed_up,
                }))
            }))
            .map_err(failed)
    }
}

/// One photo as the statistics and the filter need it: no pictures, only its facts.
#[derive(uniffi::Record)]
pub struct MacPhotoFacts {
    pub id: String,
    /// Unix seconds.
    pub taken_at: i64,
    pub added_at: Option<i64>,
    /// `image`, `video` or `live`.
    pub kind: String,
    /// The original's bytes, a Live Photo's video included.
    pub size: i64,
    pub width: i64,
    pub height: i64,
    /// Seconds, for a video.
    pub duration: Option<f64>,
    pub filename: Option<String>,
    pub favorite: bool,
    /// In the Shared Library rather than the personal one.
    pub shared_library: bool,
}

#[uniffi::export]
impl Account {
    /// Every photo in the library (neither hidden nor deleted), with its size, kind, dates and
    /// name: what the Mac's photo statistics and filter are made from. One read of the
    /// library, no request to Apple.
    pub fn mac_photo_facts(&self) -> Result<Vec<MacPhotoFacts>, EngineError> {
        let (lock, _) = self.library()?;
        runtime()
            .block_on(lock.read(|l| {
                let mut stmt = l.conn().prepare(
                    "SELECT id, taken_at, added_at, kind, coalesce(size, 0) + coalesce(live_size, 0),
                            width, height, duration, filename, favorite, zone IS NOT NULL
                     FROM photos WHERE deleted = 0 AND hidden = 0",
                )?;
                let rows = stmt.query_map([], |r| {
                    Ok(MacPhotoFacts {
                        id: r.get(0)?,
                        taken_at: r.get(1)?,
                        added_at: r.get(2)?,
                        kind: r.get(3)?,
                        size: r.get(4)?,
                        width: r.get(5)?,
                        height: r.get(6)?,
                        duration: r.get(7)?,
                        filename: r.get(8)?,
                        favorite: r.get::<_, i64>(9)? != 0,
                        shared_library: r.get(10)?,
                    })
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            }))
            .map_err(failed)
    }
}

// ── A caption and a keyword for many photos at once ─────────────────────────────────────────

/// How tagging photos is going.
#[uniffi::export(with_foreign)]
pub trait TagListener: Send + Sync {
    fn progress(&self, done: u32, total: u32);
}

/// What tagging came to.
#[derive(uniffi::Record)]
pub struct MacTagResult {
    /// Photos Apple took a change for.
    pub changed: u32,
    /// Photos left as they were: the caption was already there, and the keyword too.
    pub unchanged: u32,
    /// Photos Apple refused or couldn't be reached for, each as `name: reason` (at most 20).
    pub failed: Vec<String>,
    pub failed_count: u32,
    pub cancelled: bool,
}

static TAG_CANCEL: AtomicBool = AtomicBool::new(false);

#[uniffi::export]
impl Account {
    /// A caption and a keyword put on each of `ids`, as icloud.com's Info puts them: the
    /// caption only where a photo has none yet (one written on a phone is never replaced), the
    /// keyword added beside any it has (laid over Apple's list as it is now, so a word added
    /// elsewhere meanwhile stays). One photo at a time, each under the Photos pass lock, so no
    /// sync is stored halfway through a change. Blocks until done; the app calls it off its
    /// main thread.
    pub fn mac_tag_photos(
        &self,
        ids: Vec<String>,
        caption: Option<String>,
        keyword: Option<String>,
        listener: Arc<dyn TagListener>,
    ) -> Result<MacTagResult, EngineError> {
        let caption = caption
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
        let keyword = keyword
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        if caption.is_none() && keyword.is_none() {
            return Err(failed("Give a caption or a keyword."));
        }
        let (lock, _) = self.library()?;
        let (http, root, params) = self
            .service("ckdatabasews")
            .ok_or_else(|| failed("Apple hasn't offered iCloud Photos for this account."))?;
        TAG_CANCEL.store(false, Ordering::Release);
        let total = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        let mut result = MacTagResult {
            changed: 0,
            unchanged: 0,
            failed: Vec::new(),
            failed_count: 0,
            cancelled: false,
        };
        for (n, id) in ids.iter().enumerate() {
            if TAG_CANCEL.load(Ordering::Acquire) {
                result.cancelled = true;
                break;
            }
            let outcome: Result<bool, String> = runtime().block_on(async {
                let _one = crate::photos::PASS.lock().await;
                let (photo, place) = {
                    let library = lock.lock().await;
                    let photo = library
                        .photo(id)
                        .map_err(|e| e.to_string())?
                        .ok_or("no longer in the library")?;
                    let place = quince_sync::photos::library_place(&library, id)?;
                    (photo, place)
                };
                let mut photo = photo;
                let mut changed = false;
                let has_caption = photo
                    .caption
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty());
                if let (Some(c), false) = (caption.as_deref(), has_caption) {
                    let answer = quince_icloud::photos::set_title_and_caption(
                        &http,
                        &root,
                        params.clone(),
                        place.as_ref(),
                        id,
                        None,
                        Some(c),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    if let Some(answer) = answer {
                        photo.caption = Some(c.to_string());
                        photo.change_tag = tag_of(&answer).or(photo.change_tag);
                        changed = true;
                    }
                }
                if let Some(k) = keyword.as_deref() {
                    if !photo.keywords.iter().any(|w| w.eq_ignore_ascii_case(k)) {
                        let mut wanted = photo.keywords.clone();
                        wanted.push(k.to_string());
                        let (answer, kept) = quince_icloud::photos::set_keywords(
                            &http,
                            &root,
                            params.clone(),
                            place.as_ref(),
                            id,
                            &photo.keywords,
                            &wanted,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                        photo.keywords = kept;
                        photo.change_tag = tag_of(&answer).or(photo.change_tag);
                        changed = true;
                    }
                }
                if changed {
                    lock.lock()
                        .await
                        .put_photos(std::slice::from_ref(&photo))
                        .map_err(|e| e.to_string())?;
                }
                Ok(changed)
            });
            match outcome {
                Ok(true) => result.changed += 1,
                Ok(false) => result.unchanged += 1,
                Err(why) => {
                    result.failed_count += 1;
                    if result.failed.len() < 20 {
                        let name = runtime()
                            .block_on(lock.read(|l| l.photo(id)))
                            .ok()
                            .flatten()
                            .and_then(|p| p.filename)
                            .unwrap_or_else(|| id.clone());
                        result
                            .failed
                            .push(format!("{name}: {}", crate::log::redact(&why)));
                    }
                }
            }
            listener.progress(u32::try_from(n + 1).unwrap_or(u32::MAX), total);
        }
        Ok(result)
    }

    /// Stop tagging after the photo under way.
    pub fn mac_tag_cancel(&self) {
        TAG_CANCEL.store(true, Ordering::Release);
    }
}

/// Apple's change tag in a record it answered with.
fn tag_of(record: &serde_json::Value) -> Option<String> {
    record
        .get("recordChangeTag")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

// ── Live changes ─────────────────────────────────────────────────────────────────────────────
//
// As the desktop learns of changes (src-tauri/src/push.rs): Apple's web push socket for Notes,
// Reminders and Photos (the one icloud.com uses), and the cheap "has anything changed" calls
// for Calendar (`/ca/idle`) and Contacts (`changeset`), which have no push. The app is told
// which service changed and syncs that one alone; its timed pass stays as the floor beneath.

use quince_icloud::courier::{self, Courier, Failure, Identity};
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

/// Told which service changed at Apple: `notes`, `reminders`, `photos`, `calendar`, `contacts`.
#[uniffi::export(with_foreign)]
pub trait ChangeListener: Send + Sync {
    fn changed(&self, service: String);
}

/// The containers the socket listens to, and the service each one is.
const CONTAINERS: [(&str, &str); 3] = [
    ("com.apple.notes", "notes"),
    ("com.apple.reminders", "reminders"),
    ("com.apple.photos.cloud", "photos"),
];
/// A registration lasts 12 hours; renewed a little before, on the same socket.
const RENEW_REGISTRATION: Duration = Duration::from_secs(11 * 60 * 60);
/// A token lasts a day; the socket is opened afresh with a new one a little before.
const TOKEN_LIFE: Duration = Duration::from_secs(23 * 60 * 60);
/// A channel that stayed up this long was healthy: its loss starts the backoff over.
const STABLE: Duration = Duration::from_secs(60);
/// How often Calendar and Contacts are asked whether anything changed.
const LOOK_EVERY: Duration = Duration::from_secs(15);

/// Bumped by every start and stop: a watcher of an older generation ends.
static WATCH: AtomicU64 = AtomicU64::new(0);

fn current(generation: u64) -> bool {
    WATCH.load(Ordering::Acquire) == generation
}

/// `base` doubled per failure after the first, up to `cap`.
fn doubling(base: Duration, failures: u32, cap: Duration) -> Duration {
    let shift = failures.saturating_sub(1).min(16);
    base.saturating_mul(1u32 << shift).min(cap)
}

/// How long to wait after a failure of the socket: soon for the network, Apple's own wait for
/// a rate limit, long for a refusal (never in a loop), a while for a lapsed session.
fn wait_after(failure: &Failure, failures: u32) -> Duration {
    let n = failures.max(1);
    match failure {
        Failure::Transient(_) => doubling(Duration::from_secs(1), n, Duration::from_secs(300)),
        Failure::RateLimited(asked) => (*asked).max(doubling(
            Duration::from_secs(1),
            n,
            Duration::from_secs(300),
        )),
        Failure::Refused(_) => doubling(Duration::from_secs(1800), n, Duration::from_secs(21_600)),
        Failure::Reauth => doubling(Duration::from_secs(120), n, Duration::from_secs(1800)),
    }
}

/// The push registry for this account: iCloud.com's, or the regional one.
fn registry() -> &'static str {
    if quince_auth::web_origin() == "https://www.icloud.com" {
        courier::REGISTRY
    } else {
        courier::REGIONAL_REGISTRY
    }
}

impl Account {
    /// The session's HTTP client and account number, when signed in.
    fn push_session(&self) -> Option<(reqwest::Client, String)> {
        let c = self.client();
        let s = c.session();
        s.webservices.as_ref()?;
        Some((c.http().clone(), s.dsid.clone()?))
    }

    /// Keep the live channel open while this generation lasts.
    async fn listen(self: Arc<Self>, generation: u64, tell: Arc<dyn ChangeListener>) {
        let containers: Vec<&str> = CONTAINERS.iter().map(|(c, _)| *c).collect();
        let mut identity = Identity::new();
        let mut failures = 0u32;
        while current(generation) {
            let me = Arc::clone(&self);
            let Some((http, dsid)) = off_runtime(move || me.push_session()).await.flatten() else {
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            };
            let opened = Instant::now();
            let failure = match open_channel(&http, &mut identity, &containers, &dsid).await {
                Err(f) => {
                    failures += 1;
                    f
                }
                Ok(mut channel) => {
                    let lost = run_channel(
                        &mut channel,
                        &http,
                        &identity,
                        &dsid,
                        &tell,
                        opened,
                        generation,
                    )
                    .await;
                    channel.close().await;
                    if opened.elapsed() >= STABLE {
                        failures = 0;
                    }
                    match lost {
                        // The token's day is up, or the watch stopped: straight back, or out.
                        None => {
                            identity.forget_token();
                            continue;
                        }
                        Some(f) => {
                            failures += 1;
                            f
                        }
                    }
                }
            };
            if let Failure::Refused(_) = failure {
                identity = Identity::new();
            }
            let until = Instant::now() + wait_after(&failure, failures);
            while current(generation) && Instant::now() < until {
                tokio::time::sleep(Duration::from_secs(1).min(until - Instant::now())).await;
            }
        }
    }

    /// Calendar's `/ca/idle` every few seconds: only the calendars whose tag moved come back.
    async fn watch_calendar(self: Arc<Self>, generation: u64, tell: Arc<dyn ChangeListener>) {
        let zone = jiff::tz::TimeZone::system()
            .iana_name()
            .unwrap_or("UTC")
            .to_string();
        let mut known: Vec<(String, String)> = Vec::new();
        let mut seeded = false;
        let mut backoff = Duration::from_secs(5);
        while current(generation) {
            tokio::time::sleep(LOOK_EVERY).await;
            let me = Arc::clone(&self);
            let Some((http, root, params)) =
                off_runtime(move || me.service("calendar")).await.flatten()
            else {
                seeded = false;
                known.clear();
                continue;
            };
            let calendar = quince_icloud::calendar::CalendarClient::new(&http, &root, params);
            match calendar.changed(&known, &zone).await {
                Ok(changed) => {
                    backoff = Duration::from_secs(5);
                    for (guid, ctag) in &changed {
                        known.retain(|(g, _)| g != guid);
                        if let Some(ctag) = ctag {
                            known.push((guid.clone(), ctag.clone()));
                        }
                    }
                    // The first answer is every calendar there is, not a change.
                    if seeded && !changed.is_empty() && current(generation) {
                        tell.changed("calendar".into());
                    }
                    seeded = true;
                }
                Err(_) => {
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(300));
                }
            }
        }
    }

    /// Contacts' `changeset` from the tokens the last sync stored: it answers within seconds of
    /// a change made anywhere. After a change the tokens are read again from the library, once
    /// the app's sync has stored the book.
    async fn watch_contacts(self: Arc<Self>, generation: u64, tell: Arc<dyn ChangeListener>) {
        let mut tokens: Option<quince_icloud::contacts::Tokens> = None;
        let mut backoff = Duration::from_secs(5);
        while current(generation) {
            tokio::time::sleep(LOOK_EVERY).await;
            let me = Arc::clone(&self);
            let Some((http, root, params)) =
                off_runtime(move || me.service("contacts")).await.flatten()
            else {
                tokens = None;
                continue;
            };
            if tokens.is_none() {
                let me = Arc::clone(&self);
                let Some(Ok((lock, _))) = off_runtime(move || me.library()).await else {
                    continue;
                };
                tokens = pass::token(&lock, "contacts")
                    .await
                    .and_then(|t| quince_icloud::contacts::Tokens::from_stored(&t));
            }
            let Some(t) = tokens.as_mut() else { continue };
            match quince_icloud::contacts::changed(&http, &root, params, t).await {
                Ok(changed) => {
                    backoff = Duration::from_secs(5);
                    if changed && current(generation) {
                        tell.changed("contacts".into());
                        // Behind for good: the sync stores new ones, read next time round.
                        tokens = None;
                    }
                }
                Err(_) => {
                    tokens = None;
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(300));
                }
            }
        }
    }
}

/// Connect, get a token and register it.
async fn open_channel(
    http: &reqwest::Client,
    identity: &mut Identity,
    containers: &[&str],
    dsid: &str,
) -> Result<Courier, Failure> {
    let mut channel = Courier::connect(
        courier::SERVER,
        quince_auth::web_origin(),
        identity,
        containers,
    )
    .await?;
    if let Err(f) = channel.register(http, registry(), identity, dsid).await {
        channel.close().await;
        return Err(f);
    }
    Ok(channel)
}

/// Pass pushes on until the channel is lost (`Some`), or its token is due for renewal or the
/// watch stopped (`None`); renew the registration on the way.
async fn run_channel(
    channel: &mut Courier,
    http: &reqwest::Client,
    identity: &Identity,
    dsid: &str,
    tell: &Arc<dyn ChangeListener>,
    opened: Instant,
    generation: u64,
) -> Option<Failure> {
    let mut registered = Instant::now();
    loop {
        if !current(generation) || opened.elapsed() >= TOKEN_LIFE {
            return None;
        }
        if registered.elapsed() >= RENEW_REGISTRATION {
            if let Err(f) = channel.register(http, registry(), identity, dsid).await {
                return Some(f);
            }
            registered = Instant::now();
        }
        // Two minutes: long enough for the socket's own ping (after a minute of quiet) and its
        // 30 s answer, so a dead connection is found; short enough that a stopped watch ends.
        match channel.next(Duration::from_secs(120)).await {
            Ok(Some(courier::Event::Changed(container))) => {
                if let Some((_, service)) = CONTAINERS.iter().find(|(c, _)| *c == container) {
                    tell.changed((*service).into());
                }
            }
            Ok(Some(courier::Event::Other) | None) => {}
            Err(f) => return Some(f),
        }
    }
}

#[uniffi::export]
impl Account {
    /// Start telling `listener` what changed at Apple. A second start replaces the first.
    pub fn mac_watch_start(self: Arc<Self>, listener: Arc<dyn ChangeListener>) {
        let generation = WATCH.fetch_add(1, Ordering::AcqRel) + 1;
        runtime().spawn(Arc::clone(&self).listen(generation, Arc::clone(&listener)));
        runtime().spawn(Arc::clone(&self).watch_calendar(generation, Arc::clone(&listener)));
        runtime().spawn(self.watch_contacts(generation, listener));
    }

    /// Stop watching (signed out). The watchers end within two minutes; until then the app
    /// ignores what they tell it.
    pub fn mac_watch_stop(&self) {
        WATCH.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod off_runtime_tests {
    use super::off_runtime;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// The hang of 2026-11-18, in small: a thread holds a plain mutex while it waits on work
    /// only the runtime can do, and a task on the runtime wants the same mutex. With the mutex
    /// taken on the worker (as the watchers did), the runtime's one worker is blocked and the
    /// wait never ends. Taken through `off_runtime`, the worker stays free and both finish.
    #[test]
    fn a_task_waiting_for_a_held_mutex_leaves_the_runtime_free() {
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap(),
        );
        let session = Arc::new(Mutex::new(0u32));
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        // The session check: holds the mutex until the runtime answers it.
        let (held_by, on) = (Arc::clone(&session), Arc::clone(&rt));
        std::thread::spawn(move || {
            let held = held_by.lock().unwrap();
            locked_tx.send(()).ok();
            // The watcher is waiting on the mutex by now.
            std::thread::sleep(Duration::from_millis(200));
            let reply = on.block_on(async { tokio::spawn(async { 42 }).await.unwrap() });
            drop(held);
            done_tx.send(reply).ok();
        });
        locked_rx.recv().unwrap();
        // The watcher: wants the session, as `service()` does.
        let wanted = Arc::clone(&session);
        let watcher = rt.spawn(async move { off_runtime(move || *wanted.lock().unwrap()).await });
        let reply = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the runtime stalled: a worker waited on the mutex");
        let seen = rt.block_on(watcher).unwrap();
        assert_eq!((reply, seen), (42, Some(0)));
    }
}
