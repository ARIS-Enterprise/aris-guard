use serde::{Deserialize, Serialize};

use crate::cleaner::{self, format_bytes};
use crate::config::AppSettings;
use crate::db::Database;
use crate::errors::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemHealthMetrics {
    pub health_score: u32,
    pub health_status: String,
    pub protection_active: bool,
    pub last_scan_label: String,
    pub recoverable_bytes: u64,
    pub recoverable_formatted: String,
    pub startup_apps_enabled: usize,
    pub startup_heavy_count: usize,
    pub memory_working_set_mb: f64,
    pub memory_budget_mb: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEvent {
    pub id: String,
    pub event_type: String, // "scans" | "cleans" | "startup" | "system"
    pub title: String,
    pub detail: String,
    pub time: String,
}

#[cfg(windows)]
mod mem_native {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    pub fn current_working_set_mb() -> f64 {
        unsafe {
            let mut counters = ProcessMemoryCounters {
                cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
                ..Default::default()
            };
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) != 0 {
                let mb = counters.working_set_size as f64 / (1024.0 * 1024.0);
                (mb * 10.0).round() / 10.0
            } else {
                0.0
            }
        }
    }
}

fn current_working_set_mb() -> f64 {
    #[cfg(windows)]
    {
        mem_native::current_working_set_mb()
    }
    #[cfg(not(windows))]
    {
        0.0
    }
}

pub fn format_relative_time(rfc3339_ts: &str) -> String {
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(rfc3339_ts) else {
        return "Recent".to_string();
    };
    let elapsed = chrono::Utc::now().signed_duration_since(parsed.with_timezone(&chrono::Utc));
    let secs = elapsed.num_seconds().max(0);
    if secs < 60 {
        "Just now".to_string()
    } else if secs < 3600 {
        let mins = secs / 60;
        if mins == 1 {
            "1 min ago".to_string()
        } else {
            format!("{mins} mins ago")
        }
    } else if secs < 86_400 {
        let hrs = secs / 3600;
        if hrs == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{hrs} hours ago")
        }
    } else {
        let days = secs / 86_400;
        if days == 1 {
            "1 day ago".to_string()
        } else {
            format!("{days} days ago")
        }
    }
}

pub fn get_health_metrics(db: &Database, settings: &AppSettings) -> SystemHealthMetrics {
    let preview = cleaner::preview_cleanup();
    let startup_items = crate::startup_mgr::list_startup_apps();
    let startup_apps_enabled = startup_items.iter().filter(|i| i.enabled).count();
    let startup_heavy_count = startup_items
        .iter()
        .filter(|i| i.enabled && i.impact == "High")
        .count();

    let mut latest_scan_ts: Option<String> = None;
    let mut unresolved_malicious: i64 = 0;
    let mut unresolved_suspicious: i64 = 0;

    let conn = db.connection();
    if let Ok(guard) = conn.lock() {
        if let Ok(mut stmt) =
            guard.prepare("SELECT scanned_at FROM scan_results ORDER BY scanned_at DESC LIMIT 1")
        {
            if let Ok(ts) = stmt.query_row([], |r| r.get::<_, String>(0)) {
                latest_scan_ts = Some(ts);
            }
        }

        if let Ok(mut stmt) = guard.prepare(
            "SELECT
                COALESCE(SUM(CASE WHEN verdict = 'malicious' AND action != 'Quarantined' AND action != 'Deleted' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN verdict = 'suspicious' AND action != 'Quarantined' AND action != 'Deleted' THEN 1 ELSE 0 END), 0)
             FROM scan_results",
        ) {
            if let Ok((mal, susp)) = stmt.query_row([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))) {
                unresolved_malicious = mal;
                unresolved_suspicious = susp;
            }
        }
    }

    let protection_active = settings.scan_on_download;
    let last_scan_label = latest_scan_ts
        .as_deref()
        .map(format_relative_time)
        .unwrap_or_else(|| "No scans yet".to_string());

    // Compute dynamic health score out of 100 based on real telemetry
    let mut score: i32 = 100;
    if !protection_active {
        score -= 20;
    }
    score -= (unresolved_malicious.min(3) * 15) as i32;
    score -= (unresolved_suspicious.min(4) * 5) as i32;
    if preview.total_bytes > 1024 * 1024 * 1024 {
        score -= 6;
    } else if preview.total_bytes > 250 * 1024 * 1024 {
        score -= 3;
    }
    if startup_heavy_count > 3 {
        score -= ((startup_heavy_count - 3).min(4) * 2) as i32;
    }
    let health_score = score.clamp(0, 100) as u32;

    let health_status = if health_score >= 85 {
        "Good".to_string()
    } else if health_score >= 65 {
        "Fair".to_string()
    } else {
        "Needs Attention".to_string()
    };

    SystemHealthMetrics {
        health_score,
        health_status,
        protection_active,
        last_scan_label,
        recoverable_bytes: preview.total_bytes,
        recoverable_formatted: preview.total_formatted,
        startup_apps_enabled,
        startup_heavy_count,
        memory_working_set_mb: current_working_set_mb(),
        memory_budget_mb: 30.0,
    }
}

pub fn get_activity_events(db: &Database) -> Result<Vec<ActivityEvent>, AppError> {
    let mut events = Vec::new();

    let conn = db.connection();
    let guard = conn
        .lock()
        .map_err(|e| AppError::Internal(format!("Failed to lock DB: {e}")))?;

    // 1. Fetch recent scan results
    if let Ok(mut stmt) = guard.prepare(
        "SELECT path, verdict, size, scanned_at FROM scan_results ORDER BY scanned_at DESC LIMIT 8",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            let path: String = r.get(0)?;
            let verdict: String = r.get(1)?;
            let size: i64 = r.get(2)?;
            let scanned_at: String = r.get(3)?;
            Ok((path, verdict, size, scanned_at))
        }) {
            for (path, verdict, size, scanned_at) in rows.flatten() {
                let name = std::path::Path::new(&path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file");
                events.push(ActivityEvent {
                    id: uuid::Uuid::new_v4().to_string(),
                    event_type: "scans".to_string(),
                    title: format!("Scanned file: {name}"),
                    detail: format!("Verdict: {verdict} ({})", format_bytes(size.max(0) as u64)),
                    time: format_relative_time(&scanned_at),
                });
            }
        }
    }

    // 2. Fetch actions log
    if let Ok(mut stmt) = guard.prepare(
        "SELECT kind, detail_json, created_at FROM actions_log ORDER BY created_at DESC LIMIT 8",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            let kind: String = r.get(0)?;
            let detail: String = r.get(1)?;
            let created_at: String = r.get(2)?;
            Ok((kind, detail, created_at))
        }) {
            for (kind, _detail, created_at) in rows.flatten() {
                let time = format_relative_time(&created_at);
                match kind.as_str() {
                    "cleaner_run" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "cleans".to_string(),
                        title: "Temporary Files Cleaned".to_string(),
                        detail: "Safe cache cleanup executed, storage reclaimed".to_string(),
                        time,
                    }),
                    "smart_fix" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "system".to_string(),
                        title: "Smart Fix Automated Optimization".to_string(),
                        detail: "Temporary caches pruned and system health refreshed".to_string(),
                        time,
                    }),
                    "clear_scan_history" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "scans".to_string(),
                        title: "Security Inspection History Cleared".to_string(),
                        detail: "All inspection records were removed from history".to_string(),
                        time,
                    }),
                    "delete_threat_file" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "scans".to_string(),
                        title: "Threat File Eradicated".to_string(),
                        detail: "Threat file permanently removed from disk and records".to_string(),
                        time,
                    }),
                    "quarantine_threat" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "scans".to_string(),
                        title: "Threat Quarantined".to_string(),
                        detail: "Suspicious or malicious file isolated in vault".to_string(),
                        time,
                    }),
                    "restore_threat" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "scans".to_string(),
                        title: "Quarantined Item Restored".to_string(),
                        detail: "File restored from quarantine vault".to_string(),
                        time,
                    }),
                    "startup_toggle" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "startup".to_string(),
                        title: "Startup Item Updated".to_string(),
                        detail: "Modified Windows startup configuration".to_string(),
                        time,
                    }),
                    "memory_boost" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "system".to_string(),
                        title: "Memory Boost Executed".to_string(),
                        detail: "Trimmed background working sets to reclaim RAM".to_string(),
                        time,
                    }),
                    "deep_uninstaller" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "cleans".to_string(),
                        title: "Deep Uninstaller Cleanup".to_string(),
                        detail: "Removed residual files and registry leftovers".to_string(),
                        time,
                    }),
                    "ghost_eradication" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "cleans".to_string(),
                        title: "Ghost Trace Eradication".to_string(),
                        detail: "Wiped application traces, cache, and registry footprints"
                            .to_string(),
                        time,
                    }),
                    "delete_quarantine" => events.push(ActivityEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        event_type: "scans".to_string(),
                        title: "Quarantined Item Purged".to_string(),
                        detail: "Shredded and deleted isolated vault item".to_string(),
                        time,
                    }),
                    _ => {}
                }
            }
        }
    }

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_health_metrics_reflects_protection_setting() {
        let db = Database::open_in_memory().expect("open test db");
        let active_settings = AppSettings::default();
        let active_metrics = get_health_metrics(&db, &active_settings);
        assert!(active_metrics.protection_active);
        assert_eq!(active_metrics.last_scan_label, "No scans yet");

        let paused_settings = AppSettings {
            scan_on_download: false,
            ..Default::default()
        };
        let paused_metrics = get_health_metrics(&db, &paused_settings);
        assert!(!paused_metrics.protection_active);
        assert!(paused_metrics.health_score < active_metrics.health_score);
    }
}
