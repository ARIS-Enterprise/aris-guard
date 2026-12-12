use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Manager};

use crate::agent::AgentState;
use crate::commands::AppConfigState;
use crate::config::AutoQuarantine;
use crate::db::Database;
use crate::notifier;
use crate::quarantine;
use crate::scanner;

const PARTIAL_EXTENSIONS: &[&str] = &["crdownload", "part", "tmp", "opdownload", "download"];

/// Returns `true` if a file appears to be an in-progress browser download or temp artifact.
pub fn is_partial_download(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if PARTIAL_EXTENSIONS.contains(&ext.as_str()) {
        return true;
    }

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    name.starts_with("~$") || name.ends_with(".!ut")
}

/// Spawns the background real-time download folder watcher on Tauri's async runtime.
pub fn spawn_download_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut known_files: HashMap<PathBuf, (u64, SystemTime)> = HashMap::new();
        let mut pending_stability: HashMap<PathBuf, u64> = HashMap::new();

        // Snapshot initial folder contents so pre-existing files are not re-scanned on boot
        if let Some(cfg_state) = app.try_state::<AppConfigState>() {
            if let Ok(settings) = cfg_state.settings.lock() {
                for folder in &settings.watch_folders {
                    if let Ok(entries) = std::fs::read_dir(folder) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            if path.is_file() {
                                if let Ok(meta) = entry.metadata() {
                                    let modified =
                                        meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                                    known_files.insert(path, (meta.len(), modified));
                                }
                            }
                        }
                    }
                }
            }
        }

        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;

            let is_paused = app
                .try_state::<AgentState>()
                .map(|a| a.is_paused())
                .unwrap_or(false);
            if is_paused {
                continue;
            }

            let settings_snapshot = app
                .try_state::<AppConfigState>()
                .and_then(|s| s.settings.lock().ok().map(|g| g.clone()));
            let Some(settings) = settings_snapshot else {
                continue;
            };
            if !settings.scan_on_download {
                continue;
            }

            let mut ready_to_scan: Vec<PathBuf> = Vec::new();

            for folder in &settings.watch_folders {
                let Ok(entries) = std::fs::read_dir(folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() || is_partial_download(&path) {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    let size = meta.len();
                    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);

                    if let Some((prev_size, prev_mod)) = known_files.get(&path) {
                        if *prev_size == size && *prev_mod == modified {
                            continue;
                        }
                    }

                    // Require file size to remain stable across consecutive poll ticks
                    match pending_stability.get(&path) {
                        Some(&last_size) if last_size == size && size > 0 => {
                            pending_stability.remove(&path);
                            known_files.insert(path.clone(), (size, modified));
                            ready_to_scan.push(path);
                        }
                        _ => {
                            pending_stability.insert(path, size);
                        }
                    }
                }
            }

            // Cap batch per tick to preserve idle CPU/RAM budget
            for file_path in ready_to_scan.into_iter().take(4) {
                let Some(db) = app.try_state::<Database>() else {
                    continue;
                };
                let path_str = file_path.to_string_lossy().to_string();
                let db_clone = db.inner().clone();
                let scan_res = tauri::async_runtime::spawn_blocking(move || {
                    scanner::scan_file_path(&path_str, &db_clone)
                })
                .await;

                if let Ok(Ok(item)) = scan_res {
                    if item.verdict == "malicious" {
                        if settings.auto_quarantine == AutoQuarantine::Always {
                            let reason =
                                item.reasons.first().cloned().unwrap_or_else(|| {
                                    "Real-time sentinel threat match".to_string()
                                });
                            let _ = quarantine::quarantine_file(&item.path, &reason, db.inner());
                        }
                        if settings.notifications {
                            notifier::notify_user(
                                &app,
                                "ARIS Guard: Threat Blocked",
                                &format!(
                                    "{} was flagged ({})",
                                    item.file_name,
                                    item.reasons
                                        .first()
                                        .map(String::as_str)
                                        .unwrap_or("malicious")
                                ),
                            );
                        }
                    } else if item.verdict == "suspicious" && settings.notifications {
                        notifier::notify_user(
                            &app,
                            "ARIS Guard: Suspicious Download",
                            &format!(
                                "Review {} before running (score {}/100).",
                                item.file_name, item.score
                            ),
                        );
                    }
                }
            }

            // Prevent unbounded growth of tracking maps
            if known_files.len() > 2048 {
                known_files.retain(|p, _| p.exists());
            }
            if pending_stability.len() > 512 {
                pending_stability.retain(|p, _| p.exists());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_partial_download_detection() {
        assert!(is_partial_download(Path::new("setup.exe.crdownload")));
        assert!(is_partial_download(Path::new("archive.zip.part")));
        assert!(is_partial_download(Path::new("~$report.docx")));
        assert!(!is_partial_download(Path::new("installer.exe")));
    }
}
