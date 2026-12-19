use galer_alerts::AlertStore;
use galer_drawings::DrawingStore;
use galer_router::SmartRouter;
use galer_types::{GalerError, GalerResult};
use galer_workspace::{SettingsState, Watchlist, WorkspaceDocument};
use redb::{Database, DatabaseError, StorageError, TableDefinition};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KV_TABLE: TableDefinition<&str, &str> = TableDefinition::new("galer_kv");

/// Legacy ephemeral directory name under `%TEMP%` used before persistent `%APPDATA%`/XDG migration.
pub const LEGACY_TEMP_DIR_NAME: &str = "galer-rs";
/// Canonical database file name.
pub const DEFAULT_DB_FILENAME: &str = "galer.redb";

/// Result of attempting safe one-time migration from the legacy `%TEMP%\galer-rs\galer.redb` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// Legacy DB existed and was safely copied into the persistent target path.
    Migrated,
    /// Persistent target DB already existed; legacy file was left untouched.
    TargetAlreadyExists,
    /// No legacy DB file existed; nothing to migrate.
    NoLegacyFile,
    /// Legacy and target paths are identical; migration skipped.
    SamePath,
}

/// Bounded retry/backoff configuration for `redb` open/lock contention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenRetryConfig {
    pub max_attempts: u32,
    pub initial_backoff_ms: u64,
    pub max_backoff_ms: u64,
}

impl Default for OpenRetryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 6,
            initial_backoff_ms: 25,
            max_backoff_ms: 250,
        }
    }
}

/// Returns the legacy ephemeral DB path (`%TEMP%\galer-rs\galer.redb`).
pub fn legacy_temp_db_path() -> PathBuf {
    std::env::temp_dir()
        .join(LEGACY_TEMP_DIR_NAME)
        .join(DEFAULT_DB_FILENAME)
}

fn non_empty_path(raw: Option<&str>) -> Option<PathBuf> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

#[cfg_attr(not(test), allow(dead_code))]
fn resolve_data_dir_windows(
    appdata: Option<&str>,
    local_appdata: Option<&str>,
    userprofile: Option<&str>,
    fallback_temp: &Path,
) -> PathBuf {
    if let Some(dir) = non_empty_path(appdata) {
        return dir.join("GALER");
    }
    if let Some(dir) = non_empty_path(local_appdata) {
        return dir.join("GALER");
    }
    if let Some(dir) = non_empty_path(userprofile) {
        return dir.join("AppData").join("Roaming").join("GALER");
    }
    fallback_temp.join("GALER")
}

#[cfg_attr(not(test), allow(dead_code))]
fn resolve_data_dir_macos(home: Option<&str>, fallback_temp: &Path) -> PathBuf {
    if let Some(dir) = non_empty_path(home) {
        return dir
            .join("Library")
            .join("Application Support")
            .join("GALER");
    }
    fallback_temp.join("GALER")
}

#[cfg_attr(not(test), allow(dead_code))]
fn resolve_data_dir_unix(
    xdg_data_home: Option<&str>,
    home: Option<&str>,
    fallback_temp: &Path,
) -> PathBuf {
    if let Some(dir) = non_empty_path(xdg_data_home) {
        return dir.join("galer");
    }
    if let Some(dir) = non_empty_path(home) {
        return dir.join(".local").join("share").join("galer");
    }
    fallback_temp.join("galer")
}

/// Returns the persistent platform data directory for GALER:
/// - Windows: `%APPDATA%\GALER` (with `%LOCALAPPDATA%` / `%USERPROFILE%` fallbacks)
/// - macOS: `~/Library/Application Support/GALER`
/// - Linux/other Unix: `$XDG_DATA_HOME/galer` (or `$HOME/.local/share/galer`)
pub fn default_data_dir() -> PathBuf {
    let temp = std::env::temp_dir();
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var("APPDATA").ok();
        let local_appdata = std::env::var("LOCALAPPDATA").ok();
        let userprofile = std::env::var("USERPROFILE").ok();
        resolve_data_dir_windows(
            appdata.as_deref(),
            local_appdata.as_deref(),
            userprofile.as_deref(),
            &temp,
        )
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").ok();
        resolve_data_dir_macos(home.as_deref(), &temp)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let xdg = std::env::var("XDG_DATA_HOME").ok();
        let home = std::env::var("HOME").ok();
        resolve_data_dir_unix(xdg.as_deref(), home.as_deref(), &temp)
    }
}

/// Returns the persistent platform default database path (`%APPDATA%\GALER\galer.redb` on Windows,
/// `$XDG_DATA_HOME/galer/galer.redb` on non-Windows).
pub fn default_db_path() -> PathBuf {
    default_data_dir().join(DEFAULT_DB_FILENAME)
}

/// Resolves the database path, honoring a non-empty `GALER_DB_PATH` override or falling back to
/// [`default_db_path`].
pub fn resolve_db_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("GALER_DB_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    default_db_path()
}

/// Safely performs a one-time copy migration from `legacy_path` to `target_path` when `target_path`
/// does not yet exist. Uses a sibling staging file and rename so partial copies never corrupt the
/// destination, and leaves the legacy file intact as a backup.
pub fn migrate_legacy_db(legacy_path: &Path, target_path: &Path) -> GalerResult<MigrationOutcome> {
    if legacy_path == target_path {
        return Ok(MigrationOutcome::SamePath);
    }
    if target_path.exists() {
        return Ok(MigrationOutcome::TargetAlreadyExists);
    }
    if !legacy_path.exists() {
        return Ok(MigrationOutcome::NoLegacyFile);
    }
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| GalerError::Storage(format!("create persistent db dir failed: {e}")))?;
    }
    let stage_name = format!(
        "{}.migrating.{}",
        target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(DEFAULT_DB_FILENAME),
        std::process::id()
    );
    let stage_path = target_path.with_file_name(stage_name);
    if let Err(err) = std::fs::copy(legacy_path, &stage_path) {
        let _ = std::fs::remove_file(&stage_path);
        return Err(GalerError::Storage(format!(
            "legacy DB copy from {} to {} failed: {err}",
            legacy_path.display(),
            target_path.display()
        )));
    }
    if target_path.exists() {
        let _ = std::fs::remove_file(&stage_path);
        return Ok(MigrationOutcome::TargetAlreadyExists);
    }
    if let Err(err) = std::fs::rename(&stage_path, target_path) {
        let _ = std::fs::remove_file(&stage_path);
        if target_path.exists() {
            return Ok(MigrationOutcome::TargetAlreadyExists);
        }
        return Err(GalerError::Storage(format!(
            "legacy DB finalize rename to {} failed: {err}",
            target_path.display()
        )));
    }
    Ok(MigrationOutcome::Migrated)
}

/// Resolves the active database path and, when using the default persistent path (no `GALER_DB_PATH`
/// override), runs a safe one-time migration from `%TEMP%\galer-rs\galer.redb`.
/// Returns `(db_path, optional_status_or_warning_message)`.
pub fn prepare_default_db_path() -> (PathBuf, Option<String>) {
    if let Ok(explicit) = std::env::var("GALER_DB_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return (PathBuf::from(trimmed), None);
        }
    }
    let target = default_db_path();
    let legacy = legacy_temp_db_path();
    let notice = match migrate_legacy_db(&legacy, &target) {
        Ok(MigrationOutcome::Migrated) => Some(format!(
            "Migrated workspace database from legacy temp path to {}",
            target.display()
        )),
        Ok(MigrationOutcome::TargetAlreadyExists | MigrationOutcome::NoLegacyFile | MigrationOutcome::SamePath) => None,
        Err(err) => Some(format!(
            "Warning: could not migrate legacy database ({err})"
        )),
    };
    (target, notice)
}

fn is_lock_contention_error(err: &DatabaseError) -> bool {
    match err {
        DatabaseError::DatabaseAlreadyOpen => true,
        DatabaseError::Storage(StorageError::Io(io_err)) => {
            matches!(
                io_err.kind(),
                ErrorKind::WouldBlock | ErrorKind::PermissionDenied
            ) || matches!(io_err.raw_os_error(), Some(32 | 33))
        }
        other => {
            let msg = other.to_string().to_ascii_lowercase();
            msg.contains("already open")
                || msg.contains("cannot acquire lock")
                || msg.contains("sharing violation")
                || msg.contains("lock violation")
        }
    }
}

/// Persisted desktop window bounds stored in `%APPDATA%\GALER\window-state.json`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// Returns the default persistent window geometry file path (`%APPDATA%\GALER\window-state.json`
/// on Windows, `$XDG_DATA_HOME/galer/window-state.json` on non-Windows).
pub fn default_window_state_path() -> PathBuf {
    default_data_dir().join("window-state.json")
}

/// Loads saved [`WindowBounds`] if the file exists and contains valid finite dimensions.
pub fn load_window_bounds(path: &Path) -> Option<WindowBounds> {
    let text = std::fs::read_to_string(path).ok()?;
    let b: WindowBounds = serde_json::from_str(&text).ok()?;
    if b.x.is_finite()
        && b.y.is_finite()
        && b.width.is_finite()
        && b.height.is_finite()
        && b.width >= 640.0
        && b.height >= 420.0
    {
        Some(b)
    } else {
        None
    }
}

/// Atomically persists [`WindowBounds`] using a staging sibling file and rename.
pub fn save_window_bounds(path: &Path, bounds: WindowBounds) -> GalerResult<()> {
    if !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.width < 320.0
        || bounds.height < 240.0
    {
        return Err(GalerError::InvalidInput(
            "window bounds must have finite coordinates and positive dimensions".to_owned(),
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| GalerError::Storage(format!("create window-state dir failed: {e}")))?;
    }
    let payload = serde_json::to_string_pretty(&bounds)
        .map_err(|e| GalerError::Storage(format!("serialize window bounds failed: {e}")))?;
    let stage = path.with_file_name(format!("window-state.json.tmp.{}", std::process::id()));
    std::fs::write(&stage, payload)
        .map_err(|e| GalerError::Storage(format!("write window-state staging file failed: {e}")))?;
    if let Err(err) = std::fs::rename(&stage, path) {
        // Windows rename fails if destination already exists on older FS layers -> fallback overwrite
        let write_res = std::fs::write(path, std::fs::read(&stage).unwrap_or_default());
        let _ = std::fs::remove_file(&stage);
        write_res.map_err(|e| {
            GalerError::Storage(format!(
                "persist window-state failed (rename={err}, fallback={e})"
            ))
        })?;
    }
    Ok(())
}

/// Guard holding an OS-enforced advisory single-instance file lock (`%APPDATA%\GALER\instance.lock`).
/// Dropping the guard automatically releases the lock (even on crash, the OS reclaims the handle).
#[derive(Debug)]
pub struct InstanceLock {
    path: PathBuf,
    _file: File,
}

impl InstanceLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Outcome of attempting to acquire the single-instance desktop advisory lock.
#[derive(Debug)]
pub enum InstanceLockOutcome {
    /// Lock acquired cleanly by this process.
    Acquired(InstanceLock),
    /// Another live GALER desktop instance currently holds the lock.
    AlreadyRunning {
        existing_pid: Option<u32>,
        lock_path: PathBuf,
    },
}

/// Returns the default single-instance lock file path (`%APPDATA%\GALER\instance.lock`).
pub fn default_instance_lock_path() -> PathBuf {
    default_data_dir().join("instance.lock")
}

/// Acquires a safe OS-enforced single-instance advisory lock with zero `unsafe` code.
pub fn acquire_instance_lock(path: &Path) -> GalerResult<InstanceLockOutcome> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| GalerError::Storage(format!("create instance lock dir failed: {e}")))?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| GalerError::Storage(format!("open instance lock {} failed: {e}", path.display())))?;

    match file.try_lock() {
        Ok(()) => {
            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = file.set_len(0);
            let _ = file.seek(SeekFrom::Start(0));
            let _ = writeln!(file, "pid={}\nstarted_at={}", std::process::id(), now_secs);
            let _ = file.flush();
            Ok(InstanceLockOutcome::Acquired(InstanceLock {
                path: path.to_path_buf(),
                _file: file,
            }))
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut contents = String::new();
            let _ = file.seek(SeekFrom::Start(0));
            let _ = file.read_to_string(&mut contents);
            let existing_pid = contents.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("pid=")
                    .and_then(|v| v.trim().parse::<u32>().ok())
            });
            Ok(InstanceLockOutcome::AlreadyRunning {
                existing_pid,
                lock_path: path.to_path_buf(),
            })
        }
        Err(std::fs::TryLockError::Error(err)) => Err(GalerError::Storage(format!(
            "instance lock error at {}: {err}",
            path.display()
        ))),
    }
}

/// Parsed deep-link intent from a `galer://...` URI passed on the CLI.
#[derive(Debug, Clone, PartialEq)]
pub enum DeepLinkAction {
    OpenChart {
        symbol: String,
        timeframe: Option<String>,
    },
    OpenPanel {
        tab: String,
    },
    OpenAlert {
        symbol: String,
        price: Option<f64>,
    },
    OpenQuant {
        prompt: Option<String>,
    },
}

fn percent_decode_uri_component(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0_usize;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or_default();
        if b == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (
                char::from(hi).to_digit(16),
                char::from(lo).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i = i.saturating_add(3);
            continue;
        }
        if b == b'+' {
            out.push(b' ');
        } else {
            out.push(b);
        }
        i = i.saturating_add(1);
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a `galer://` deep-link URI such as:
/// - `galer://chart/BINANCE:BTCUSDT/15m`
/// - `galer://chart/NASDAQ:NVDA?tf=1h`
/// - `galer://panel/orderbook`
/// - `galer://alert/BINANCE:BTCUSDT/95000`
/// - `galer://quant?prompt=Analyze%20BTC`
pub fn parse_deep_link(raw: &str) -> Option<DeepLinkAction> {
    let trimmed = raw.trim();
    let prefix_len = "galer://".len();
    if trimmed.len() <= prefix_len
        || !trimmed
            .get(..prefix_len)
            .is_some_and(|p| p.eq_ignore_ascii_case("galer://"))
    {
        return None;
    }
    let rest = trimmed.get(prefix_len..)?;
    let (path_part, query_part) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let segments: Vec<String> = path_part
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(percent_decode_uri_component)
        .collect();
    let route = segments.first()?.to_ascii_lowercase();

    let query_param = |key: &str| -> Option<String> {
        query_part?.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            k.eq_ignore_ascii_case(key)
                .then(|| percent_decode_uri_component(v))
                .filter(|s| !s.trim().is_empty())
        })
    };

    match route.as_str() {
        "chart" | "symbol" => {
            let symbol = segments.get(1)?.trim().to_owned();
            if symbol.is_empty() {
                return None;
            }
            let timeframe = segments
                .get(2)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| query_param("tf"))
                .or_else(|| query_param("timeframe"));
            Some(DeepLinkAction::OpenChart { symbol, timeframe })
        }
        "panel" | "inspector" => {
            let tab = segments.get(1)?.trim().to_ascii_lowercase();
            (!tab.is_empty()).then_some(DeepLinkAction::OpenPanel { tab })
        }
        "alert" | "alerts" => {
            let symbol = segments.get(1)?.trim().to_owned();
            if symbol.is_empty() {
                return None;
            }
            let price = segments
                .get(2)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .or_else(|| query_param("price").and_then(|s| s.parse::<f64>().ok()))
                .filter(|p| p.is_finite() && *p > 0.0);
            Some(DeepLinkAction::OpenAlert { symbol, price })
        }
        "quant" | "chat" => {
            let prompt = query_param("prompt").or_else(|| {
                segments
                    .get(1)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            });
            Some(DeepLinkAction::OpenQuant { prompt })
        }
        _ => None,
    }
}

/// Pure-Rust ACID embedded database (`redb`) + JSON state snapshots (zero C/SQLite build deps).
#[derive(Debug)]
pub struct GalerStorage {
    db_path: PathBuf,
    db: Database,
}

impl GalerStorage {
    /// Opens (or creates) the embedded `redb` database with bounded exponential backoff retry on
    /// OS file-lock contention.
    pub fn open(path: impl AsRef<Path>) -> GalerResult<Self> {
        Self::open_with_retry(path, OpenRetryConfig::default())
    }

    /// Opens (or creates) the embedded `redb` database using explicit bounded retry/backoff settings.
    pub fn open_with_retry(path: impl AsRef<Path>, cfg: OpenRetryConfig) -> GalerResult<Self> {
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| GalerError::Storage(format!("create dir failed: {e}")))?;
        }

        let max_attempts = cfg.max_attempts.max(1);
        let mut backoff_ms = cfg.initial_backoff_ms.max(1);
        let max_backoff_ms = cfg.max_backoff_ms.max(backoff_ms);

        let mut db_opt = None;
        for attempt in 1..=max_attempts {
            match Database::create(&db_path) {
                Ok(db) => {
                    db_opt = Some(db);
                    break;
                }
                Err(err) => {
                    let contended = is_lock_contention_error(&err);
                    if contended && attempt < max_attempts {
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        backoff_ms = backoff_ms.saturating_mul(2).min(max_backoff_ms);
                        continue;
                    }
                    if contended {
                        return Err(GalerError::Storage(format!(
                            "database busy (exclusive lock held by another GALER process/window) after {attempt} attempt(s) at {}: {err}",
                            db_path.display()
                        )));
                    }
                    return Err(GalerError::Storage(format!(
                        "redb open failed at {}: {err}",
                        db_path.display()
                    )));
                }
            }
        }

        let db = db_opt.ok_or_else(|| {
            GalerError::Storage(format!(
                "redb open failed without handle at {}",
                db_path.display()
            ))
        })?;

        let write_txn = db
            .begin_write()
            .map_err(|e| GalerError::Storage(format!("redb begin_write failed: {e}")))?;
        {
            let _ = write_txn
                .open_table(KV_TABLE)
                .map_err(|e| GalerError::Storage(format!("redb open_table failed: {e}")))?;
        }
        write_txn
            .commit()
            .map_err(|e| GalerError::Storage(format!("redb commit failed: {e}")))?;
        Ok(Self { db_path, db })
    }

    /// Returns `true` when `err` represents a transient `redb` lock contention error.
    pub fn is_lock_contention_error(err: &GalerError) -> bool {
        match err {
            GalerError::Storage(msg) => {
                let lower = msg.to_ascii_lowercase();
                lower.contains("database busy")
                    || lower.contains("already open")
                    || lower.contains("lock")
            }
            _ => false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    pub fn put_json<T: Serialize>(&self, key: &str, value: &T) -> GalerResult<()> {
        let payload = serde_json::to_string(value)
            .map_err(|e| GalerError::Storage(format!("serialize {key} failed: {e}")))?;
        let write_txn = self
            .db
            .begin_write()
            .map_err(|e| GalerError::Storage(format!("begin_write failed: {e}")))?;
        {
            let mut table = write_txn
                .open_table(KV_TABLE)
                .map_err(|e| GalerError::Storage(format!("open_table failed: {e}")))?;
            table
                .insert(key, payload.as_str())
                .map_err(|e| GalerError::Storage(format!("insert {key} failed: {e}")))?;
        }
        write_txn
            .commit()
            .map_err(|e| GalerError::Storage(format!("commit failed: {e}")))?;
        Ok(())
    }

    pub fn get_json<T: DeserializeOwned>(&self, key: &str) -> GalerResult<Option<T>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| GalerError::Storage(format!("begin_read failed: {e}")))?;
        let table = read_txn
            .open_table(KV_TABLE)
            .map_err(|e| GalerError::Storage(format!("open_table failed: {e}")))?;
        let Some(guard) = table
            .get(key)
            .map_err(|e| GalerError::Storage(format!("get {key} failed: {e}")))?
        else {
            return Ok(None);
        };
        let parsed = serde_json::from_str(guard.value())
            .map_err(|e| GalerError::Storage(format!("deserialize {key} failed: {e}")))?;
        Ok(Some(parsed))
    }

    pub fn save_workspace(&self, doc: &WorkspaceDocument) -> GalerResult<()> {
        self.put_json("workspace:v1", doc)
    }

    pub fn load_workspace(&self) -> GalerResult<Option<WorkspaceDocument>> {
        self.get_json("workspace:v1")
    }

    pub fn save_settings(&self, settings: &SettingsState) -> GalerResult<()> {
        self.put_json("settings:v1", settings)
    }

    pub fn load_settings(&self) -> GalerResult<Option<SettingsState>> {
        self.get_json("settings:v1")
    }

    pub fn save_watchlists(&self, lists: &[Watchlist]) -> GalerResult<()> {
        self.put_json("watchlists:v1", &lists)
    }

    pub fn load_watchlists(&self) -> GalerResult<Option<Vec<Watchlist>>> {
        self.get_json("watchlists:v1")
    }

    pub fn save_drawings(&self, store: &DrawingStore) -> GalerResult<()> {
        self.put_json("drawings:v1", store)
    }

    pub fn load_drawings(&self) -> GalerResult<Option<DrawingStore>> {
        self.get_json("drawings:v1")
    }

    pub fn save_alerts(&self, store: &AlertStore) -> GalerResult<()> {
        self.put_json("alerts:v1", store)
    }

    pub fn load_alerts(&self) -> GalerResult<Option<AlertStore>> {
        self.get_json("alerts:v1")
    }

    pub fn save_router(&self, router: &SmartRouter) -> GalerResult<()> {
        self.put_json("router:v1", router)
    }

    pub fn load_router(&self) -> GalerResult<Option<SmartRouter>> {
        self.get_json("router:v1")
    }

    pub fn save_orchestrator_json(&self, state: &serde_json::Value) -> GalerResult<()> {
        self.put_json("orchestrator:v1", state)
    }

    pub fn load_orchestrator_json(&self) -> GalerResult<Option<serde_json::Value>> {
        self.get_json("orchestrator:v1")
    }

    /// Dedicated versioned `redb` persistence for bar-path `DecisionMemory` (`decision_ledger:v2`),
    /// decoupled from `orchestrator:v1` chat history JSON.
    pub fn save_decision_ledger_json(&self, state: &serde_json::Value) -> GalerResult<()> {
        self.put_json("decision_ledger:v2", state)
    }

    pub fn load_decision_ledger_json(&self) -> GalerResult<Option<serde_json::Value>> {
        self.get_json("decision_ledger:v2")
    }

    /// Dedicated versioned `redb` persistence for the fitted calibration model (`calibration_model:v1`).
    pub fn save_calibration_model_json(&self, state: &serde_json::Value) -> GalerResult<()> {
        self.put_json("calibration_model:v1", state)
    }

    pub fn load_calibration_model_json(&self) -> GalerResult<Option<serde_json::Value>> {
        self.get_json("calibration_model:v1")
    }

    /// Dedicated versioned `redb` persistence for paired A/B `ShadowLedger` (`shadow_ledger:v1`).
    pub fn save_shadow_ledger_json(&self, state: &serde_json::Value) -> GalerResult<()> {
        self.put_json("shadow_ledger:v1", state)
    }

    pub fn load_shadow_ledger_json(&self) -> GalerResult<Option<serde_json::Value>> {
        self.get_json("shadow_ledger:v1")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_workspace_through_redb() {
        let dir = std::env::temp_dir().join(format!(
            "galer-storage-test-{}",
            std::process::id()
        ));
        let db_file = dir.join("galer.redb");
        let _ = std::fs::remove_file(&db_file);
        let storage = GalerStorage::open(&db_file).unwrap();
        let ws = WorkspaceDocument::default_seeded().unwrap();
        storage.save_workspace(&ws).unwrap();
        let loaded = storage.load_workspace().unwrap().unwrap();
        assert_eq!(loaded.active_tab_id, ws.active_tab_id);
        assert_eq!(loaded.tabs.len(), ws.tabs.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrips_orchestrator_json_through_redb() {
        let dir = std::env::temp_dir().join(format!(
            "galer-storage-orchestrator-test-{}",
            std::process::id()
        ));
        let db_file = dir.join("galer.redb");
        let _ = std::fs::remove_file(&db_file);
        let storage = GalerStorage::open(&db_file).unwrap();
        assert!(storage.load_orchestrator_json().unwrap().is_none());

        let state = serde_json::json!({
            "version": 1,
            "activeSessionId": "sess-001",
            "threads": [
                { "id": "t-1", "title": "BTC Breakout Desk", "pinned": true }
            ]
        });
        storage.save_orchestrator_json(&state).unwrap();
        let loaded = storage.load_orchestrator_json().unwrap().unwrap();
        assert_eq!(loaded, state);

        // Dedicated decoupled quant ledger / calibration / shadow keys
        let dl = serde_json::json!({ "version": 2, "records": [] });
        let cal = serde_json::json!({ "version": 1, "platt_a": 1.0, "platt_b": 0.0 });
        let sh = serde_json::json!({ "records": [], "next_seq": 1 });
        storage.save_decision_ledger_json(&dl).unwrap();
        storage.save_calibration_model_json(&cal).unwrap();
        storage.save_shadow_ledger_json(&sh).unwrap();
        assert_eq!(storage.load_decision_ledger_json().unwrap().unwrap(), dl);
        assert_eq!(storage.load_calibration_model_json().unwrap().unwrap(), cal);
        assert_eq!(storage.load_shadow_ledger_json().unwrap().unwrap(), sh);
        assert_eq!(storage.load_orchestrator_json().unwrap().unwrap(), state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn platform_data_dir_prefers_appdata_on_windows_and_xdg_on_unix() {
        let fallback = PathBuf::from("/tmp/fallback");

        let win_appdata = resolve_data_dir_windows(
            Some(r"C:\Users\Alice\AppData\Roaming"),
            Some(r"C:\Users\Alice\AppData\Local"),
            Some(r"C:\Users\Alice"),
            &fallback,
        );
        assert_eq!(
            win_appdata,
            PathBuf::from(r"C:\Users\Alice\AppData\Roaming").join("GALER")
        );

        let win_fallback_local = resolve_data_dir_windows(
            Some("   "),
            Some(r"C:\Users\Alice\AppData\Local"),
            None,
            &fallback,
        );
        assert_eq!(
            win_fallback_local,
            PathBuf::from(r"C:\Users\Alice\AppData\Local").join("GALER")
        );

        let unix_xdg = resolve_data_dir_unix(
            Some("/home/alice/.data"),
            Some("/home/alice"),
            &fallback,
        );
        assert_eq!(unix_xdg, PathBuf::from("/home/alice/.data").join("galer"));

        let unix_home = resolve_data_dir_unix(None, Some("/home/alice"), &fallback);
        assert_eq!(
            unix_home,
            PathBuf::from("/home/alice")
                .join(".local")
                .join("share")
                .join("galer")
        );

        let mac_home = resolve_data_dir_macos(Some("/Users/alice"), &fallback);
        assert_eq!(
            mac_home,
            PathBuf::from("/Users/alice")
                .join("Library")
                .join("Application Support")
                .join("GALER")
        );
        let mac_fallback = resolve_data_dir_macos(Some("   "), &fallback);
        assert_eq!(mac_fallback, fallback.join("GALER"));
    }

    #[test]
    fn migrates_legacy_db_once_without_overwriting_existing_target() {
        let base = std::env::temp_dir().join(format!(
            "galer-storage-migrate-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let legacy_path = base.join("legacy").join("galer.redb");
        let target_path = base.join("persistent").join("galer.redb");

        // No legacy file -> NoLegacyFile
        assert_eq!(
            migrate_legacy_db(&legacy_path, &target_path).unwrap(),
            MigrationOutcome::NoLegacyFile
        );

        // Seed a valid legacy DB
        {
            let legacy_db = GalerStorage::open(&legacy_path).unwrap();
            let state = serde_json::json!({ "origin": "legacy-temp" });
            legacy_db.save_orchestrator_json(&state).unwrap();
        }

        // First migration copies data cleanly to persistent target
        assert_eq!(
            migrate_legacy_db(&legacy_path, &target_path).unwrap(),
            MigrationOutcome::Migrated
        );
        {
            let target_db = GalerStorage::open(&target_path).unwrap();
            let loaded = target_db.load_orchestrator_json().unwrap().unwrap();
            assert_eq!(loaded, serde_json::json!({ "origin": "legacy-temp" }));
            // Update target DB with newer data
            target_db
                .save_orchestrator_json(&serde_json::json!({ "origin": "persistent-newer" }))
                .unwrap();
        }

        // Subsequent migration must NOT overwrite existing target
        assert_eq!(
            migrate_legacy_db(&legacy_path, &target_path).unwrap(),
            MigrationOutcome::TargetAlreadyExists
        );
        {
            let target_db = GalerStorage::open(&target_path).unwrap();
            let loaded = target_db.load_orchestrator_json().unwrap().unwrap();
            assert_eq!(loaded, serde_json::json!({ "origin": "persistent-newer" }));
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn open_with_retry_reports_clear_busy_error_when_locked_and_succeeds_after_release() {
        let dir = std::env::temp_dir().join(format!(
            "galer-storage-lock-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let db_file = dir.join("galer.redb");

        let holder = GalerStorage::open(&db_file).unwrap();
        let cfg = OpenRetryConfig {
            max_attempts: 3,
            initial_backoff_ms: 10,
            max_backoff_ms: 20,
        };
        let err = GalerStorage::open_with_retry(&db_file, cfg).unwrap_err();
        assert!(
            GalerStorage::is_lock_contention_error(&err),
            "expected lock contention error, got: {err}"
        );
        assert!(
            err.to_string().contains("database busy"),
            "expected clear busy message, got: {err}"
        );

        drop(holder);
        let reopened = GalerStorage::open_with_retry(&db_file, cfg).unwrap();
        assert_eq!(reopened.path(), db_file.as_path());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrips_window_bounds_and_enforces_single_instance_lock() {
        let dir = std::env::temp_dir().join(format!(
            "galer-storage-shell-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        // 1. WindowBounds roundtrip
        let bounds_path = dir.join("window-state.json");
        let saved = WindowBounds {
            x: 120.0,
            y: 80.0,
            width: 1440.0,
            height: 900.0,
            maximized: true,
        };
        save_window_bounds(&bounds_path, saved).unwrap();
        assert_eq!(load_window_bounds(&bounds_path), Some(saved));

        // 2. Single-instance lock acquires, blocks second caller, and releases cleanly on drop
        let lock_path = dir.join("instance.lock");
        let first = acquire_instance_lock(&lock_path).unwrap();
        assert!(matches!(first, InstanceLockOutcome::Acquired(_)));
        let second = acquire_instance_lock(&lock_path).unwrap();
        assert!(matches!(second, InstanceLockOutcome::AlreadyRunning { .. }));

        drop(first);
        let third = acquire_instance_lock(&lock_path).unwrap();
        assert!(matches!(third, InstanceLockOutcome::Acquired(_)));
        drop(third);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_galer_deep_link_uris() {
        assert_eq!(
            parse_deep_link("galer://chart/BINANCE:BTCUSDT/15m"),
            Some(DeepLinkAction::OpenChart {
                symbol: "BINANCE:BTCUSDT".to_owned(),
                timeframe: Some("15m".to_owned()),
            })
        );
        assert_eq!(
            parse_deep_link("GALER://chart/NASDAQ%3ANVDA?tf=1h"),
            Some(DeepLinkAction::OpenChart {
                symbol: "NASDAQ:NVDA".to_owned(),
                timeframe: Some("1h".to_owned()),
            })
        );
        assert_eq!(
            parse_deep_link("galer://panel/orderbook"),
            Some(DeepLinkAction::OpenPanel {
                tab: "orderbook".to_owned(),
            })
        );
        assert_eq!(
            parse_deep_link("galer://alert/BINANCE:ETHUSDT/3500.5"),
            Some(DeepLinkAction::OpenAlert {
                symbol: "BINANCE:ETHUSDT".to_owned(),
                price: Some(3500.5),
            })
        );
        assert_eq!(
            parse_deep_link("galer://quant?prompt=Analyze%20BTC%20breakout"),
            Some(DeepLinkAction::OpenQuant {
                prompt: Some("Analyze BTC breakout".to_owned()),
            })
        );
        assert!(parse_deep_link("https://example.com/chart/BTC").is_none());
    }
}
