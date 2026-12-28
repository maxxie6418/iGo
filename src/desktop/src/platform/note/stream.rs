//! RichEdit streams synchronously. A callback borrows the stack cookie only
//! until SendMessageW returns. Never hand the editor clipboard RTF or objects.
use super::{Control, re};
use crate::platform::note_common::text_rtf;

pub(super) const MAX: usize = 16 * 1024 * 1024;
pub(super) const TOO_LARGE: &str = "便签超过 16 MiB，请减少内容后重试";
const INVALID: &str = "无法读取便签，请检查原文件";
const LIMIT_ERROR: u32 = 223; // ERROR_FILE_TOO_LARGE

unsafe extern "system" fn read(cookie: usize, dst: *mut u8, size: i32, count: *mut i32) -> u32 {
    // SAFETY: EM_STREAMIN passes our current slice and a writable buffer.
    unsafe {
        let rest = &mut *(cookie as *mut &[u8]);
        let n = rest.len().min(size.max(0) as usize);
        if n > 0 {
            std::ptr::copy_nonoverlapping(rest.as_ptr(), dst, n);
            *rest = &rest[n..];
        }
        *count = n as i32;
    }
    0
}

unsafe extern "system" fn write(cookie: usize, src: *mut u8, size: i32, count: *mut i32) -> u32 {
    // SAFETY: EM_STREAMOUT passes our vector and a buffer valid for size bytes.
    unsafe {
        let out = &mut *(cookie as *mut Vec<u8>);
        *count = 0;
        if size <= 0 {
            return 0;
        }
        if out.len() + size as usize > MAX {
            return LIMIT_ERROR;
        }
        out.extend_from_slice(std::slice::from_raw_parts(src, size as usize));
        *count = size;
    }
    0
}

impl Control {
    pub(super) fn load(self, mut bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > MAX {
            return Err(TOO_LARGE.into());
        }
        if bytes.is_empty() {
            return Ok(());
        }
        if !text_rtf(bytes) {
            return Err(INVALID.into());
        }
        let mut stream = re::EDITSTREAM {
            dwCookie: (&raw mut bytes) as usize,
            dwError: 0,
            pfnCallback: Some(read),
        };
        self.send(
            re::EM_STREAMIN,
            re::SF_RTF as usize,
            (&raw mut stream) as isize,
        );
        if stream.dwError != 0 {
            return Err(INVALID.into());
        }
        Ok(())
    }

    pub(super) fn save(self) -> Result<Vec<u8>, String> {
        let mut bytes: Vec<u8> = Vec::new();
        let mut stream = re::EDITSTREAM {
            dwCookie: (&raw mut bytes) as usize,
            dwError: 0,
            pfnCallback: Some(write),
        };
        self.send(
            re::EM_STREAMOUT,
            re::SF_RTFNOOBJS as usize,
            (&raw mut stream) as isize,
        );
        while bytes.last() == Some(&0) {
            bytes.pop();
        }
        if stream.dwError == LIMIT_ERROR {
            Err(TOO_LARGE.into())
        } else if stream.dwError != 0 || !text_rtf(&bytes) {
            Err("无法生成便签 RTF".into())
        } else {
            Ok(bytes)
        }
    }
}
