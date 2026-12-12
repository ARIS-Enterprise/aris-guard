use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Locates an optional local ClamAV (`clamscan.exe`) installation if present.
pub fn find_clamscan_binary() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\ClamAV\clamscan.exe",
        r"C:\Program Files (x86)\ClamAV\clamscan.exe",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Scans `file_path` using ClamAV when installed; returns `None` if ClamAV is absent.
pub fn scan_file_with_clamav(file_path: &Path) -> Option<Result<(), String>> {
    let bin = find_clamscan_binary()?;
    let mut cmd = Command::new(bin);
    cmd.arg("--no-summary").arg(file_path);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = cmd.output().ok()?;
    match out.status.code() {
        Some(0) => Some(Ok(())),
        Some(1) => {
            let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Some(Err(if msg.is_empty() {
                "Threat detected by ClamAV".to_string()
            } else {
                msg
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamav_probe_does_not_panic() {
        let _ = find_clamscan_binary();
    }
}
