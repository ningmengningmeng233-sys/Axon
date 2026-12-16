use std::ffi::{c_void, CStr};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOCATION_FAILURE, CERT_E_REVOKED,
    CERT_E_UNTRUSTEDROOT, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE, HANDLE, HWND,
    INVALID_HANDLE_VALUE, TRUST_E_BAD_DIGEST, TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE,
    TRUST_E_SUBJECT_NOT_TRUSTED,
};
use windows::Win32::Security::Cryptography::{
    CryptDecodeObjectEx, CERT_CONTEXT, CERT_NAME_INFO, CERT_TRUST_IS_OFFLINE_REVOCATION,
    CERT_TRUST_IS_PARTIAL_CHAIN, CERT_TRUST_IS_REVOKED, CERT_TRUST_IS_UNTRUSTED_ROOT,
    CERT_TRUST_REVOCATION_STATUS_UNKNOWN, X509_ASN_ENCODING, X509_UNICODE_NAME,
};
use windows::Win32::Security::WinTrust::{
    WinVerifyTrust, CRYPT_PROVIDER_SGNR, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA,
    WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE,
    WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

#[link(name = "wintrust")]
unsafe extern "system" {
    fn WTHelperProvDataFromStateData(hstatedata: HANDLE) -> *mut c_void;
    fn WTHelperGetProvSignerFromChain(
        pprovdata: *mut c_void,
        idxsigner: u32,
        fcountersigner: i32,
        idxcountersigner: u32,
    ) -> *mut CRYPT_PROVIDER_SGNR;
}
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetFileType, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ, FILE_SHARE_READ, FILE_TYPE_DISK, OPEN_EXISTING,
};

pub const EXPECTED_CAGE_SUBJECT_COUNTRY: &str = "CN";
pub const EXPECTED_CAGE_SUBJECT_ORG: &str = "LI SHI HAO";
pub const OID_COUNTRY_NAME: &str = "2.5.4.6";
pub const OID_ORGANIZATION_NAME: &str = "2.5.4.10";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub volume_serial: u32,
    pub file_index_high: u32,
    pub file_index_low: u32,
    pub file_size_high: u32,
    pub file_size_low: u32,
    pub last_write_high: u32,
    pub last_write_low: u32,
}

impl FileIdentity {
    pub fn from_by_handle_info(info: &BY_HANDLE_FILE_INFORMATION) -> Self {
        Self {
            volume_serial: info.dwVolumeSerialNumber,
            file_index_high: info.nFileIndexHigh,
            file_index_low: info.nFileIndexLow,
            file_size_high: info.nFileSizeHigh,
            file_size_low: info.nFileSizeLow,
            last_write_high: info.ftLastWriteTime.dwHighDateTime,
            last_write_low: info.ftLastWriteTime.dwLowDateTime,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustFailureReason {
    FileUnavailableOrReparse,
    IdentityMismatch,
    UnsignedOrTampered,
    MissingRoot,
    MissingIntermediate,
    RevocationCacheUnavailable,
    Revoked,
    UntrustedSignature,
    TimestampOnlyOrNoSigner,
    SubjectMismatch,
    OtherUntrusted,
}

impl TrustFailureReason {
    /// Returns a strictly sanitized, static description without any file path,
    /// system detail, or raw certificate dump.
    pub fn sanitized_reason(self) -> &'static str {
        match self {
            Self::FileUnavailableOrReparse => "目标可执行文件不可用、非普通磁盘文件或包含重解析点",
            Self::IdentityMismatch => "目标文件身份在校验与调用期间发生变更",
            Self::UnsignedOrTampered => "目标程序缺少有效签名或文件摘要已被篡改",
            Self::MissingRoot => "本地受信任根证书缺失，无法离线校验 Cage 签名",
            Self::MissingIntermediate => "本地中间证书缓存缺失，无法离线构建完整证书链",
            Self::RevocationCacheUnavailable => "本地离线吊销缓存未就绪，已拒绝联网并中止校验",
            Self::Revoked => "签名证书已被吊销",
            Self::UntrustedSignature => "签名证书不可信或已过期",
            Self::TimestampOnlyOrNoSigner => "未检测到有效的主代码签名者叶证书",
            Self::SubjectMismatch => "签名者主体 OID（2.5.4.6 / 2.5.4.10）与预期发布者不匹配",
            Self::OtherUntrusted => "离线代码签名校验未通过",
        }
    }
}

pub struct OwnedWinHandle(pub(crate) HANDLE);

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Opens a regular disk file without following reparse points and reads its
/// NTFS/volume identity (`BY_HANDLE_FILE_INFORMATION`).
/// Uses `FILE_SHARE_READ` only (no write/delete share) so callers holding the
/// returned handle prevent in-place modification or deletion while inspecting.
pub fn open_locked_regular_file(
    path: &Path,
) -> Result<(OwnedWinHandle, FileIdentity), TrustFailureReason> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);

    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|_| TrustFailureReason::FileUnavailableOrReparse)?;

    if handle == INVALID_HANDLE_VALUE || handle.0.is_null() {
        return Err(TrustFailureReason::FileUnavailableOrReparse);
    }
    let owned = OwnedWinHandle(handle);

    let file_type = unsafe { GetFileType(owned.0) };
    if file_type != FILE_TYPE_DISK {
        return Err(TrustFailureReason::FileUnavailableOrReparse);
    }

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(owned.0, &mut info) }.is_err() {
        return Err(TrustFailureReason::FileUnavailableOrReparse);
    }

    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
    {
        return Err(TrustFailureReason::FileUnavailableOrReparse);
    }

    Ok((owned, FileIdentity::from_by_handle_info(&info)))
}

pub fn read_file_identity_no_reparse(path: &Path) -> Result<FileIdentity, TrustFailureReason> {
    let (_handle, id) = open_locked_regular_file(path)?;
    Ok(id)
}

pub fn classify_trust_error(trust_status: i32, chain_error_status: Option<u32>) -> TrustFailureReason {
    let chain_bits = chain_error_status.unwrap_or(0);

    if trust_status == CERT_E_REVOKED.0 || (chain_bits & CERT_TRUST_IS_REVOKED) != 0 {
        return TrustFailureReason::Revoked;
    }
    if trust_status == TRUST_E_NOSIGNATURE.0 || trust_status == TRUST_E_BAD_DIGEST.0 {
        return TrustFailureReason::UnsignedOrTampered;
    }
    if trust_status == TRUST_E_EXPLICIT_DISTRUST.0
        || trust_status == TRUST_E_SUBJECT_NOT_TRUSTED.0
        || trust_status == CERT_E_EXPIRED.0
    {
        return TrustFailureReason::UntrustedSignature;
    }
    if trust_status == CERT_E_UNTRUSTEDROOT.0 {
        return TrustFailureReason::MissingRoot;
    }
    if trust_status == CERT_E_CHAINING.0 {
        if (chain_bits & CERT_TRUST_IS_UNTRUSTED_ROOT) != 0
            && (chain_bits & CERT_TRUST_IS_PARTIAL_CHAIN) == 0
        {
            return TrustFailureReason::MissingRoot;
        }
        return TrustFailureReason::MissingIntermediate;
    }
    if (chain_bits & CERT_TRUST_IS_PARTIAL_CHAIN) != 0 {
        return TrustFailureReason::MissingIntermediate;
    }
    if (chain_bits & CERT_TRUST_IS_UNTRUSTED_ROOT) != 0 {
        return TrustFailureReason::MissingRoot;
    }
    if trust_status == CRYPT_E_REVOCATION_OFFLINE.0
        || trust_status == CRYPT_E_NO_REVOCATION_CHECK.0
        || trust_status == CERT_E_REVOCATION_FAILURE.0
        || (chain_bits & (CERT_TRUST_IS_OFFLINE_REVOCATION | CERT_TRUST_REVOCATION_STATUS_UNKNOWN))
            != 0
    {
        return TrustFailureReason::RevocationCacheUnavailable;
    }

    TrustFailureReason::OtherUntrusted
}

/// Verifies exact X.509 Subject OIDs `2.5.4.6 == "CN"` and `2.5.4.10 == "LI SHI HAO"`
/// directly from the ASN.1-encoded Subject of the primary signer leaf certificate.
/// Rejects missing OIDs, trailing/leading whitespace differences, duplicate conflicting
/// attributes, or approximate CN DisplayName matches.
pub unsafe fn verify_cert_subject_oids(
    cert_ctx: *const CERT_CONTEXT,
) -> Result<(), TrustFailureReason> {
    if cert_ctx.is_null() {
        return Err(TrustFailureReason::TimestampOnlyOrNoSigner);
    }
    let cert_info = (*cert_ctx).pCertInfo;
    if cert_info.is_null() {
        return Err(TrustFailureReason::SubjectMismatch);
    }
    let subject_blob = &(*cert_info).Subject;
    if subject_blob.cbData == 0 || subject_blob.pbData.is_null() {
        return Err(TrustFailureReason::SubjectMismatch);
    }
    let encoded = std::slice::from_raw_parts(subject_blob.pbData, subject_blob.cbData as usize);

    let mut needed: u32 = 0;
    if CryptDecodeObjectEx(
        X509_ASN_ENCODING,
        X509_UNICODE_NAME,
        encoded,
        0,
        None,
        None,
        &mut needed,
    )
    .is_err()
        || needed < size_of::<CERT_NAME_INFO>() as u32
    {
        return Err(TrustFailureReason::SubjectMismatch);
    }

    // Allocate 8-byte aligned buffer for CERT_NAME_INFO and its nested arrays.
    let mut aligned_buf = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    if CryptDecodeObjectEx(
        X509_ASN_ENCODING,
        X509_UNICODE_NAME,
        encoded,
        0,
        None,
        Some(aligned_buf.as_mut_ptr().cast()),
        &mut needed,
    )
    .is_err()
    {
        return Err(TrustFailureReason::SubjectMismatch);
    }

    let name_info = &*(aligned_buf.as_ptr() as *const CERT_NAME_INFO);
    if name_info.cRDN == 0 || name_info.rgRDN.is_null() {
        return Err(TrustFailureReason::SubjectMismatch);
    }

    let mut country_values: Vec<String> = Vec::new();
    let mut org_values: Vec<String> = Vec::new();

    for i in 0..name_info.cRDN as usize {
        let rdn = &*name_info.rgRDN.add(i);
        if rdn.cRDNAttr == 0 || rdn.rgRDNAttr.is_null() {
            continue;
        }
        for j in 0..rdn.cRDNAttr as usize {
            let attr = &*rdn.rgRDNAttr.add(j);
            if attr.pszObjId.0.is_null() {
                continue;
            }
            let Ok(oid) = CStr::from_ptr(attr.pszObjId.0.cast()).to_str() else {
                continue;
            };
            if oid != OID_COUNTRY_NAME && oid != OID_ORGANIZATION_NAME {
                continue;
            }
            let val = decode_unicode_rdn_attr(&attr.Value)?;
            if oid == OID_COUNTRY_NAME {
                country_values.push(val);
            } else {
                org_values.push(val);
            }
        }
    }

    if country_values.len() != 1 || country_values[0] != EXPECTED_CAGE_SUBJECT_COUNTRY {
        return Err(TrustFailureReason::SubjectMismatch);
    }
    if org_values.len() != 1 || org_values[0] != EXPECTED_CAGE_SUBJECT_ORG {
        return Err(TrustFailureReason::SubjectMismatch);
    }
    Ok(())
}

unsafe fn decode_unicode_rdn_attr(
    blob: &windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB,
) -> Result<String, TrustFailureReason> {
    if blob.pbData.is_null() || (blob.cbData as usize) % 2 != 0 {
        return Err(TrustFailureReason::SubjectMismatch);
    }
    let u16_len = (blob.cbData as usize) / 2;
    let raw_bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize);
    let mut units = Vec::with_capacity(u16_len);
    for chunk in raw_bytes.chunks_exact(2) {
        units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    // X509_UNICODE_NAME may or may not include a single trailing NUL terminator
    // depending on encoding source; strip at most one trailing NUL, never interior NULs.
    if units.last() == Some(&0) {
        units.pop();
    }
    if units.contains(&0) {
        return Err(TrustFailureReason::SubjectMismatch);
    }
    String::from_utf16(&units).map_err(|_| TrustFailureReason::SubjectMismatch)
}

/// Strictly verifies Authenticode signature of the Cage executable completely offline:
/// - `WTD_UI_NONE`
/// - `WTD_CHOICE_FILE` (with pinned open `hFile`)
/// - `WTD_REVOKE_WHOLECHAIN`
/// - `WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT`
/// - Retains `hWVTStateData` and inspects `WTHelperGetProvSignerFromChain(prov, 0, false, 0)`
///   primary signer leaf certificate (never counter-signer/timestamper) before closing state.
/// - Verifies exact Subject OIDs `2.5.4.6 == "CN"` and `2.5.4.10 == "LI SHI HAO"`.
/// - Does NOT pin file hash or product version.
pub fn verify_cage_executable_trust(
    path: &Path,
    expected_identity: Option<&FileIdentity>,
) -> Result<FileIdentity, TrustFailureReason> {
    let (file_handle, actual_identity) = open_locked_regular_file(path)?;
    if let Some(expected) = expected_identity {
        if &actual_identity != expected {
            return Err(TrustFailureReason::IdentityMismatch);
        }
    }

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);

    unsafe {
        let mut file_info = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            hFile: file_handle.0,
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut wt_data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut file_info,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
            ..Default::default()
        };

        struct StateCloseGuard(*mut WINTRUST_DATA);
        impl Drop for StateCloseGuard {
            fn drop(&mut self) {
                unsafe {
                    if !self.0.is_null() {
                        (*self.0).dwStateAction = WTD_STATEACTION_CLOSE;
                        let mut close_action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
                        let _ = WinVerifyTrust(HWND::default(), &mut close_action, self.0.cast());
                    }
                }
            }
        }

        let mut verify_action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let trust_status = WinVerifyTrust(
            HWND::default(),
            &mut verify_action,
            (&mut wt_data as *mut WINTRUST_DATA).cast(),
        );
        let _state_guard = StateCloseGuard(&mut wt_data as *mut WINTRUST_DATA);

        let prov_data = if !wt_data.hWVTStateData.is_invalid() && !wt_data.hWVTStateData.0.is_null()
        {
            WTHelperProvDataFromStateData(wt_data.hWVTStateData)
        } else {
            std::ptr::null_mut()
        };

        let primary_signer = if !prov_data.is_null() {
            WTHelperGetProvSignerFromChain(prov_data, 0, 0, 0)
        } else {
            std::ptr::null_mut()
        };

        let chain_error_status = if !primary_signer.is_null() {
            let chain_ctx = (*primary_signer).pChainContext;
            if !chain_ctx.is_null() {
                Some((*chain_ctx).TrustStatus.dwErrorStatus)
            } else {
                None
            }
        } else {
            None
        };

        if trust_status != 0 {
            return Err(classify_trust_error(trust_status, chain_error_status));
        }

        if primary_signer.is_null()
            || (*primary_signer).csCertChain == 0
            || (*primary_signer).pasCertChain.is_null()
        {
            return Err(TrustFailureReason::TimestampOnlyOrNoSigner);
        }

        // Index 0 in primary signer's cert chain is the leaf code-signing certificate.
        let leaf_prov_cert = &*(*primary_signer).pasCertChain;
        verify_cert_subject_oids(leaf_prov_cert.pCert)?;
    }

    Ok(actual_identity)
}
