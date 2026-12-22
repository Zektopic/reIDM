//! The registry keys that tell Windows' browsers where a native-messaging host's manifest is, read
//! and written through Windows itself.
//!
//! Not with `reg.exe`: an administrator's "Prevent access to registry editing tools" stops that
//! program, though not this, and it prints paths in the console's code page, where `José` comes
//! back as something else. A manifest that can't be found looks like nobody's, and reIDM would
//! have registered itself over another program's.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6432KEY,
};

/// `HKCU\Software\…` as its root and the rest, NUL-terminated. Never a root by itself.
fn split(key: &str) -> Option<(HKEY, Vec<u16>)> {
    let (root, sub) = key.split_once('\\')?;
    let root = match root {
        "HKCU" => HKEY_CURRENT_USER,
        "HKLM" => HKEY_LOCAL_MACHINE,
        _ => return None,
    };
    let sub = sub.trim_matches('\\');
    (!sub.is_empty()).then(|| (root, sub.encode_utf16().chain(Some(0)).collect()))
}

fn read(key: &str, view: u32) -> Option<String> {
    let (root, sub) = split(key)?;
    let flags = RRF_RT_REG_SZ | view;
    let mut len = 0u32;
    // SAFETY: a NUL-terminated key that outlives the call; a null value name is the key's
    // default; with no buffer, only the size in bytes is written to `len`.
    if unsafe { RegGetValueW(root, sub.as_ptr(), null(), flags, null_mut(), null_mut(), &mut len) } != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: as above, with a buffer of `len` bytes to fill.
    if unsafe { RegGetValueW(root, sub.as_ptr(), null(), flags, null_mut(), buf.as_mut_ptr().cast(), &mut len) } != ERROR_SUCCESS {
        return None;
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// `key`'s default value.
pub fn default_value(key: &str) -> Option<String> {
    read(key, 0)
}

/// The same in the registry's 32-bit view, which 64-bit Chrome reads too.
pub fn default_value_32(key: &str) -> Option<String> {
    read(key, RRF_SUBKEY_WOW6432KEY)
}

/// Make `key` if need be, and `value` its default. Whether it worked.
pub fn set_default(key: &str, value: &Path) -> bool {
    let Some((root, sub)) = split(key) else { return false };
    let data: Vec<u16> = value.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut k: HKEY = null_mut();
    // SAFETY: a NUL-terminated key, no class or security, and `k` to receive the handle.
    let r = unsafe { RegCreateKeyExW(root, sub.as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, null(), &mut k, null_mut()) };
    if r != ERROR_SUCCESS {
        return false;
    }
    // SAFETY: an open handle, and `data` with its length in bytes; the handle is closed once.
    unsafe {
        let r = RegSetValueExW(k, null(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32);
        RegCloseKey(k);
        r == ERROR_SUCCESS
    }
}

/// Delete `key` and what is under it. Whether it was there and is gone.
pub fn delete(key: &str) -> bool {
    let Some((root, sub)) = split(key) else { return false };
    // SAFETY: a NUL-terminated key, never empty (which would mean the root itself).
    unsafe { RegDeleteTreeW(root, sub.as_ptr()) == ERROR_SUCCESS }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_made_read_and_deleted_accents_and_all() {
        let base = format!(r"HKCU\Software\reIDM-test-{}", std::process::id());
        let key = format!(r"{base}\NativeMessagingHosts\com.example.host");
        assert_eq!(default_value(&key), None);
        let path = Path::new(r"C:\Users\José Ñandú\AppData\reidm\ホスト.json");
        assert!(set_default(&key, path), "the keys above it are made too");
        assert_eq!(default_value(&key).as_deref(), path.to_str());
        assert!(set_default(&key, Path::new(r"C:\b.json")), "written over");
        assert_eq!(default_value(&key).as_deref(), Some(r"C:\b.json"));
        assert!(delete(&base));
        assert_eq!(default_value(&key), None);
        assert!(!delete(&base), "nothing left to delete");
    }

    #[test]
    fn a_root_is_never_a_key() {
        for bad in ["HKCU", r"HKCU\", r"HKCU\\", r"HKCR\Software\x", ""] {
            assert!(split(bad).is_none(), "{bad:?}");
            assert!(!delete(bad), "{bad:?}");
        }
    }
}
