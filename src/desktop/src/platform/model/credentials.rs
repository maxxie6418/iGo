use super::{Endpoint, Result};
use std::fmt::Write;
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::*,
};

#[cfg(target_os = "macos")]
const CRED_MAX_CREDENTIAL_BLOB_SIZE: u32 = 2560;
#[cfg(windows)]
const VAULT: &str = "无法访问 Windows 凭据管理器，请检查当前账户";
const BAD_KEY: &str = "密钥不可用，请重新填写，不要包含空格或换行";

#[cfg(all(target_os = "macos", not(test)))]
#[path = "../macos/keychain.rs"]
mod keychain;
#[cfg(all(target_os = "macos", not(test)))]
pub(super) use keychain::{read, save};

#[cfg(all(windows, not(test)))]
pub(super) use {read_windows as read, save_windows as save};

// A normal unit or Slint test must never touch an account's saved secrets,
// even when it selects a real preset name. The opt-in round trip below is
// the only test that deliberately uses Windows, with a unique dummy target.
#[cfg(test)]
thread_local! {
    static SAMPLE: std::cell::RefCell<std::collections::BTreeMap<Vec<u16>, String>> = const {
        std::cell::RefCell::new(std::collections::BTreeMap::new())
    };
}
#[cfg(test)]
pub(super) fn read(addr: &Endpoint, model: &str) -> Result<String> {
    Ok(SAMPLE.with_borrow(|keys| keys.get(&target(addr, model)).cloned().unwrap_or_default()))
}
#[cfg(test)]
pub(super) fn save(addr: &Endpoint, model: &str, key: &str) -> Result<()> {
    SAMPLE.with_borrow_mut(|keys| {
        let id = target(addr, model);
        if key.is_empty() {
            keys.remove(&id);
        } else {
            check(key)?;
            keys.insert(id, key.to_owned());
        }
        Ok(())
    })
}

// Windows compares target names case-insensitively. Hex preserves path/model case,
// and the forbidden NUL separator makes the two variable-length fields unambiguous.
pub(super) fn target(addr: &Endpoint, model: &str) -> Vec<u16> {
    let scheme = if addr.secure { "https" } else { "http" };
    let mut text = format!(
        "{}/rewrite/{scheme}/{}/{}:",
        crate::storage::profile_name(),
        addr.host,
        addr.port
    );
    for byte in addr.path.bytes().chain([0]).chain(model.bytes()) {
        let _ = write!(&mut text, "{byte:02x}");
    }
    text.encode_utf16().chain([0]).collect()
}

fn check(key: &str) -> Result<()> {
    if key.is_empty()
        || key.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        || !key.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(BAD_KEY);
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn save_windows(addr: &Endpoint, model: &str, key: &str) -> Result<()> {
    let mut target = target(addr, model);
    if key.is_empty() {
        // SAFETY: owned, terminated UTF-16 target; delete only this named item.
        return unsafe {
            if CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) != 0
                || GetLastError() == ERROR_NOT_FOUND
            {
                Ok(())
            } else {
                Err(VAULT)
            }
        };
    }
    check(key)?;
    let mut user: Vec<_> = crate::storage::profile_name()
        .encode_utf16()
        .chain([0])
        .collect();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        CredentialBlobSize: key.len() as u32,
        CredentialBlob: key.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: CredWriteW reads all input buffers synchronously.
    if unsafe { CredWriteW(&cred, 0) } != 0 {
        Ok(())
    } else {
        Err(VAULT)
    }
}

#[cfg(windows)]
pub(super) fn read_windows(addr: &Endpoint, model: &str) -> Result<String> {
    let target = target(addr, model);
    let mut ptr = ptr::null_mut();
    // SAFETY: the successful call owns one credential allocation. Copy the blob
    // only within its size and release it once, including malformed entries.
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
            return if GetLastError() == ERROR_NOT_FOUND {
                Ok(String::new())
            } else {
                Err(VAULT)
            };
        }
        let item = &*ptr;
        let value = if item.CredentialBlob.is_null()
            || item.CredentialBlobSize > CRED_MAX_CREDENTIAL_BLOB_SIZE
        {
            Err(BAD_KEY)
        } else {
            let bytes =
                std::slice::from_raw_parts(item.CredentialBlob, item.CredentialBlobSize as usize);
            std::str::from_utf8(bytes)
                .map_err(|_| BAD_KEY)
                .and_then(|s| check(s).map(|_| s.to_owned()))
        };
        CredFree(ptr.cast());
        value
    }
}

#[test]
fn reject_header_injection_and_invalid_secrets() {
    for key in ["", "a b", "\r\nX: test", "\0", &"k".repeat(2561)] {
        assert!(check(key).is_err());
    }
    assert!(check("example-token_1.2").is_ok());
}

#[cfg(windows)]
#[test]
#[ignore = "uses a unique synthetic credential in the local Windows vault"]
fn isolated_vault_round_trip() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let url = format!("https://fixture-{stamp}.invalid/v1");
    let addr = Endpoint::chat(&url, "test").unwrap();
    assert!(read_windows(&addr, "test").unwrap().is_empty());
    save_windows(&addr, "test", "synthetic-test-value").unwrap();
    let restored = read_windows(&addr, "test");
    let unrelated = read_windows(&addr, "other");
    save_windows(&addr, "test", "").unwrap();
    assert!(read_windows(&addr, "test").unwrap().is_empty());
    assert!(restored.unwrap() == "synthetic-test-value");
    assert!(unrelated.unwrap().is_empty());
}
