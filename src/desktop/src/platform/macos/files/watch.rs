//! Directory-level FSEvents. All events (including overflows) mark this
//! partition dirty. No callback ever reads names or mutates the index.
use super::scope::{self, Identity, NoDownload, UNAVAILABLE};
use objc2_foundation::{NSArray, NSString};
use std::{
    ffi::c_void,
    path::PathBuf,
    ptr::{NonNull, null},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

type Ptr = *mut c_void;
type Callback = unsafe extern "C" fn(Ptr, Ptr, usize, Ptr, *const u32, *const u64);

#[repr(C)]
struct Context {
    version: isize,
    info: Ptr,
    retain: unsafe extern "C" fn(*const c_void) -> *const c_void,
    release: unsafe extern "C" fn(*const c_void),
    description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *mut Context,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Ptr;
    fn FSEventStreamSetDispatchQueue(stream: Ptr, queue: Ptr);
    fn FSEventStreamStart(stream: Ptr) -> u8;
    fn FSEventStreamStop(stream: Ptr);
    fn FSEventStreamInvalidate(stream: Ptr);
    fn FSEventStreamRelease(stream: Ptr);
    fn dispatch_get_global_queue(priority: isize, flags: usize) -> Ptr;
}

unsafe extern "C" fn retain(info: *const c_void) -> *const c_void {
    // SAFETY: the caller holds the original Arc during stream creation.
    unsafe { Arc::increment_strong_count(info.cast::<AtomicBool>()) };
    info
}

unsafe extern "C" fn release(info: *const c_void) {
    // SAFETY: releases the matching stream-owned retain, after its callbacks.
    unsafe { Arc::decrement_strong_count(info.cast::<AtomicBool>()) };
}

unsafe extern "C" fn signal(_: Ptr, info: Ptr, _: usize, _: Ptr, _: *const u32, _: *const u64) {
    // SAFETY: FSEvents retains the context while delivering this callback.
    unsafe { &*info.cast::<AtomicBool>() }.store(true, Ordering::Release);
}

pub struct Watcher {
    stream: NonNull<c_void>,
    dirty: Arc<AtomicBool>,
    roots: Vec<(PathBuf, Identity)>,
}

impl Watcher {
    pub fn new(roots: &[PathBuf]) -> Result<Self, String> {
        let _policy = NoDownload::enter().ok_or(UNAVAILABLE)?;
        let mut verified = Vec::new();
        let mut names = Vec::new();
        for path in roots {
            let real = scope::normalize(path)?;
            let (_, file) = scope::open(&real, true).ok_or(UNAVAILABLE)?;
            names.push(NSString::from_str(real.to_str().ok_or(UNAVAILABLE)?));
            verified.push((real, Identity::read(&file).ok_or(UNAVAILABLE)?));
        }
        if names.is_empty() {
            return Err(UNAVAILABLE.into());
        }
        let paths = NSArray::from_retained_slice(&names);
        let dirty = Arc::new(AtomicBool::new(false));
        let info = Arc::into_raw(dirty.clone());
        let mut context = Context {
            version: 0,
            info: info.cast_mut().cast(),
            retain,
            release,
            description: None,
        };
        const WATCH_ROOT: u32 = 4;
        const NO_DEFER: u32 = 2;
        // SAFETY: NSArray<NSString> bridges to CFArrayRef. The stream copies
        // the context and retains its data. All lifecycle calls stay on the
        // creating file worker, never on the delivery queue.
        unsafe {
            let stream = NonNull::new(FSEventStreamCreate(
                null(),
                signal,
                &mut context,
                std::ptr::from_ref(&*paths).cast(),
                u64::MAX,
                0.1,
                WATCH_ROOT | NO_DEFER,
            ));
            // Balance into_raw even if creation failed. A live stream now
            // holds its own retain independently of the worker's Arc.
            drop(Arc::from_raw(info));
            let stream = stream.ok_or("无法监听目录变化")?;
            FSEventStreamSetDispatchQueue(stream.as_ptr(), dispatch_get_global_queue(0, 0));
            if FSEventStreamStart(stream.as_ptr()) == 0 {
                FSEventStreamInvalidate(stream.as_ptr());
                FSEventStreamRelease(stream.as_ptr());
                return Err("无法启动目录监听".into());
            }
            Ok(Self {
                stream,
                dirty,
                roots: verified,
            })
        }
    }

    pub fn active(&self) -> bool {
        !self.roots.is_empty()
    }

    pub fn current(&self) -> bool {
        let Some(_policy) = NoDownload::enter() else {
            return false;
        };
        self.roots.iter().all(|(path, id)| {
            scope::open(path, true)
                .is_some_and(|(real, file)| real == *path && Identity::read(&file) == Some(*id))
        })
    }

    pub fn changed(&mut self) -> bool {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return false;
        }
        if !self.current() {
            self.roots.clear();
        }
        true
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: this guard owns exactly one successfully started stream.
        unsafe {
            FSEventStreamStop(self.stream.as_ptr());
            FSEventStreamInvalidate(self.stream.as_ptr());
            FSEventStreamRelease(self.stream.as_ptr());
        }
    }
}
