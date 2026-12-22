//! A few values under `HKEY_CURRENT_USER` (Windows only).

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY,
    RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW,
};

/// `s` as a NUL-terminated UTF-16 string.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Sets `HKCU\<key>\<name>` to a string, creating the key if needed.
pub fn set_string(key: &str, name: &str, value: &str) -> Result<(), String> {
    let (key_w, name_w, value_w) = (wide(key), wide(name), wide(value));
    let mut hkey: HKEY = null_mut();
    // SAFETY: valid NUL-terminated strings and out-pointers for the calls.
    unsafe {
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            null_mut(),
        );
        if r != ERROR_SUCCESS {
            return Err(format!("opening {key}: error {r}"));
        }
        let r = RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            value_w.as_ptr().cast(),
            (value_w.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        if r != ERROR_SUCCESS {
            return Err(format!("writing {key}\\{name}: error {r}"));
        }
    }
    Ok(())
}

/// `HKCU\<key>\<name>`, when it is there and a string.
pub fn get_string(key: &str, name: &str) -> Option<String> {
    let (key_w, name_w) = (wide(key), wide(name));
    let mut len: u32 = 0;
    // SAFETY: first call asks for the size, the second fills a buffer that big.
    unsafe {
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut len,
        );
        if r != ERROR_SUCCESS || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        );
        if r != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

/// The first byte of the binary value `HKCU\<key>\<name>`, when it is there.
pub fn first_byte(key: &str, name: &str) -> Option<u8> {
    let (key_w, name_w) = (wide(key), wide(name));
    let mut buf = [0u8; 64];
    let mut len = buf.len() as u32;
    // SAFETY: valid NUL-terminated strings, and a buffer of `len` bytes.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_BINARY,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (r == ERROR_SUCCESS && len > 0).then_some(buf[0])
}

/// Deletes `HKCU\<key>\<name>`; a value that is not there is fine.
pub fn delete_value(key: &str, name: &str) -> Result<(), String> {
    let (key_w, name_w) = (wide(key), wide(name));
    // SAFETY: valid NUL-terminated strings.
    let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key_w.as_ptr(), name_w.as_ptr()) };
    if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("deleting {key}\\{name}: error {r}"))
    }
}
