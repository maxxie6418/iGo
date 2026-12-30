//! Reuse the checked directory handle. FileFullDirectoryInfo does not need
//! a short name or a second directory open for each directory.
use std::{
    fs::File,
    io,
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES},
    Storage::FileSystem::*,
};

pub(super) fn enumerate(
    file: &File,
    path: &Path,
    buffer: &mut [u64],
    mut visit: impl FnMut(Option<String>, u32) -> bool,
) -> io::Result<()> {
    let mut first = true;
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    loop {
        // SAFETY: a checked directory handle and aligned writable buffer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                if first {
                    FileFullDirectoryRestartInfo
                } else {
                    FileFullDirectoryInfo
                },
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer) as u32,
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            if matches!(e.raw_os_error(),Some(n) if n==ERROR_NO_MORE_FILES as i32 || n==ERROR_FILE_NOT_FOUND as i32)
            {
                return Ok(());
            }
            if !first {
                return Err(e);
            }
            // Some local filesystems don't implement the bulk API.
            for entry in std::fs::read_dir(path)? {
                let item = entry?;
                let attrs = item.metadata()?.file_attributes();
                if !visit(item.file_name().into_string().ok(), attrs) {
                    break;
                }
            }
            return Ok(());
        }
        first = false;
        // SAFETY: all bytes initialized. Read integers from slices, never
        // create a variable-length native struct from an unchecked offset.
        let mut data = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size_of_val(buffer))
        };
        loop {
            if data.len() < 68 {
                return Err(invalid());
            }
            let field = |pos| u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            let next = field(0) as usize;
            let len = field(60) as usize;
            if len == 0
                || !len.is_multiple_of(2)
                || len > data.len() - 68
                || (next != 0 && (next < 68 + len || next > data.len()))
            {
                return Err(invalid());
            }
            let name = char::decode_utf16(
                data[68..68 + len]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes),
            )
            .collect::<Result<String, _>>()
            .ok();
            if !matches!(name.as_deref(), Some("." | "..")) && !visit(name, field(56)) {
                return Ok(());
            }
            if next == 0 {
                break;
            }
            data = &data[next..];
        }
    }
}
