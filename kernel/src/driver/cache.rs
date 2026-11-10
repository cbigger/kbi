//! Listing cache files: one JSON document per server under
//! `paths.listing_cache`, in the kernel's own state directory (ADR-0015 d2).
//!
//! Files are read once at startup and written by one task, in the order the
//! router asked, so a later listing is never overwritten by an earlier one.
//! Each write goes to a temporary file that is renamed into place, so a crash
//! leaves either the old document or the new one.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tokio::sync::mpsc;
use tracing::warn;

pub enum CacheOp {
    Write { server: String, document: Value },
    Delete { server: String },
}

fn file_for(dir: &Path, server: &str) -> Option<PathBuf> {
    kbi_names::validate_server_name(server).ok()?;
    Some(dir.join(format!("{server}.json")))
}

/// Read every cache document in `dir`. Unreadable or corrupt files are
/// logged and skipped; a missing directory is an empty cache.
pub fn load_all(dir: &Path) -> Vec<(String, Value)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut docs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(server) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".json"))
            .filter(|s| kbi_names::validate_server_name(s).is_ok())
            .map(str::to_string)
        else {
            continue;
        };
        let parsed = fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()));
        match parsed {
            Ok(document) => docs.push((server, document)),
            Err(e) => {
                warn!(path = %path.display(), error = %e, "ignoring an unreadable listing cache")
            }
        }
    }
    docs.sort_by(|a, b| a.0.cmp(&b.0));
    docs
}

/// Replace `server`'s cache document atomically.
pub fn write(dir: &Path, server: &str, document: &Value) -> io::Result<()> {
    let path = file_for(dir, server)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid server name"))?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{server}.json.tmp"));
    let mut file = fs::File::create(&tmp)?;
    file.write_all(serde_json::to_string(document)?.as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, &path)
}

pub fn delete(dir: &Path, server: &str) -> io::Result<()> {
    let Some(path) = file_for(dir, server) else {
        return Ok(());
    };
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Carry out cache operations in order until the queue closes.
pub async fn writer_loop(dir: PathBuf, mut rx: mpsc::UnboundedReceiver<CacheOp>) {
    while let Some(op) = rx.recv().await {
        let dir = dir.clone();
        let result = tokio::task::spawn_blocking(move || match op {
            CacheOp::Write { server, document } => {
                write(&dir, &server, &document).map_err(|e| (server, e))
            }
            CacheOp::Delete { server } => delete(&dir, &server).map_err(|e| (server, e)),
        })
        .await;
        if let Ok(Err((server, e))) = result {
            warn!(%server, error = %e, "listing cache update failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn write_load_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("listings");
        assert!(load_all(&cache).is_empty(), "a missing directory is empty");
        write(&cache, "postgres", &json!({"version": 1})).unwrap();
        write(&cache, "postgres", &json!({"version": 1, "n": 2})).unwrap();
        write(&cache, "core-fs", &json!({"version": 1})).unwrap();
        std::fs::write(cache.join("broken.json"), "{").unwrap();
        std::fs::write(cache.join("Not_A_Server.json"), "{}").unwrap();
        std::fs::write(cache.join(".postgres.json.tmp"), "{}").unwrap();
        let docs = load_all(&cache);
        let names: Vec<&str> = docs.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(names, ["core-fs", "postgres"]);
        assert_eq!(docs[1].1["n"], 2);
        delete(&cache, "postgres").unwrap();
        delete(&cache, "postgres").unwrap();
        assert_eq!(load_all(&cache).len(), 1);
        assert!(write(&cache, "../escape", &json!({})).is_err());
    }
}
