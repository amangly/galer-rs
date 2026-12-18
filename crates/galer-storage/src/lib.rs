use galer_alerts::AlertStore;
use galer_drawings::DrawingStore;
use galer_router::SmartRouter;
use galer_types::{GalerError, GalerResult};
use galer_workspace::{SettingsState, Watchlist, WorkspaceDocument};
use redb::{Database, TableDefinition};
use serde::{Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

const KV_TABLE: TableDefinition<&str, &str> = TableDefinition::new("galer_kv");

/// Pure-Rust ACID embedded database (`redb`) + JSON state snapshots (zero C/SQLite build deps).
#[derive(Debug)]
pub struct GalerStorage {
    db_path: PathBuf,
    db: Database,
}

impl GalerStorage {
    pub fn open(path: impl AsRef<Path>) -> GalerResult<Self> {
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| GalerError::Storage(format!("create dir failed: {e}")))?;
        }
        let db = Database::create(&db_path)
            .map_err(|e| GalerError::Storage(format!("redb open failed: {e}")))?;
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
