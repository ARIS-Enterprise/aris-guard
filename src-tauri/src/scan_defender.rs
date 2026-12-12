use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefenderVerdict {
    Clean,
    ThreatDetected(String),
    Unavailable(String),
}

/// Locates Microsoft Defender's `MpCmdRun.exe` binary on Windows.
pub fn find_mp_cmd_run() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\Windows Defender\MpCmdRun.exe",
        r"C:\ProgramData\Microsoft\Windows Defender\Platform",
    ];

    let default_exe = PathBuf::from(candidates[0]);
    if default_exe.is_file() {
        return Some(default_exe);
    }

    // Check latest Defender Platform subdirectory if available
    let platform_root = Path::new(candidates[1]);
    if let Ok(entries) = std::fs::read_dir(platform_root) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("MpCmdRun.exe"))
            .filter(|p| p.is_file())
            .collect();
        versions.sort();
        if let Some(latest) = versions.pop() {
            return Some(latest);
        }
    }

    None
}

/// Runs a non-remediating Microsoft Defender scan (`-Scan -ScanType 3 -DisableRemediation`)
/// on `file_path`. Returns `DefenderVerdict::Unavailable` cleanly if Defender is disabled or absent.
pub fn scan_file_with_defender(file_path: &Path) -> DefenderVerdict {
    #[cfg(not(windows))]
    {
        let _ = file_path;
        return DefenderVerdict::Unavailable(
            "Windows Defender is only available on Windows".to_string(),
        );
    }

    #[cfg(windows)]
    {
        if !file_path.is_file() {
            return DefenderVerdict::Unavailable("Target file does not exist".to_string());
        }

        let Some(mp_exe) = find_mp_cmd_run() else {
            return DefenderVerdict::Unavailable("MpCmdRun.exe not found".to_string());
        };

        let mut cmd = Command::new(mp_exe);
        cmd.arg("-Scan")
            .arg("-ScanType")
            .arg("3")
            .arg("-File")
            .arg(file_path)
            .arg("-DisableRemediation");
        cmd.creation_flags(CREATE_NO_WINDOW);

        match cmd.output() {
            Ok(out) => {
                let code = out.status.code().unwrap_or(-1);
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                // Exit code 0: no threats; Exit code 2: threat found by MpCmdRun
                if code == 0 {
                    DefenderVerdict::Clean
                } else if code == 2 {
                    let detail = combined
                        .lines()
                        .find(|l| {
                            let low = l.to_ascii_lowercase();
                            low.contains("threat") || low.contains("found")
                        })
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Threat detected by Microsoft Defender")
                        .to_string();
                    DefenderVerdict::ThreatDetected(detail)
                } else {
                    DefenderVerdict::Unavailable(format!("Defender scan returned exit code {code}"))
                }
            }
            Err(e) => DefenderVerdict::Unavailable(format!("Failed to invoke Defender: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_missing_file_returns_unavailable() {
        let missing = Path::new(r"C:\non_existent_aris_guard_probe_file.bin");
        match scan_file_with_defender(missing) {
            DefenderVerdict::Unavailable(_) => {}
            other => panic!("Expected Unavailable for missing file, got {other:?}"),
        }
    }
}
