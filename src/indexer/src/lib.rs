//! Local-only index service client. Only fixed drive letters and bounded
//! journal intervals and exclusion filters cross the request boundary.
#![cfg(windows)]
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::{Pipes::*, Services::*},
};

pub const NAME: &str = "iGoFileIndex";
pub const PIPE: &str = r"\\.\pipe\iGoFileIndex-v2";
pub const PROBE: u8 = 1;
pub const ENUM: u8 = 2;
pub const DELTA: u8 = 3;
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub fn service_pid() -> Option<u32> {
    // SAFETY: SCM handles are checked and closed on all paths.
    unsafe {
        let mgr = OpenSCManagerW(null_mut(), null_mut(), SC_MANAGER_CONNECT);
        if mgr.is_null() {
            return None;
        }
        let svc = OpenServiceW(mgr, wide(NAME).as_ptr(), SERVICE_QUERY_STATUS);
        CloseServiceHandle(mgr);
        if svc.is_null() {
            return None;
        }
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut read = 0;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            (&raw mut status).cast(),
            size_of_val(&status) as u32,
            &mut read,
        );
        CloseServiceHandle(svc);
        (ok != 0 && status.dwCurrentState == SERVICE_RUNNING && status.dwProcessId != 0)
            .then_some(status.dwProcessId)
    }
}

fn connect(
    root: &Path,
    op: u8,
    id: u64,
    start: u64,
    end: u64,
    exclusions: &[std::path::PathBuf],
) -> io::Result<BufReader<File>> {
    let bytes = root.as_os_str().as_encoded_bytes();
    if bytes.len() != 3 || !bytes[0].is_ascii_uppercase() || &bytes[1..] != b":\\" {
        return Err(invalid());
    }
    let pid = service_pid().ok_or_else(invalid)?;
    let mut f = File::options()
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IMPERSONATION)
        .open(PIPE)?;
    let mut actual = 0;
    // Do not write any request to an unrelated server.
    if unsafe { GetNamedPipeServerProcessId(f.as_raw_handle(), &mut actual) } == 0
        || actual != pid
        || service_pid() != Some(actual)
    {
        return Err(invalid());
    }
    let mut request = [0u8; 26];
    request[0] = bytes[0];
    request[1] = op;
    request[2..10].copy_from_slice(&id.to_le_bytes());
    request[10..18].copy_from_slice(&start.to_le_bytes());
    request[18..].copy_from_slice(&end.to_le_bytes());
    let mut filters = Vec::new();
    for p in exclusions {
        let s = p.to_str().ok_or_else(invalid)?;
        if s.contains('\0') {
            return Err(invalid());
        }
        filters.extend_from_slice(s.as_bytes());
        filters.push(0);
    }
    if filters.len() > 65536 {
        return Err(invalid());
    }
    f.write_all(&request)?;
    let serial = serial(bytes[0])?;
    f.write_all(&serial.to_le_bytes())?;
    f.write_all(&(filters.len() as u32).to_le_bytes())?;
    f.write_all(&filters)?;
    Ok(BufReader::with_capacity(128 * 1024, f))
}

pub fn checkpoint(root: &Path) -> Option<(u64, u64)> {
    let _limit = Deadline::new(5).ok()?;
    let mut f = connect(root, PROBE, 0, 0, 0, &[]).ok()?;
    let mut reply = [0; 16];
    f.read_exact(&mut reply).ok()?;
    Some((
        u64::from_le_bytes(reply[..8].try_into().ok()?),
        u64::from_le_bytes(reply[8..].try_into().ok()?),
    ))
}

pub fn stream(
    root: &Path,
    op: u8,
    id: u64,
    start: u64,
    end: u64,
    exclusions: &[std::path::PathBuf],
    mut visit: impl FnMut(u8, &str) -> io::Result<()>,
) -> io::Result<()> {
    let _limit = Deadline::new(if op == ENUM { 300 } else { 20 })?;
    let mut f = connect(root, op, id, start, end, exclusions)?;
    let mut buf = Vec::new();
    loop {
        let mut header = [0; 5];
        f.read_exact(&mut header)?;
        let n = u32::from_le_bytes(header[1..].try_into().unwrap()) as usize;
        if n == 0 && header[0] == 0 {
            return Ok(());
        }
        if n == 0 || n > 128 * 1024 {
            return Err(invalid());
        }
        buf.resize(n, 0);
        f.read_exact(&mut buf)?;
        visit(header[0], std::str::from_utf8(&buf).map_err(|_| invalid())?)?;
    }
}

pub fn serial(drive: u8) -> io::Result<u32> {
    if !drive.is_ascii_uppercase() {
        return Err(invalid());
    }
    let mut serial = 0;
    let root = wide(&format!("{}:\\", drive as char));
    if unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            null_mut(),
            0,
            &mut serial,
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(serial)
}

// A pipe's default timeout only covers WaitNamedPipe. Bound synchronous I/O
// separately. Join before this thread can move on to another operation.
pub struct Deadline(
    std::sync::mpsc::Sender<()>,
    Option<std::thread::JoinHandle<()>>,
);
impl Deadline {
    pub fn new(seconds: u64) -> io::Result<Self> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::{IO::CancelSynchronousIo, Threading::*};
        let h = unsafe { OpenThread(THREAD_TERMINATE, 0, GetCurrentThreadId()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let owner = unsafe { OwnedHandle::from_raw_handle(h) };
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().spawn(move || {
            let mut wait = std::time::Duration::from_secs(seconds);
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(wait) {
                unsafe {
                    CancelSynchronousIo(owner.as_raw_handle());
                }
                wait = std::time::Duration::from_millis(100);
            }
        })?;
        Ok(Self(tx, Some(thread)))
    }
}
impl Drop for Deadline {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(h) = self.1.take() {
            let _ = h.join();
        }
    }
}

pub fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return false;
    }
    let base = name.split('.').next().unwrap_or_default().trim_end();
    if base.len() > 8 {
        return true;
    }
    let base = base.to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
