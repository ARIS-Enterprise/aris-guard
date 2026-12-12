use std::path::Path;

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Returns `true` if `path` is a symlink, junction, or Windows reparse point.
pub fn is_reparse_point(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };

    if meta.file_type().is_symlink() {
        return true;
    }

    #[cfg(windows)]
    {
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }

    false
}

/// Verifies that `candidate` is safely contained within `root` without traversal or reparse points.
#[allow(dead_code)]
pub fn is_safe_within_root(candidate: &Path, root: &Path) -> bool {
    if is_reparse_point(candidate) || is_reparse_point(root) {
        return false;
    }

    let Ok(canon_root) = std::fs::canonicalize(root) else {
        return false;
    };
    let Ok(canon_candidate) = std::fs::canonicalize(candidate) else {
        return false;
    };

    canon_candidate.starts_with(&canon_root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn test_safe_within_root() {
        let base = std::env::temp_dir().join(format!("aris_winfs_{}", Uuid::new_v4()));
        let sub = base.join("nested");
        std::fs::create_dir_all(&sub).expect("create temp dir");
        let file = sub.join("sample.tmp");
        std::fs::write(&file, b"ok").expect("write sample");

        assert!(is_safe_within_root(&file, &base));
        assert!(!is_reparse_point(&file));
        assert!(!is_safe_within_root(&base, &sub));

        let _ = std::fs::remove_dir_all(&base);
    }
}
