use ring::digest::{digest, Context, SHA256};
use ring::rand::{SecureRandom, SystemRandom};

pub fn random_bytes(buf: &mut [u8]) {
    SystemRandom::new()
        .fill(buf)
        .expect("system RNG failed");
}

pub fn random_u32_range(low: u32, high: u32) -> u32 {
    let span = high.saturating_sub(low);
    if span <= 1 {
        return low;
    }
    let limit = u32::MAX - (u32::MAX % span);
    let rng = SystemRandom::new();
    let mut buf = [0u8; 4];
    loop {
        rng.fill(&mut buf).expect("system RNG failed");
        let val = u32::from_le_bytes(buf);
        if val < limit {
            return low + (val % span);
        }
    }
}

#[inline(never)]
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let d = digest(&SHA256, data);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

#[inline(never)]
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[inline(never)]
pub fn hex_decode(s: &str) -> Result<Vec<u8>, &'static str> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return Err("odd hex length");
    }
    let nibble = |c: u8| -> Result<u8, &'static str> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err("invalid hex digit"),
        }
    };
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.chunks_exact(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Ok(out)
}

#[inline(never)]
pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256_bytes(data))
}

pub fn sha256_context() -> Context {
    Context::new(&SHA256)
}

#[cfg(windows)]
#[inline(never)]
pub fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plaintext.len()).map_err(|_| "payload too large".to_string())?,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| e.to_string())?;
    let ciphertext = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
        slice
    };
    Ok(ciphertext)
}

#[cfg(windows)]
#[inline(never)]
pub fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(ciphertext.len()).map_err(|_| "blob too large".to_string())?,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    }
    .map_err(|e| e.to_string())?;
    let plaintext = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
        slice
    };
    Ok(plaintext)
}

#[inline(never)]
pub async fn send_json_bytes(
    req: reqwest::RequestBuilder,
    body: Vec<u8>,
) -> Result<reqwest::Response, reqwest::Error> {
    req.header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
}

#[inline(never)]
pub async fn send_json_value(
    req: reqwest::RequestBuilder,
    val: &serde_json::Value,
) -> Result<reqwest::Response, String> {
    let bytes = serde_json::to_vec(val).map_err(|e| e.to_string())?;
    send_json_bytes(req, bytes).await.map_err(|e| e.to_string())
}

#[inline(never)]
pub async fn read_json_value(resp: reqwest::Response) -> Result<serde_json::Value, String> {
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
