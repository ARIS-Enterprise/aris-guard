use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// Dispatches a native desktop notification when enabled by user preferences.
pub fn notify_user(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!("Failed to display notification '{title}': {e}");
    }
}
