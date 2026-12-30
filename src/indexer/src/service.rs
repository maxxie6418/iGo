use igo_indexer::{NAME, PIPE, invalid, wide};
use std::{
    ffi::c_void,
    fs::File,
    io::{self, BufWriter, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr::null_mut,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Services::*},
};

static STATUS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static BUSY: AtomicUsize = AtomicUsize::new(0);
fn report(state: u32, error: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: error,
        ..Default::default()
    };
    // SAFETY: handle is registered once in entry and valid until service exit.
    unsafe {
        SetServiceStatus(STATUS.load(Ordering::Acquire), &status);
    }
}
unsafe extern "system" fn control(code: u32) {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            // Dedicated stateless service process. Disconnect all readers;
            // clients discard incomplete frames and retry with standard scans.
            report(SERVICE_STOPPED, 0);
            std::process::exit(0)
        }
        SERVICE_CONTROL_INTERROGATE => report(SERVICE_RUNNING, 0),
        _ => (),
    }
}

fn pipe_at(name: &str, first: bool) -> io::Result<File> {
    let mut sd = null_mut();
    // Interactive clients get data read/write, never FILE_CREATE_PIPE_INSTANCE.
    let acl = wide("D:P(A;;GA;;;SY)(A;;0x00120083;;;IU)");
    // SAFETY: the security descriptor lives through CreateNamedPipe; the pipe
    // handle is transferred exactly once to the File on success.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attr = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let handle = CreateNamedPipeW(
            wide(name).as_ptr(),
            PIPE_ACCESS_DUPLEX
                | if first {
                    FILE_FLAG_FIRST_PIPE_INSTANCE
                } else {
                    0
                },
            PIPE_REJECT_REMOTE_CLIENTS | PIPE_TYPE_BYTE | PIPE_WAIT,
            16,
            128 * 1024,
            512,
            1000,
            &attr,
        );
        let err = io::Error::last_os_error();
        LocalFree(sd);
        if handle == INVALID_HANDLE_VALUE {
            return Err(err);
        }
        Ok(File::from_raw_handle(handle))
    }
}
static SESSIONS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
struct Slot(u32);
impl Slot {
    fn acquire(session: u32) -> io::Result<Self> {
        let mut list = SESSIONS.lock().map_err(|_| invalid())?;
        if list.iter().filter(|&&s| s == session).count() >= 4 {
            return Err(invalid());
        }
        list.push(session);
        Ok(Self(session))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        let mut list = SESSIONS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(i) = list.iter().position(|s| *s == self.0) {
            list.swap_remove(i);
        }
    }
}
struct Client;
impl Drop for Client {
    fn drop(&mut self) {
        // Never continue privileged processing after failed reversion.
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort()
        }
    }
}
fn serve(mut f: File) -> io::Result<()> {
    let mut session = 0;
    if unsafe { GetNamedPipeClientSessionId(f.as_raw_handle(), &mut session) } == 0 || session == 0
    {
        return Err(invalid());
    }
    let _slot = Slot::acquire(session)?;
    let handshake = igo_indexer::Deadline::new(5)?;
    let mut req = [0u8; 34];
    f.read_exact(&mut req)?;
    let drive = req[0];
    if !drive.is_ascii_uppercase() {
        return Err(invalid());
    }
    let parse = |i: usize| u64::from_le_bytes(req[i..i + 8].try_into().unwrap());
    let serial = u32::from_le_bytes(req[26..30].try_into().unwrap());
    if igo_indexer::serial(drive)? != serial {
        return Err(invalid());
    }
    let len = u32::from_le_bytes(req[30..].try_into().unwrap()) as usize;
    if len > 65536 {
        return Err(invalid());
    }
    let mut raw = vec![0; len];
    f.read_exact(&mut raw)?;
    let filters: Vec<_> = std::str::from_utf8(&raw)
        .map_err(|_| invalid())?
        .split_terminator('\0')
        .map(std::path::PathBuf::from)
        .collect();
    if filters.len() > 1024 {
        return Err(invalid());
    }
    drop(handshake);
    let _limit = igo_indexer::Deadline::new(if req[1] == igo_indexer::ENUM { 300 } else { 20 })?;
    let volume = crate::volume::Volume::open(drive, filters)?;
    // Only the fixed volume journal handle is opened by the service account.
    // Every directory access and output uses the local pipe client's token.
    if unsafe { ImpersonateNamedPipeClient(f.as_raw_handle()) } == 0 {
        return Err(invalid());
    }
    let _caller = Client;
    restrict(session)?;
    if igo_indexer::serial(drive)? != serial {
        return Err(invalid());
    }
    let mut output = BufWriter::with_capacity(128 * 1024, &mut f);
    volume.request(req[1], parse(2), parse(10), parse(18), &mut output)?;
    output.flush()
}

unsafe extern "system" fn entry(_: u32, _: *mut *mut u16) {
    let handle = unsafe { RegisterServiceCtrlHandlerW(wide(NAME).as_ptr(), Some(control)) };
    if handle.is_null() {
        return;
    }
    STATUS.store(handle, Ordering::Release);
    let mut first = true;
    loop {
        let Ok(file) = pipe_at(PIPE, first) else {
            report(SERVICE_STOPPED, ERROR_OPEN_FAILED);
            return;
        };
        if first {
            report(SERVICE_RUNNING, 0);
            first = false;
        }
        if unsafe { ConnectNamedPipe(file.as_raw_handle(), null_mut()) } == 0
            && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED
        {
            continue;
        }
        if BUSY.fetch_add(1, Ordering::AcqRel) >= 8 {
            BUSY.fetch_sub(1, Ordering::Release);
            continue;
        }
        if std::thread::Builder::new()
            .spawn(move || {
                struct Count;
                impl Drop for Count {
                    fn drop(&mut self) {
                        BUSY.fetch_sub(1, Ordering::Release);
                    }
                }
                let _count = Count;
                let _ = serve(file);
            })
            .is_err()
        {
            BUSY.fetch_sub(1, Ordering::Release);
        }
    }
}
pub fn run() -> io::Result<()> {
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(entry),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn restrict(session: u32) -> io::Result<()> {
    use std::os::windows::io::OwnedHandle;
    use windows_sys::Win32::System::Threading::*;
    let mut raw = null_mut();
    // SAFETY: only the current pipe thread is changed. Never use a primary
    // token or accept an identification-only or cross-session connection.
    unsafe {
        if OpenThreadToken(
            GetCurrentThread(),
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
            1,
            &mut raw,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(raw);
        let read = |kind| {
            let mut value = 0u32;
            let mut size = 0;
            (GetTokenInformation(
                token.as_raw_handle(),
                kind,
                (&raw mut value).cast(),
                4,
                &mut size,
            ) != 0
                && size == 4)
                .then_some(value)
        };
        if read(TokenSessionId) != Some(session)
            || read(TokenImpersonationLevel) != Some(SecurityImpersonation as u32)
        {
            return Err(invalid());
        }
        let mut reduced = null_mut();
        if CreateRestrictedToken(
            token.as_raw_handle(),
            DISABLE_MAX_PRIVILEGE,
            0,
            null_mut(),
            0,
            null_mut(),
            0,
            null_mut(),
            &mut reduced,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let reduced = OwnedHandle::from_raw_handle(reduced);
        if SetThreadToken(null_mut(), reduced.as_raw_handle()) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    #[test]
    fn local_request_uses_interactive_callers_restricted_token() {
        let name = format!(r"\\.\pipe\igo-isolated-probe-{}", std::process::id());
        let mut server = pipe_at(&name, true).unwrap();
        let mut client = File::options()
            .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IMPERSONATION)
            .open(name)
            .unwrap();
        let thread = std::thread::spawn(move || {
            let _timeout = igo_indexer::Deadline::new(4).unwrap();
            let mut b = [0];
            server.read_exact(&mut b).unwrap();
            let mut session = 0;
            unsafe {
                assert_ne!(
                    GetNamedPipeClientSessionId(server.as_raw_handle(), &mut session),
                    0
                );
                assert_ne!(ImpersonateNamedPipeClient(server.as_raw_handle()), 0);
            }
            let _client = Client;
            assert!(restrict(session.wrapping_add(1)).is_err());
            restrict(session).unwrap();
            server.write_all(b"ok").unwrap();
        });
        client.write_all(b"1").unwrap();
        let mut reply = [0; 2];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"ok");
        thread.join().unwrap();
    }
}
