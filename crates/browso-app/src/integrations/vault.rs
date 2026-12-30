//! Clean-room Windows DPAPI secret sealing (`CryptProtectData` / `CryptUnprotectData`)
//! and local password vault manager.

use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::model::{PasswordEntry, PasswordsState};

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { B64_TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}

pub fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let val = |b: u8| -> Result<u32, String> {
        match b {
            b'A'..=b'Z' => Ok((b - b'A') as u32),
            b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte {b}")),
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks_exact(4) {
        let v0 = val(chunk[0])?;
        let v1 = val(chunk[1])?;
        let v2 = if chunk[2] == b'=' { 0 } else { val(chunk[2])? };
        let v3 = if chunk[3] == b'=' { 0 } else { val(chunk[3])? };
        let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((triple >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(target_os = "windows")]
pub fn seal_secret(plain: &[u8]) -> Result<String, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    };

    let mut data_in = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &mut data_in,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
        .map_err(|e| format!("DPAPI CryptProtectData failed: {e}"))?;
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let encoded = b64_encode(slice);
        let _ = LocalFree(Some(HLOCAL(data_out.pbData as *mut core::ffi::c_void)));
        Ok(encoded)
    }
}

#[cfg(target_os = "windows")]
pub fn unseal_secret(encoded: &str) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    };

    let raw = b64_decode(encoded)?;
    let mut data_in = CRYPT_INTEGER_BLOB {
        cbData: raw.len() as u32,
        pbData: raw.as_ptr() as *mut u8,
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &mut data_in,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
        .map_err(|e| format!("DPAPI CryptUnprotectData failed: {e}"))?;
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let plain = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(data_out.pbData as *mut core::ffi::c_void)));
        Ok(plain)
    }
}

#[cfg(not(target_os = "windows"))]
pub fn seal_secret(plain: &[u8]) -> Result<String, String> {
    // Non-Windows headless test fallback (real Windows builds use DPAPI above).
    Ok(b64_encode(plain))
}

#[cfg(not(target_os = "windows"))]
pub fn unseal_secret(encoded: &str) -> Result<Vec<u8>, String> {
    b64_decode(encoded)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn upsert_password(
    state: &mut PasswordsState,
    origin: &str,
    username: &str,
    plain_password: &str,
) -> Result<String, String> {
    let origin = origin.trim();
    let username = username.trim();
    if origin.is_empty() || username.is_empty() || plain_password.is_empty() {
        return Err("origin, username, and password are required".into());
    }
    let sealed = seal_secret(plain_password.as_bytes())?;
    let ts = now_secs();
    if let Some(existing) = state
        .entries
        .iter_mut()
        .find(|e| e.origin.eq_ignore_ascii_case(origin) && e.username == username)
    {
        existing.secret_b64 = sealed;
        existing.updated_at = ts;
        return Ok(existing.id.clone());
    }
    let id = format!("pw-{}-{ts}", state.entries.len() + 1);
    state.entries.push(PasswordEntry {
        id: id.clone(),
        origin: origin.to_string(),
        username: username.to_string(),
        secret_b64: sealed,
        updated_at: ts,
    });
    Ok(id)
}

pub fn delete_password(state: &mut PasswordsState, id: &str) -> bool {
    let before = state.entries.len();
    state.entries.retain(|e| e.id != id);
    state.entries.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_vault_roundtrip() {
        let mut vault = PasswordsState::default();
        let id = upsert_password(&mut vault, "https://example.com", "alice", "s3cr3t!").unwrap();
        let entry = vault.entries.iter().find(|e| e.id == id).unwrap();
        let decrypted = String::from_utf8(unseal_secret(&entry.secret_b64).unwrap()).unwrap();
        assert_eq!(decrypted, "s3cr3t!");
        assert!(delete_password(&mut vault, &id));
        assert!(vault.entries.is_empty());
    }
}
