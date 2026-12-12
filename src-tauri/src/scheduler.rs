use std::time::Duration;
use tauri::{AppHandle, Manager};

use crate::agent::AgentState;
use crate::cleaner;
use crate::commands::AppConfigState;
use crate::db::Database;

const STARTUP_DELAY_SECS: u64 = 90;
const DAILY_CHECK_INTERVAL_SECS: u64 = 6 * 3600;

/// Returns `true` if a background cleaner run has already been logged within the last 24 hours.
pub fn ran_cleaner_within_24h(db: &Database) -> bool {
    let conn = db.connection();
    let Ok(guard) = conn.lock() else {
        return false;
    };
    let Ok(mut stmt) = guard.prepare(
        "SELECT created_at FROM actions_log WHERE kind = 'cleaner_run' ORDER BY created_at DESC LIMIT 1",
    ) else {
        return false;
    };
    let Ok(last_ts) = stmt.query_row([], |r| r.get::<_, String>(0)) else {
        return false;
    };
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(&last_ts) else {
        return false;
    };
    let age = chrono::Utc::now().signed_duration_since(parsed.with_timezone(&chrono::Utc));
    age.num_hours() < 24
}

/// Spawns the background maintenance scheduler with a 90-second startup delay and 24-hour gating.
pub fn spawn_maintenance_scheduler(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(STARTUP_DELAY_SECS)).await;

        loop {
            let is_paused = app
                .try_state::<AgentState>()
                .map(|a| a.is_paused())
                .unwrap_or(false);

            if !is_paused {
                let settings_opt = app
                    .try_state::<AppConfigState>()
                    .and_then(|s| s.settings.lock().ok().map(|g| g.clone()));
                let db_opt = app.try_state::<Database>().map(|d| d.inner().clone());

                if let (Some(settings), Some(db)) = (settings_opt, db_opt) {
                    if settings.cleaner_on_startup
                        && !settings.cleaner_categories.is_empty()
                        && !ran_cleaner_within_24h(&db)
                    {
                        let cats = settings.cleaner_categories.clone();
                        let res = tauri::async_runtime::spawn_blocking(move || {
                            cleaner::execute_cleanup(&cats, &db)
                        })
                        .await;

                        if let Ok(Ok(summary)) = res {
                            tracing::info!(
                                "Scheduled cleanup finished: {} files ({})",
                                summary.cleaned_files,
                                summary.reclaimed_formatted
                            );
                        }
                    }
                }
            }

            tokio::time::sleep(Duration::from_secs(DAILY_CHECK_INTERVAL_SECS)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    #[test]
    fn test_daily_cleaner_gate() {
        let db = Database::open_in_memory().expect("open test db");
        assert!(!ran_cleaner_within_24h(&db));

        let conn = db.connection();
        {
            let guard = conn.lock().unwrap();
            guard
                .execute(
                    "INSERT INTO actions_log (id, kind, detail_json, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        "sched-test-1",
                        "cleaner_run",
                        "{}",
                        chrono::Utc::now().to_rfc3339()
                    ],
                )
                .unwrap();
        }
        assert!(ran_cleaner_within_24h(&db));
    }
}
