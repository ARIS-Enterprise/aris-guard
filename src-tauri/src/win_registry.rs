/// Reads a string value from `HKCU` safely without panicking if missing.
#[allow(dead_code)]
pub fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows_registry::CURRENT_USER
            .open(subkey)
            .ok()
            .and_then(|k| k.get_string(value_name).ok())
    }
    #[cfg(not(windows))]
    {
        let _ = (subkey, value_name);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_missing_hkcu_key_returns_none() {
        assert!(read_hkcu_string(r"Software\ARISGuardNonExistentTestKey", "Missing").is_none());
    }
}
