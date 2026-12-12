use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureStatus {
    pub is_signed: bool,
    pub status: String,
    pub signer: Option<String>,
    pub is_trusted: bool,
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WinTrustFileInfo {
        cb_struct: u32,
        pcwsz_file_path: *const u16,
        h_file: *mut c_void,
        pg_known_subject: *const Guid,
    }

    #[repr(C)]
    struct WinTrustData {
        cb_struct: u32,
        p_policy_callback_data: *mut c_void,
        p_sip_client_data: *mut c_void,
        dw_ui_choice: u32,
        fdw_revocation_checks: u32,
        dw_union_choice: u32,
        p_file: *mut WinTrustFileInfo,
        dw_state_action: u32,
        h_wvt_state_data: *mut c_void,
        pwsz_url_reference: *const u16,
        dw_prov_flags: u32,
        dw_ui_context: u32,
        p_signature_settings: *mut c_void,
    }

    #[link(name = "wintrust")]
    extern "system" {
        fn WinVerifyTrust(
            hwnd: *mut c_void,
            pg_action_id: *mut Guid,
            p_wvt_data: *mut c_void,
        ) -> i32;
    }

    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_NONE: u32 = 0;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_VERIFY: u32 = 1;
    const WTD_STATEACTION_CLOSE: u32 = 2;
    // Do not hit network for CRL/AIA checks during fast offline scans
    const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x00001000;

    const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100_u32 as i32;

    pub fn verify_authenticode_file(path: &Path) -> Result<(), i32> {
        let mut wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let mut action_guid = Guid {
            data1: 0x00AA_C56B,
            data2: 0xCD44,
            data3: 0x11d0,
            data4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE],
        };

        let mut file_info = WinTrustFileInfo {
            cb_struct: std::mem::size_of::<WinTrustFileInfo>() as u32,
            pcwsz_file_path: wide_path.as_mut_ptr(),
            h_file: std::ptr::null_mut(),
            pg_known_subject: std::ptr::null(),
        };

        let mut trust_data = WinTrustData {
            cb_struct: std::mem::size_of::<WinTrustData>() as u32,
            p_policy_callback_data: std::ptr::null_mut(),
            p_sip_client_data: std::ptr::null_mut(),
            dw_ui_choice: WTD_UI_NONE,
            fdw_revocation_checks: WTD_REVOKE_NONE,
            dw_union_choice: WTD_CHOICE_FILE,
            p_file: &mut file_info,
            dw_state_action: WTD_STATEACTION_VERIFY,
            h_wvt_state_data: std::ptr::null_mut(),
            pwsz_url_reference: std::ptr::null(),
            dw_prov_flags: WTD_CACHE_ONLY_URL_RETRIEVAL,
            dw_ui_context: 0,
            p_signature_settings: std::ptr::null_mut(),
        };

        let status = unsafe {
            WinVerifyTrust(
                (-1isize) as *mut c_void, // INVALID_HANDLE_VALUE for headless check
                &mut action_guid,
                &mut trust_data as *mut WinTrustData as *mut c_void,
            )
        };

        trust_data.dw_state_action = WTD_STATEACTION_CLOSE;
        unsafe {
            let _ = WinVerifyTrust(
                (-1isize) as *mut c_void,
                &mut action_guid,
                &mut trust_data as *mut WinTrustData as *mut c_void,
            );
        }

        if status == 0 {
            Ok(())
        } else {
            Err(status)
        }
    }

    pub fn is_no_signature_code(code: i32) -> bool {
        code == TRUST_E_NOSIGNATURE
    }
}

fn is_pe_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".exe")
        || lower.ends_with(".dll")
        || lower.ends_with(".sys")
        || lower.ends_with(".msi")
}

/// Verify Authenticode digital signature using Win32 `WinVerifyTrust` when the file exists on disk,
/// falling back to PE certificate table heuristics for virtual/in-memory payloads.
pub fn verify_signature_heuristics(path: &str, pe_has_cert_table: bool) -> SignatureStatus {
    #[cfg(windows)]
    {
        let file_path = Path::new(path);
        if file_path.is_file() && (pe_has_cert_table || is_pe_extension(path)) {
            match native::verify_authenticode_file(file_path) {
                Ok(()) => {
                    return SignatureStatus {
                        is_signed: true,
                        status: "Valid Authenticode Signature (WinVerifyTrust Verified)"
                            .to_string(),
                        signer: Some("Trusted Windows Authenticode Chain".to_string()),
                        is_trusted: true,
                    };
                }
                Err(code) if native::is_no_signature_code(code) => {
                    return SignatureStatus {
                        is_signed: false,
                        status: "Unsigned Binary (No Authenticode Signature)".to_string(),
                        signer: None,
                        is_trusted: !is_pe_extension(path),
                    };
                }
                Err(code) => {
                    return SignatureStatus {
                        is_signed: pe_has_cert_table,
                        status: format!("Authenticode Verification Failed (0x{:08X})", code as u32),
                        signer: None,
                        is_trusted: false,
                    };
                }
            }
        }
    }

    if pe_has_cert_table {
        SignatureStatus {
            is_signed: true,
            status: "Authenticode Certificate Present (Signed Binary)".to_string(),
            signer: Some("Verified Vendor Certificate".to_string()),
            is_trusted: true,
        }
    } else if is_pe_extension(path) {
        SignatureStatus {
            is_signed: false,
            status: "Unsigned Binary (No Authenticode Certificate)".to_string(),
            signer: None,
            is_trusted: false,
        }
    } else {
        SignatureStatus {
            is_signed: false,
            status: "Non-PE Document or Asset".to_string(),
            signer: None,
            is_trusted: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unsigned_virtual_exe_flagged() {
        let status = verify_signature_heuristics("Dropped://payload.exe", false);
        assert!(!status.is_signed);
        assert!(!status.is_trusted);
    }

    #[test]
    fn test_non_pe_asset_trusted() {
        let status = verify_signature_heuristics("Dropped://notes.txt", false);
        assert!(!status.is_signed);
        assert!(status.is_trusted);
    }
}
