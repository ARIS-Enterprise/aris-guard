use rusqlite::params;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::db::Database;
use crate::errors::AppError;

/// Computes the hex-encoded SHA-256 digest of a file using buffered streaming I/O.
pub fn compute_file_sha256(path: &Path) -> Result<String, AppError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Looks up a previously scanned file verdict by SHA-256 in the local `hash_cache` table.
pub fn lookup_cached_verdict(db: &Database, sha256: &str) -> Option<(String, String)> {
    let conn = db.connection();
    let guard = conn.lock().ok()?;
    let mut stmt = guard
        .prepare("SELECT verdict, source FROM hash_cache WHERE sha256 = ?1")
        .ok()?;
    stmt.query_row(params![sha256], |row| {
        let verdict: String = row.get(0)?;
        let source: String = row.get(1)?;
        Ok((verdict, source))
    })
    .ok()
}

/// Stores or refreshes a SHA-256 verdict entry in the local `hash_cache` table.
pub fn cache_verdict(
    db: &Database,
    sha256: &str,
    verdict: &str,
    source: &str,
) -> Result<(), AppError> {
    let conn = db.connection();
    let guard = conn
        .lock()
        .map_err(|e| AppError::Internal(format!("Failed to lock DB for hash cache: {e}")))?;
    let now = chrono::Utc::now().to_rfc3339();
    guard.execute(
        "INSERT OR REPLACE INTO hash_cache (sha256, verdict, source, checked_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![sha256, verdict, source, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn test_hash_cache_roundtrip() {
        let db = Database::open_in_memory().expect("open test db");
        let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert!(lookup_cached_verdict(&db, sha).is_none());

        cache_verdict(&db, sha, "clean", "local_heuristics").expect("cache verdict");
        let cached = lookup_cached_verdict(&db, sha).expect("cached hit");
        assert_eq!(cached.0, "clean");
        assert_eq!(cached.1, "local_heuristics");
    }

    #[test]
    fn test_compute_file_sha256() {
        let path = std::env::temp_dir().join(format!("aris_hash_{}.txt", Uuid::new_v4()));
        std::fs::write(&path, b"").expect("write empty file");
        let digest = compute_file_sha256(&path).expect("sha256");
        assert_eq!(
            digest,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let _ = std::fs::remove_file(&path);
    }
}
