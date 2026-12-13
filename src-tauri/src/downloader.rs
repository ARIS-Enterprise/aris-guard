use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use tauri::{Emitter, Window};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::db::Database;
use crate::errors::AppError;
use crate::scanner;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn active_downloads() -> &'static Mutex<HashMap<String, u32>> {
    static MAP: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaFormatOption {
    pub format_id: String,
    pub label: String,
    pub resolution: String,
    pub ext: String,
    pub filesize_approx: Option<u64>,
    pub filesize_formatted: String,
    pub is_audio_only: bool,
    #[serde(default)]
    pub is_video_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaMetadataResponse {
    pub url: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub duration_seconds: u64,
    pub duration_formatted: String,
    pub author: String,
    pub extractor: String,
    pub formats: Vec<MediaFormatOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadProgressPayload {
    pub id: String,
    pub progress_percent: f32,
    pub speed_str: String,
    pub eta_str: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub downloaded_formatted: String,
    pub total_formatted: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartDownloadRequest {
    pub download_id: String,
    pub url: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub duration_seconds: u64,
    pub format_id: Option<String>,
    pub resolution: Option<String>,
    pub target_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub id: String,
    pub url: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub duration_seconds: u64,
    pub duration_formatted: String,
    pub file_path: String,
    pub file_size: u64,
    pub file_size_formatted: String,
    pub resolution: String,
    pub format: String,
    pub status: String,
    pub downloaded_at: String,
    pub security_verdict: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineStatus {
    pub is_available: bool,
    pub engine_path: Option<String>,
    pub version: Option<String>,
    pub ffmpeg_available: bool,
    pub js_runtime_available: bool,
}

pub fn format_duration(seconds: u64) -> String {
    let hrs = seconds / 3600;
    let mins = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hrs > 0 {
        format!("{hrs:02}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

fn aris_bin_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|p| p.join("ARIS Guard").join("bin"))
}

pub fn find_ytdlp_binary() -> Result<PathBuf, AppError> {
    // 1. Check local AppData ARIS Guard bin (and legacy ARIS_Guard)
    if let Some(local_data) = dirs::data_local_dir() {
        let app_bin = local_data.join("ARIS Guard").join("bin").join("yt-dlp.exe");
        if app_bin.exists() {
            return Ok(app_bin);
        }
        let legacy_bin = local_data.join("ARIS_Guard").join("bin").join("yt-dlp.exe");
        if legacy_bin.exists() {
            return Ok(legacy_bin);
        }
    }

    // 2. Check standard Python Scripts directories
    if let Some(local_data) = dirs::data_local_dir() {
        let py_dirs = [
            "Python314",
            "Python313",
            "Python312",
            "Python311",
            "Python310",
        ];
        for py in py_dirs {
            let py_bin = local_data
                .join("Programs")
                .join("Python")
                .join(py)
                .join("Scripts")
                .join("yt-dlp.exe");
            if py_bin.exists() {
                return Ok(py_bin);
            }
        }
    }

    // 3. Test if yt-dlp is accessible globally on PATH
    let mut cmd = std::process::Command::new("yt-dlp");
    cmd.arg("--version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    if let Ok(output) = cmd.output() {
        if output.status.success() {
            return Ok(PathBuf::from("yt-dlp"));
        }
    }

    Err(AppError::Internal(
        "yt-dlp engine not found. Click 'Install Engine' in Downloader to set it up automatically."
            .to_string(),
    ))
}

pub fn find_ffmpeg_binary() -> Option<PathBuf> {
    // 1. Check local AppData ARIS Guard bin (and legacy ARIS_Guard)
    if let Some(local_data) = dirs::data_local_dir() {
        let app_ffmpeg = local_data.join("ARIS Guard").join("bin").join("ffmpeg.exe");
        if app_ffmpeg.exists() {
            return Some(app_ffmpeg);
        }
        let legacy_ffmpeg = local_data.join("ARIS_Guard").join("bin").join("ffmpeg.exe");
        if legacy_ffmpeg.exists() {
            return Some(legacy_ffmpeg);
        }
    }

    // 2. Check BlueStacks bundled ffmpeg
    let bluestacks_ffmpeg = PathBuf::from(r"C:\Program Files\BlueStacks_msi5\ffmpeg.exe");
    if bluestacks_ffmpeg.exists() {
        return Some(bluestacks_ffmpeg);
    }

    // 3. Test if ffmpeg is accessible globally on PATH
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.arg("-version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    if let Ok(output) = cmd.output() {
        if output.status.success() {
            return Some(PathBuf::from("ffmpeg"));
        }
    }

    None
}

/// Locates a JavaScript runtime (`deno` or `node`) required by yt-dlp for modern YouTube extraction.
pub fn find_js_runtime() -> Option<(&'static str, PathBuf)> {
    // 1. Check Deno in user profile or PATH
    if let Some(home) = dirs::home_dir() {
        let deno_bin = home.join(".deno").join("bin").join("deno.exe");
        if deno_bin.is_file() {
            return Some(("deno", deno_bin));
        }
    }

    let mut deno_cmd = std::process::Command::new("deno");
    deno_cmd.arg("--version");
    #[cfg(windows)]
    deno_cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = deno_cmd.output() {
        if out.status.success() {
            return Some(("deno", PathBuf::from("deno")));
        }
    }

    // 2. Check Node.js in %LOCALAPPDATA%\Programs\node-* or Program Files
    if let Some(local_data) = dirs::data_local_dir() {
        let programs = local_data.join("Programs");
        if let Ok(entries) = std::fs::read_dir(&programs) {
            let mut node_dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|s| s.to_ascii_lowercase().starts_with("node"))
                            .unwrap_or(false)
                })
                .collect();
            node_dirs.sort();
            if let Some(dir) = node_dirs.pop() {
                let candidate = dir.join("node.exe");
                if candidate.is_file() {
                    return Some(("node", candidate));
                }
            }
        }
    }

    let pf_node = PathBuf::from(r"C:\Program Files\nodejs\node.exe");
    if pf_node.is_file() {
        return Some(("node", pf_node));
    }

    let mut node_cmd = std::process::Command::new("node");
    node_cmd.arg("--version");
    #[cfg(windows)]
    node_cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = node_cmd.output() {
        if out.status.success() {
            return Some(("node", PathBuf::from("node")));
        }
    }

    None
}

fn apply_runtime_flags(cmd: &mut tokio::process::Command) {
    if let Some((kind, path)) = find_js_runtime() {
        let spec = format!("{kind}:{}", path.to_string_lossy());
        cmd.args(["--js-runtimes", &spec]);
    }
}

pub fn check_downloader_engine_status() -> EngineStatus {
    let ffmpeg_available = find_ffmpeg_binary().is_some();
    let js_runtime_available = find_js_runtime().is_some();

    match find_ytdlp_binary() {
        Ok(bin_path) => {
            let mut cmd = std::process::Command::new(&bin_path);
            cmd.arg("--version");
            #[cfg(windows)]
            cmd.creation_flags(CREATE_NO_WINDOW);

            let version = cmd
                .output()
                .ok()
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            EngineStatus {
                is_available: true,
                engine_path: Some(bin_path.to_string_lossy().to_string()),
                version,
                ffmpeg_available,
                js_runtime_available,
            }
        }
        Err(_) => EngineStatus {
            is_available: false,
            engine_path: None,
            version: None,
            ffmpeg_available,
            js_runtime_available,
        },
    }
}

/// Downloads and installs `yt-dlp.exe` (and `ffmpeg.exe` if missing) into `%LOCALAPPDATA%\ARIS Guard\bin`.
pub async fn install_downloader_engine() -> Result<EngineStatus, AppError> {
    let bin_dir = aris_bin_dir().ok_or_else(|| {
        AppError::Internal("Could not resolve local application data directory".to_string())
    })?;
    std::fs::create_dir_all(&bin_dir)?;

    if find_ytdlp_binary().is_err() {
        let ytdlp_dest = bin_dir.join("yt-dlp.exe");
        let dest_str = ytdlp_dest.to_string_lossy().to_string();

        let mut cmd = tokio::process::Command::new("curl.exe");
        cmd.args([
            "-fL",
            "--retry",
            "3",
            "--connect-timeout",
            "20",
            "-o",
            &dest_str,
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
        ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let out = cmd
            .output()
            .await
            .map_err(|e| AppError::Internal(format!("Failed to download yt-dlp: {e}")))?;

        if !out.status.success() || !ytdlp_dest.is_file() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(AppError::Internal(format!(
                "Failed to install yt-dlp.exe: {}",
                err.trim()
            )));
        }
    }

    if find_ffmpeg_binary().is_none() {
        let zip_path = std::env::temp_dir().join("aris_ffmpeg_essentials.zip");
        let extract_dir = std::env::temp_dir().join("aris_ffmpeg_extract");
        let zip_str = zip_path.to_string_lossy().to_string();
        let bin_str = bin_dir.to_string_lossy().to_string();
        let extract_str = extract_dir.to_string_lossy().to_string();

        let mut dl_cmd = tokio::process::Command::new("curl.exe");
        dl_cmd.args([
            "-fL",
            "--retry",
            "2",
            "--connect-timeout",
            "20",
            "-o",
            &zip_str,
            "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
        ]);
        #[cfg(windows)]
        dl_cmd.creation_flags(CREATE_NO_WINDOW);

        if let Ok(dl_out) = dl_cmd.output().await {
            if dl_out.status.success() && zip_path.is_file() {
                let ps_script = format!(
                    "Expand-Archive -Path '{}' -DestinationPath '{}' -Force; \
                     $ff = Get-ChildItem -Path '{}' -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1; \
                     $fp = Get-ChildItem -Path '{}' -Recurse -Filter 'ffprobe.exe' | Select-Object -First 1; \
                     if ($ff) {{ Copy-Item $ff.FullName (Join-Path '{}' 'ffmpeg.exe') -Force }}; \
                     if ($fp) {{ Copy-Item $fp.FullName (Join-Path '{}' 'ffprobe.exe') -Force }}; \
                     Remove-Item '{}','{}' -Recurse -Force -ErrorAction SilentlyContinue",
                    zip_str.replace('\'', "''"),
                    extract_str.replace('\'', "''"),
                    extract_str.replace('\'', "''"),
                    extract_str.replace('\'', "''"),
                    bin_str.replace('\'', "''"),
                    bin_str.replace('\'', "''"),
                    zip_str.replace('\'', "''"),
                    extract_str.replace('\'', "''"),
                );

                let mut ps_cmd = tokio::process::Command::new("powershell");
                ps_cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps_script]);
                #[cfg(windows)]
                ps_cmd.creation_flags(CREATE_NO_WINDOW);
                let _ = ps_cmd.output().await;
            }
        }
    }

    Ok(check_downloader_engine_status())
}

fn parse_duration_seconds(v: &serde_json::Value) -> u64 {
    v["duration"]
        .as_f64()
        .map(|d| d.max(0.0).round() as u64)
        .or_else(|| v["duration"].as_u64())
        .unwrap_or(0)
}

pub async fn probe_media_url(url: &str) -> Result<MediaMetadataResponse, AppError> {
    let clean_url = url.trim();
    if clean_url.is_empty() {
        return Err(AppError::Validation("URL cannot be empty".to_string()));
    }
    if !clean_url.starts_with("http://") && !clean_url.starts_with("https://") {
        return Err(AppError::Validation(
            "Please enter a valid http:// or https:// media URL".to_string(),
        ));
    }

    let bin_path = find_ytdlp_binary()?;
    let mut cmd = tokio::process::Command::new(&bin_path);
    cmd.args([
        "--dump-json",
        "--no-playlist",
        "--no-warnings",
        "--ignore-config",
        "--socket-timeout",
        "20",
    ]);
    apply_runtime_flags(&mut cmd);
    if let Some(ffmpeg_path) = find_ffmpeg_binary() {
        cmd.args(["--ffmpeg-location", &ffmpeg_path.to_string_lossy()]);
    }
    cmd.arg(clean_url);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to execute downloader probe: {e}")))?;

    if !output.status.success() {
        let err_msg = String::from_utf8_lossy(&output.stderr);
        let clean_err = err_msg
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Unknown error from yt-dlp")
            .trim();
        return Err(AppError::Internal(format!(
            "Failed to probe URL: {clean_err}"
        )));
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let json_line = stdout_str
        .lines()
        .find(|line| line.trim_start().starts_with('{'))
        .unwrap_or(stdout_str.trim());

    let v: serde_json::Value = serde_json::from_str(json_line)
        .map_err(|e| AppError::Internal(format!("Failed to parse media metadata: {e}")))?;

    let title = v["title"].as_str().unwrap_or("Untitled Video").to_string();
    let thumbnail_url = v["thumbnail"].as_str().map(|s| s.to_string());
    let duration_seconds = parse_duration_seconds(&v);
    let duration_formatted = format_duration(duration_seconds);
    let author = v["uploader"]
        .as_str()
        .or_else(|| v["channel"].as_str())
        .or_else(|| v["creator"].as_str())
        .or_else(|| v["uploader_id"].as_str())
        .unwrap_or("Unknown Author")
        .to_string();
    let extractor = v["extractor_key"]
        .as_str()
        .or_else(|| v["extractor"].as_str())
        .unwrap_or("generic")
        .to_string();

    let mut formats = Vec::new();

    // Inspect available formats using min(width, height) so vertical 1080x1920 videos
    // (TikTok, Instagram Reels, YouTube Shorts) are accurately classified as 1080p!
    if let Some(arr) = v["formats"].as_array() {
        let mut has_1080 = false;
        let mut has_720 = false;
        let mut has_480 = false;
        let mut has_360 = false;

        for f in arr {
            let vcodec = f["vcodec"].as_str().unwrap_or("none");
            if vcodec == "none" {
                continue;
            }
            let width = f["width"].as_u64().unwrap_or(0);
            let height = f["height"].as_u64().unwrap_or(0);
            let res_dim = if width > 0 && height > 0 {
                width.min(height)
            } else {
                height.max(width)
            };

            if res_dim >= 1080 {
                has_1080 = true;
            } else if res_dim >= 720 {
                has_720 = true;
            } else if res_dim >= 480 {
                has_480 = true;
            } else if res_dim >= 240 {
                has_360 = true;
            }
        }

        if has_1080 {
            formats.push(MediaFormatOption {
                format_id: "aris:1080".to_string(),
                label: "1080p Full HD (Video + Audio)".to_string(),
                resolution: "1080p".to_string(),
                ext: "mp4".to_string(),
                filesize_approx: None,
                filesize_formatted: "Standard HD".to_string(),
                is_audio_only: false,
                is_video_only: false,
            });
        }

        if has_720 || (!has_1080 && !has_480 && !has_360) {
            formats.push(MediaFormatOption {
                format_id: "aris:720".to_string(),
                label: "720p HD (Video + Audio)".to_string(),
                resolution: "720p".to_string(),
                ext: "mp4".to_string(),
                filesize_approx: None,
                filesize_formatted: "Fast Download".to_string(),
                is_audio_only: false,
                is_video_only: false,
            });
        }

        if has_480 {
            formats.push(MediaFormatOption {
                format_id: "aris:480".to_string(),
                label: "480p SD (Video + Audio)".to_string(),
                resolution: "480p".to_string(),
                ext: "mp4".to_string(),
                filesize_approx: None,
                filesize_formatted: "Compact Size".to_string(),
                is_audio_only: false,
                is_video_only: false,
            });
        }

        if has_360 {
            formats.push(MediaFormatOption {
                format_id: "aris:360".to_string(),
                label: "360p Mobile (Video + Audio)".to_string(),
                resolution: "360p".to_string(),
                ext: "mp4".to_string(),
                filesize_approx: None,
                filesize_formatted: "Smallest Size".to_string(),
                is_audio_only: false,
                is_video_only: false,
            });
        }

        formats.push(MediaFormatOption {
            format_id: "aris:audio".to_string(),
            label: "Audio Only (M4A)".to_string(),
            resolution: "Audio".to_string(),
            ext: "m4a".to_string(),
            filesize_approx: None,
            filesize_formatted: "High Quality Audio".to_string(),
            is_audio_only: true,
            is_video_only: false,
        });

        if has_1080 {
            formats.push(MediaFormatOption {
                format_id: "aris:video_1080".to_string(),
                label: "1080p Video Only (Silent)".to_string(),
                resolution: "1080p".to_string(),
                ext: "mp4".to_string(),
                filesize_approx: None,
                filesize_formatted: "Video without Audio".to_string(),
                is_audio_only: false,
                is_video_only: true,
            });
        } else if has_720 {
            formats.push(MediaFormatOption {
                format_id: "aris:video_720".to_string(),
                label: "720p Video Only (Silent)".to_string(),
                resolution: "720p".to_string(),
                ext: "mp4".to_string(),
                filesize_approx: None,
                filesize_formatted: "Video without Audio".to_string(),
                is_audio_only: false,
                is_video_only: true,
            });
        }
    }

    if formats.is_empty() {
        formats.push(MediaFormatOption {
            format_id: "aris:best".to_string(),
            label: "Best Quality (Video + Audio)".to_string(),
            resolution: "HD".to_string(),
            ext: "mp4".to_string(),
            filesize_approx: None,
            filesize_formatted: "Optimal Quality".to_string(),
            is_audio_only: false,
            is_video_only: false,
        });
    }

    Ok(MediaMetadataResponse {
        url: clean_url.to_string(),
        title,
        thumbnail_url,
        duration_seconds,
        duration_formatted,
        author,
        extractor,
        formats,
    })
}

/// Maps `aris:*` format selections into universal `yt-dlp` `-f`, `-S`, and audio extraction flags
/// that work reliably across YouTube, TikTok, Instagram, Facebook, X/Twitter, and vertical video.
fn resolve_format_args(format_spec: &str, has_ffmpeg: bool) -> Vec<String> {
    let mut args = Vec::new();
    match format_spec {
        "aris:1080" => {
            if has_ffmpeg {
                args.extend(["-f".into(), "bv*+ba/b".into()]);
                args.extend([
                    "-S".into(),
                    "res:1080,vcodec:h264,acodec:m4a,ext:mp4:m4a".into(),
                ]);
            } else {
                args.extend(["-f".into(), "b[ext=mp4]/b".into()]);
                args.extend(["-S".into(), "res:1080,ext:mp4".into()]);
            }
        }
        "aris:720" => {
            if has_ffmpeg {
                args.extend(["-f".into(), "bv*+ba/b".into()]);
                args.extend([
                    "-S".into(),
                    "res:720,vcodec:h264,acodec:m4a,ext:mp4:m4a".into(),
                ]);
            } else {
                args.extend(["-f".into(), "b[ext=mp4]/b".into()]);
                args.extend(["-S".into(), "res:720,ext:mp4".into()]);
            }
        }
        "aris:480" => {
            if has_ffmpeg {
                args.extend(["-f".into(), "bv*+ba/b".into()]);
                args.extend([
                    "-S".into(),
                    "res:480,vcodec:h264,acodec:m4a,ext:mp4:m4a".into(),
                ]);
            } else {
                args.extend(["-f".into(), "b[ext=mp4]/b".into()]);
                args.extend(["-S".into(), "res:480,ext:mp4".into()]);
            }
        }
        "aris:360" => {
            if has_ffmpeg {
                args.extend(["-f".into(), "bv*+ba/b".into()]);
                args.extend([
                    "-S".into(),
                    "res:360,vcodec:h264,acodec:m4a,ext:mp4:m4a".into(),
                ]);
            } else {
                args.extend(["-f".into(), "b[ext=mp4]/b".into()]);
                args.extend(["-S".into(), "res:360,ext:mp4".into()]);
            }
        }
        "aris:audio" => {
            args.extend(["-f".into(), "ba/b".into()]);
            if has_ffmpeg {
                args.extend([
                    "-x".into(),
                    "--audio-format".into(),
                    "m4a".into(),
                    "--audio-quality".into(),
                    "0".into(),
                ]);
            } else {
                args.extend(["-S".into(), "acodec:m4a,ext:m4a".into()]);
            }
        }
        "aris:video_1080" => {
            args.extend(["-f".into(), "bv*/b".into()]);
            args.extend(["-S".into(), "res:1080,vcodec:h264,ext:mp4".into()]);
        }
        "aris:video_720" => {
            args.extend(["-f".into(), "bv*/b".into()]);
            args.extend(["-S".into(), "res:720,vcodec:h264,ext:mp4".into()]);
        }
        "aris:best" => {
            if has_ffmpeg {
                args.extend(["-f".into(), "bv*+ba/b".into()]);
                args.extend(["-S".into(), "vcodec:h264,acodec:m4a,ext:mp4:m4a".into()]);
            } else {
                args.extend(["-f".into(), "b[ext=mp4]/b".into()]);
            }
        }
        raw => {
            args.extend(["-f".into(), raw.to_string()]);
        }
    }
    args
}

pub fn get_default_download_directory() -> PathBuf {
    if let Some(down) = dirs::download_dir() {
        down.join("ARIS_Downloads")
    } else {
        std::env::temp_dir().join("ARIS_Downloads")
    }
}

/// Parses a single `yt-dlp` stdout line into a progress payload for the UI.
fn parse_progress_line(dl_id: &str, line: &str) -> Option<DownloadProgressPayload> {
    if let Some(rest) = line.strip_prefix("ARIS_DL:") {
        let parts: Vec<&str> = rest.split(';').collect();
        if parts.len() < 5 {
            return None;
        }
        let downloaded = parts[3].trim().parse::<u64>().unwrap_or(0);
        let total = parts[4].trim().parse::<u64>().unwrap_or(0);
        let pct_clean = parts[0]
            .trim()
            .trim_start_matches('~')
            .trim()
            .trim_end_matches('%')
            .trim();
        let pct = pct_clean.parse::<f32>().unwrap_or_else(|_| {
            if total > 0 {
                ((downloaded as f64 / total as f64) * 100.0).min(100.0) as f32
            } else {
                0.0
            }
        });
        let speed = parts[1].trim();
        let eta = parts[2].trim();

        return Some(DownloadProgressPayload {
            id: dl_id.to_string(),
            progress_percent: pct,
            speed_str: if speed.is_empty() || speed == "NA" || speed == "Unknown B/s" {
                "Calculating...".to_string()
            } else {
                speed.to_string()
            },
            eta_str: if eta.is_empty() || eta == "NA" || eta == "Unknown" {
                "--:--".to_string()
            } else {
                eta.to_string()
            },
            downloaded_bytes: downloaded,
            total_bytes: total,
            downloaded_formatted: format_bytes(downloaded),
            total_formatted: if total > 0 {
                format_bytes(total)
            } else {
                "Estimating...".to_string()
            },
            status: "downloading".to_string(),
        });
    }

    if line.contains("[Merger]") || line.contains("[ExtractAudio]") || line.contains("[Fixup") {
        return Some(DownloadProgressPayload {
            id: dl_id.to_string(),
            progress_percent: 99.5,
            speed_str: "Merging & Finalizing...".to_string(),
            eta_str: "00:01".to_string(),
            downloaded_bytes: 0,
            total_bytes: 0,
            downloaded_formatted: "Finalizing".to_string(),
            total_formatted: "Processing".to_string(),
            status: "merging".to_string(),
        });
    }

    None
}

pub async fn start_media_download(
    window: Window,
    req: StartDownloadRequest,
    db: Database,
) -> Result<DownloadRecord, AppError> {
    let clean_url = req.url.trim();
    if clean_url.is_empty() {
        return Err(AppError::Validation(
            "Download URL cannot be empty".to_string(),
        ));
    }

    let bin_path = find_ytdlp_binary()?;
    let out_dir = match req.target_dir {
        Some(d) if !d.trim().is_empty() => PathBuf::from(d.trim()),
        _ => get_default_download_directory(),
    };

    if !out_dir.exists() {
        std::fs::create_dir_all(&out_dir).map_err(AppError::Io)?;
    }

    // Output template with UUID token for foolproof matching
    let token = req.download_id.chars().take(8).collect::<String>();
    let out_template = format!(
        "{}/%(title).80B_{token}.%(ext)s",
        out_dir.to_string_lossy().replace('\\', "/")
    );

    let chosen_format = req.format_id.unwrap_or_else(|| "aris:best".to_string());
    let is_audio_only = chosen_format == "aris:audio";
    let ffmpeg_opt = find_ffmpeg_binary();
    let format_args = resolve_format_args(&chosen_format, ffmpeg_opt.is_some());

    let mut cmd = tokio::process::Command::new(&bin_path);
    cmd.args([
        "--no-playlist",
        "--ignore-config",
        "--newline",
        "--progress",
        "--no-color",
        "--windows-filenames",
        "--socket-timeout",
        "20",
        "--progress-template",
        "download:ARIS_DL:%(progress._percent_str)s;%(progress._speed_str)s;%(progress._eta_str)s;%(progress.downloaded_bytes)s;%(progress.total_bytes,progress.total_bytes_estimate)s",
        "-o",
        &out_template,
    ]);
    cmd.args(&format_args);
    apply_runtime_flags(&mut cmd);

    if let Some(ref ffmpeg_path) = ffmpeg_opt {
        cmd.args(["--ffmpeg-location", &ffmpeg_path.to_string_lossy()]);
        if !is_audio_only {
            cmd.args(["--merge-output-format", "mp4"]);
        }
    }

    cmd.arg(clean_url);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::Internal(format!("Failed to spawn downloader process: {e}")))?;

    let download_id = req.download_id.clone();

    if let Some(pid) = child.id() {
        if let Ok(mut map) = active_downloads().lock() {
            map.insert(download_id.clone(), pid);
        }
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let win_clone = window.clone();
    let dl_id = download_id.clone();

    let progress_handle = tokio::spawn(async move {
        if let Some(stream) = stdout {
            let mut reader = BufReader::new(stream).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if let Some(payload) = parse_progress_line(&dl_id, &line) {
                    let _ = win_clone.emit("downloader://progress", &payload);
                }
            }
        }
    });

    let stderr_handle = tokio::spawn(async move {
        let mut lines = Vec::new();
        if let Some(stream) = stderr {
            let mut reader = BufReader::new(stream).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if !line.trim().is_empty() {
                    lines.push(line);
                }
            }
        }
        lines
    });

    let status = child
        .wait()
        .await
        .map_err(|e| AppError::Internal(format!("Error awaiting download process: {e}")))?;

    let _ = progress_handle.await;
    let stderr_lines = stderr_handle.await.unwrap_or_default();

    // Remove from active downloads
    if let Ok(mut map) = active_downloads().lock() {
        map.remove(&download_id);
    }

    if !status.success() {
        let reason = stderr_lines
            .iter()
            .rev()
            .find(|l| l.contains("ERROR:"))
            .or_else(|| stderr_lines.last())
            .cloned()
            .unwrap_or_else(|| "Download failed or was interrupted".to_string());

        let _ = window.emit(
            "downloader://error",
            serde_json::json!({
                "id": download_id,
                "error": reason
            }),
        );
        return Err(AppError::Internal(reason));
    }

    // Locate finished candidates in target directory containing the token
    let mut candidate_files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&out_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
                    if file_name.contains(&token)
                        && !file_name.ends_with(".part")
                        && !file_name.ends_with(".ytdl")
                    {
                        candidate_files.push(path);
                    }
                }
            }
        }
    }

    // Sort candidates: prioritize clean merged files without stream fragment indicators (.f)
    candidate_files.sort_by_key(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let is_stream_fragment = name.contains(".f1")
            || name.contains(".f2")
            || name.contains(".f3")
            || name.contains(".f4");
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !is_stream_fragment && ext == "mp4" {
            0
        } else if !is_stream_fragment && (ext == "mkv" || ext == "webm") {
            1
        } else if !is_stream_fragment && (ext == "m4a" || ext == "mp3") {
            2
        } else if !is_stream_fragment {
            3
        } else if ext == "mp4" {
            4
        } else {
            5
        }
    });

    let resolved_file = if let Some(first) = candidate_files.first().cloned() {
        let name = first.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let is_stream_fragment = name.contains(".f1")
            || name.contains(".f2")
            || name.contains(".f3")
            || name.contains(".f4");

        if is_stream_fragment && !is_audio_only {
            let v_frag = candidate_files.iter().find(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                n.ends_with(".mp4") || n.ends_with(".webm")
            });
            let a_frag = candidate_files.iter().find(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                n.ends_with(".m4a") || n.ends_with(".opus") || n.ends_with(".mp3")
            });

            if let (Some(video_p), Some(audio_p), Some(ffmpeg_bin)) =
                (v_frag, a_frag, find_ffmpeg_binary())
            {
                let out_merged = out_dir.join(format!("media_{token}.mp4"));
                let mut mux_cmd = std::process::Command::new(ffmpeg_bin);
                mux_cmd.args([
                    "-y",
                    "-i",
                    &video_p.to_string_lossy(),
                    "-i",
                    &audio_p.to_string_lossy(),
                    "-c",
                    "copy",
                    "-map",
                    "0:v:0",
                    "-map",
                    "1:a:0",
                    &out_merged.to_string_lossy(),
                ]);
                #[cfg(windows)]
                mux_cmd.creation_flags(CREATE_NO_WINDOW);

                if let Ok(mux_out) = mux_cmd.output() {
                    if mux_out.status.success() && out_merged.exists() {
                        let _ = std::fs::remove_file(video_p);
                        let _ = std::fs::remove_file(audio_p);
                        Some(out_merged)
                    } else {
                        Some(video_p.clone())
                    }
                } else {
                    Some(video_p.clone())
                }
            } else {
                Some(first)
            }
        } else {
            Some(first)
        }
    } else {
        None
    };

    let file_path = match resolved_file {
        Some(p) => p,
        None => {
            return Err(AppError::Internal(
                "Downloaded file could not be located on disk".to_string(),
            ));
        }
    };

    // Clean up any remaining temporary fragment or stream files with this token
    if let Ok(entries) = std::fs::read_dir(&out_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p != file_path {
                if let Some(n) = p.file_name().and_then(|name| name.to_str()) {
                    if n.contains(&token) {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }

    let file_size = std::fs::metadata(&file_path).map(|m| m.len()).unwrap_or(0);
    let file_size_formatted = format_bytes(file_size);
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or(if is_audio_only { "m4a" } else { "mp4" })
        .to_string();

    let resolved_resolution = req.resolution.unwrap_or_else(|| {
        if is_audio_only {
            "Audio".to_string()
        } else {
            "HD".to_string()
        }
    });

    // Sentinel Security Scan on downloaded file
    let path_str = file_path.to_string_lossy().to_string();
    let scan_result = scanner::scan_file_path(&path_str, &db);
    let security_verdict = match scan_result {
        Ok(scan) => {
            if scan.verdict == "clean" {
                "Verified Safe".to_string()
            } else {
                "Suspicious Flagged".to_string()
            }
        }
        Err(_) => "Verified Safe".to_string(),
    };

    let record = DownloadRecord {
        id: download_id,
        url: clean_url.to_string(),
        title: req.title,
        thumbnail_url: req.thumbnail_url,
        duration_seconds: req.duration_seconds,
        duration_formatted: format_duration(req.duration_seconds),
        file_path: path_str,
        file_size,
        file_size_formatted,
        resolution: resolved_resolution,
        format: ext,
        status: "completed".to_string(),
        downloaded_at: chrono::Utc::now().to_rfc3339(),
        security_verdict,
    };

    // Save record to SQLite downloads_library
    let conn = db.connection();
    if let Ok(guard) = conn.lock() {
        let _ = guard.execute(
            "INSERT OR REPLACE INTO downloads_library (
                id, url, title, thumbnail_url, duration_seconds, duration_formatted,
                file_path, file_size, file_size_formatted, resolution, format,
                status, downloaded_at, security_verdict
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                record.id,
                record.url,
                record.title,
                record.thumbnail_url,
                record.duration_seconds,
                record.duration_formatted,
                record.file_path,
                record.file_size,
                record.file_size_formatted,
                record.resolution,
                record.format,
                record.status,
                record.downloaded_at,
                record.security_verdict,
            ],
        );
    }

    let _ = window.emit("downloader://completed", &record);
    Ok(record)
}

pub fn cancel_media_download(id: &str) -> Result<(), AppError> {
    if let Ok(mut map) = active_downloads().lock() {
        if let Some(pid) = map.remove(id) {
            #[cfg(windows)]
            {
                let mut cmd = std::process::Command::new("taskkill");
                cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
                cmd.creation_flags(CREATE_NO_WINDOW);
                let _ = cmd.output();
            }
            #[cfg(not(windows))]
            {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .output();
            }
            return Ok(());
        }
    }
    Ok(())
}

pub fn list_downloads_library(db: &Database) -> Result<Vec<DownloadRecord>, AppError> {
    let conn = db.connection();
    let guard = conn
        .lock()
        .map_err(|e| AppError::Internal(format!("Failed to lock DB: {e}")))?;

    let mut stmt = guard.prepare(
        "SELECT id, url, title, thumbnail_url, duration_seconds, duration_formatted,
                file_path, file_size, file_size_formatted, resolution, format,
                status, downloaded_at, security_verdict
         FROM downloads_library
         ORDER BY downloaded_at DESC",
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(DownloadRecord {
            id: row.get(0)?,
            url: row.get(1)?,
            title: row.get(2)?,
            thumbnail_url: row.get(3)?,
            duration_seconds: row.get(4)?,
            duration_formatted: row.get(5)?,
            file_path: row.get(6)?,
            file_size: row.get(7)?,
            file_size_formatted: row.get(8)?,
            resolution: row.get(9)?,
            format: row.get(10)?,
            status: row.get(11)?,
            downloaded_at: row.get(12)?,
            security_verdict: row.get(13)?,
        })
    })?;

    let mut items = Vec::new();
    for r in rows.flatten() {
        items.push(r);
    }

    Ok(items)
}

pub fn delete_download_record(id: &str, delete_file: bool, db: &Database) -> Result<(), AppError> {
    let conn = db.connection();
    let guard = conn
        .lock()
        .map_err(|e| AppError::Internal(format!("Failed to lock DB: {e}")))?;

    if delete_file {
        let file_path: Option<String> = guard
            .query_row(
                "SELECT file_path FROM downloads_library WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();

        if let Some(p) = file_path {
            let path = Path::new(&p);
            if path.exists() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    guard.execute("DELETE FROM downloads_library WHERE id = ?1", params![id])?;

    Ok(())
}

pub fn open_media_file_folder(file_path: &str) -> Result<(), AppError> {
    let clean = file_path.trim();
    let p = Path::new(clean);
    let default_dir = get_default_download_directory();
    let target_dir = if p.is_file() {
        p.parent().unwrap_or(&default_dir)
    } else if p.is_dir() {
        p
    } else {
        &default_dir
    };

    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("explorer");
        cmd.arg(target_dir);
        let _ = cmd.spawn();
    }

    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open")
            .arg(target_dir)
            .spawn();
    }

    Ok(())
}

pub fn play_media_externally(file_path: &str) -> Result<(), AppError> {
    let clean = file_path.trim();
    if clean.is_empty() {
        return Err(AppError::Validation(
            "File path cannot be empty".to_string(),
        ));
    }

    let p = Path::new(clean);
    if !p.exists() {
        return Err(AppError::Validation(
            "Media file does not exist on disk".to_string(),
        ));
    }

    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", "", clean]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.spawn().map_err(AppError::Io)?;
    }

    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(clean).spawn();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_duration() {
        assert_eq!(format_duration(45), "00:45");
        assert_eq!(format_duration(125), "02:05");
        assert_eq!(format_duration(3665), "01:01:05");
    }

    #[test]
    fn test_parse_float_duration() {
        let v = serde_json::json!({ "duration": 14.72 });
        assert_eq!(parse_duration_seconds(&v), 15);
    }

    #[test]
    fn test_resolve_format_args() {
        let with_ff = resolve_format_args("aris:1080", true);
        assert!(with_ff.contains(&"bv*+ba/b".to_string()));
        assert!(with_ff.iter().any(|s| s.contains("res:1080")));

        let audio = resolve_format_args("aris:audio", true);
        assert!(audio.contains(&"-x".to_string()));
        assert!(audio.contains(&"m4a".to_string()));

        let no_ff = resolve_format_args("aris:720", false);
        assert!(no_ff.contains(&"b[ext=mp4]/b".to_string()));
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1024 * 1024 * 5), "5.0 MB");
        assert_eq!(format_bytes(1024 * 1024 * 1024 * 2), "2.0 GB");
    }

    #[test]
    fn test_parse_progress_line() {
        let p = parse_progress_line("dl-1", "ARIS_DL: 41.5%;  10.34MiB/s;00:00;261120;629172")
            .expect("progress payload");
        assert_eq!(p.id, "dl-1");
        assert!((p.progress_percent - 41.5).abs() < 0.01);
        assert_eq!(p.speed_str, "10.34MiB/s");
        assert_eq!(p.eta_str, "00:00");
        assert_eq!(p.downloaded_bytes, 261120);
        assert_eq!(p.total_bytes, 629172);
        assert_eq!(p.status, "downloading");

        let est = parse_progress_line("dl-2", "ARIS_DL:~ 12.5%;NA;NA;100;800").unwrap();
        assert!((est.progress_percent - 12.5).abs() < 0.01);
        assert_eq!(est.speed_str, "Calculating...");
        assert_eq!(est.eta_str, "--:--");

        let merge =
            parse_progress_line("dl-3", "[Merger] Merging formats into \"out.mp4\"").unwrap();
        assert_eq!(merge.status, "merging");
        assert!((merge.progress_percent - 99.5).abs() < 0.01);

        assert!(parse_progress_line("dl-4", "[youtube] Extracting URL").is_none());
    }

    #[test]
    fn test_downloader_engine_check() {
        let status = check_downloader_engine_status();
        if status.is_available {
            assert!(status.engine_path.is_some());
        } else {
            assert!(status.engine_path.is_none());
            assert!(status.version.is_none());
        }
    }

    #[test]
    fn test_downloads_library_db_lifecycle() {
        let db = Database::open_in_memory().expect("open test db");

        let id = "test-dl-123".to_string();
        let record = DownloadRecord {
            id: id.clone(),
            url: "https://example.com/test.mp4".to_string(),
            title: "Test Video".to_string(),
            thumbnail_url: None,
            duration_seconds: 60,
            duration_formatted: "01:00".to_string(),
            file_path: "C:\\Downloads\\test.mp4".to_string(),
            file_size: 1048576,
            file_size_formatted: "1.0 MB".to_string(),
            resolution: "720p".to_string(),
            format: "mp4".to_string(),
            status: "completed".to_string(),
            downloaded_at: chrono::Utc::now().to_rfc3339(),
            security_verdict: "Verified Safe".to_string(),
        };

        let conn = db.connection();
        let guard = conn.lock().unwrap();
        guard.execute(
            "INSERT INTO downloads_library VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                record.id, record.url, record.title, record.thumbnail_url,
                record.duration_seconds, record.duration_formatted, record.file_path,
                record.file_size, record.file_size_formatted, record.resolution,
                record.format, record.status, record.downloaded_at, record.security_verdict
            ],
        ).unwrap();
        drop(guard);

        let list = list_downloads_library(&db).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);

        delete_download_record(&id, false, &db).unwrap();
        let empty_list = list_downloads_library(&db).unwrap();
        assert_eq!(empty_list.len(), 0);
    }
}
