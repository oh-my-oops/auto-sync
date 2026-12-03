//! Persistent storage: `config.json`, `peers.json`, `history.sqlite`.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::types::{ClipItem, Config, KnownAddr, PairedPeer};

pub const MAX_KNOWN_ADDRS: usize = 16;

pub struct Store {
    dir: PathBuf,
    config: RwLock<Config>,
    peers: RwLock<Vec<PairedPeer>>,
    db: Mutex<Connection>,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Store> {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        make_private(dir);
        let config: Config = read_json(&dir.join("config.json"))?.unwrap_or_default();
        let peers: Vec<PairedPeer> = read_json(&dir.join("peers.json"))?.unwrap_or_default();
        let db = Connection::open(dir.join("history.sqlite")).context("open history")?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS clips (
               id TEXT PRIMARY KEY,
               created_at INTEGER NOT NULL,
               json TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS clips_created ON clips(created_at);",
        )?;
        Ok(Store {
            dir: dir.to_path_buf(),
            config: RwLock::new(config),
            peers: RwLock::new(peers),
            db: Mutex::new(db),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn config(&self) -> Config {
        self.config.read().unwrap().clone()
    }

    pub fn save_config(&self, c: &Config) -> Result<()> {
        write_json(&self.dir.join("config.json"), c)?;
        *self.config.write().unwrap() = c.clone();
        Ok(())
    }

    pub fn peers(&self) -> Vec<PairedPeer> {
        self.peers.read().unwrap().clone()
    }

    pub fn peer(&self, id: &str) -> Option<PairedPeer> {
        self.peers.read().unwrap().iter().find(|p| p.device_id == id).cloned()
    }

    pub fn upsert_peer(&self, p: PairedPeer) -> Result<()> {
        self.update_peers(|ps| match ps.iter_mut().find(|x| x.device_id == p.device_id) {
            Some(slot) => *slot = p,
            None => ps.push(p),
        })
    }

    pub fn remove_peer(&self, id: &str) -> Result<()> {
        self.update_peers(|ps| ps.retain(|p| p.device_id != id))
    }

    /// Puts `addrs` first (newest), keeps older ones after them, max [`MAX_KNOWN_ADDRS`].
    pub fn remember_addrs(&self, id: &str, addrs: &[KnownAddr]) -> Result<()> {
        if self.peer(id).is_none() || addrs.is_empty() {
            return Ok(());
        }
        self.update_peers(|ps| {
            if let Some(p) = ps.iter_mut().find(|p| p.device_id == id) {
                p.known_addrs = merge_addrs(addrs, &p.known_addrs);
            }
        })
    }

    fn update_peers(&self, f: impl FnOnce(&mut Vec<PairedPeer>)) -> Result<()> {
        let mut ps = self.peers.write().unwrap();
        let mut next = ps.clone();
        f(&mut next);
        write_json(&self.dir.join("peers.json"), &next)?;
        *ps = next;
        Ok(())
    }

    /// Adds a clip (ignored if its id is already stored) and trims to `history_limit`.
    pub fn add_history(&self, c: &ClipItem) -> Result<()> {
        let limit = self.config().history_limit.max(1) as i64;
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT OR IGNORE INTO clips (id, created_at, json) VALUES (?1, ?2, ?3)",
            params![c.id.to_string(), c.created_at, serde_json::to_string(c)?],
        )?;
        db.execute(
            "DELETE FROM clips WHERE id NOT IN
               (SELECT id FROM clips ORDER BY created_at DESC, rowid DESC LIMIT ?1)",
            params![limit],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<ClipItem>> {
        let db = self.db.lock().unwrap();
        let mut st = db.prepare("SELECT json FROM clips ORDER BY created_at DESC, rowid DESC LIMIT ?1")?;
        let rows = st.query_map(params![limit as i64], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for json in rows {
            out.push(serde_json::from_str(&json?)?);
        }
        Ok(out)
    }

    pub fn clip(&self, id: &str) -> Result<Option<ClipItem>> {
        let db = self.db.lock().unwrap();
        let json: Option<String> = db
            .query_row("SELECT json FROM clips WHERE id = ?1", params![id], |r| r.get(0))
            .optional()?;
        Ok(match json {
            Some(j) => Some(serde_json::from_str(&j)?),
            None => None,
        })
    }

    pub fn clear_history(&self) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM clips", [])?;
        Ok(())
    }
}

/// Owner-only access for a folder of ours: it holds the private key, the
/// pairing list and the clipboard history (which may contain passwords).
pub(crate) fn make_private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(dir, fs::Permissions::from_mode(0o700)) {
            log::warn!("cannot restrict access to {}: {e}", dir.display());
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// `newer` first (deduplicated by address), then the rest of `older`, capped.
pub fn merge_addrs(newer: &[KnownAddr], older: &[KnownAddr]) -> Vec<KnownAddr> {
    let mut out: Vec<KnownAddr> = Vec::with_capacity(MAX_KNOWN_ADDRS);
    for k in newer.iter().chain(older.iter()) {
        if out.len() == MAX_KNOWN_ADDRS {
            break;
        }
        if !out.iter().any(|o| o.addr == k.addr) {
            out.push(k.clone());
        }
    }
    out
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// Atomic write: temp file + rename.
fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(v)?).with_context(|| format!("write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}
