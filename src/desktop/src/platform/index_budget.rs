//! Apply only to scan producers. A throttled walk must never stall queries.
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Activity {
    Idle,
    Active,
    Battery,
}

// Bound a continuous slice instead of charging every 256 names. Small
// directories can finish without sleeping. A blocked read can cost at most
// one break, never a backlog of sleeps.
fn rest_ms(activity: Activity, typing: bool, elapsed: Duration) -> u64 {
    let (slice, rest) = match (activity, typing) {
        (_, true) => (6, 8),
        (Activity::Battery, false) => (12, 6),
        (Activity::Active, false) => (24, 2),
        (Activity::Idle, false) => return 0,
    };
    if elapsed >= Duration::from_millis(slice) {
        rest
    } else {
        0
    }
}

pub struct Budget {
    sampled: Instant,
    started: Instant,
    activity: Activity,
}
impl Budget {
    pub fn new() -> Self {
        let activity = activity();
        let now = Instant::now();
        Self {
            sampled: now,
            started: now,
            activity,
        }
    }
    pub fn resume(&mut self) {
        self.started = Instant::now();
    }
    pub fn yield_to_user(&mut self, typing: bool) {
        if self.sampled.elapsed() >= Duration::from_secs(3) {
            self.activity = activity();
            self.sampled = Instant::now();
        }
        let ms = rest_ms(self.activity, typing, self.started.elapsed());
        if ms > 0 {
            std::thread::sleep(Duration::from_millis(ms));
            self.resume();
        }
    }
}

#[cfg(windows)]
pub fn lower_priority() {
    use windows_sys::Win32::System::Threading::*;
    // SAFETY: the pseudo-handle always refers to this scan thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}
#[cfg(windows)]
fn activity() -> Activity {
    use windows_sys::Win32::{
        System::{Power::*, SystemInformation::GetTickCount},
        UI::Input::KeyboardAndMouse::*,
    };
    let mut power = SYSTEM_POWER_STATUS::default();
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: synchronous calls write to correctly sized local structures.
    unsafe {
        if GetSystemPowerStatus(&mut power) != 0 && power.ACLineStatus == 0 {
            Activity::Battery
        } else if GetLastInputInfo(&mut input) != 0
            && GetTickCount().wrapping_sub(input.dwTime) > 10000
        {
            Activity::Idle
        } else {
            Activity::Active
        }
    }
}

#[cfg(target_os = "macos")]
pub fn lower_priority() {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, priority: i32) -> i32;
    }
    // SAFETY: QOS_CLASS_UTILITY, default relative priority, current thread only.
    unsafe {
        pthread_set_qos_class_self_np(0x11, 0);
    }
}
#[cfg(target_os = "macos")]
fn activity() -> Activity {
    use core_foundation::{
        base::{CFRelease, CFTypeRef},
        string::CFStringRef,
    };
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSGetProvidingPowerSourceType(info: CFTypeRef) -> CFStringRef;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    // SAFETY: the providing type is borrowed until release of the snapshot.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if !info.is_null() {
            use core_foundation::{base::TCFType, string::CFString};
            let kind = IOPSGetProvidingPowerSourceType(info);
            let battery = !kind.is_null()
                && CFString::wrap_under_get_rule(kind).to_string() == "Battery Power";
            CFRelease(info);
            if battery {
                return Activity::Battery;
            }
        }
        if CGEventSourceSecondsSinceLastEventType(0, u32::MAX) > 10. {
            Activity::Idle
        } else {
            Activity::Active
        }
    }
}

// Eligibility for optional catch-up is stricter than foreground indexing.
// Unknown power or input information never counts as idle.
#[cfg(windows)]
pub fn maintenance_idle() -> bool {
    use windows_sys::Win32::{
        System::{Power::*, SystemInformation::GetTickCount},
        UI::Input::KeyboardAndMouse::*,
    };
    let mut power = SYSTEM_POWER_STATUS::default();
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: synchronous queries into initialized structures of the required sizes.
    unsafe {
        GetSystemPowerStatus(&mut power) != 0
            && power.ACLineStatus == 1
            && GetLastInputInfo(&mut input) != 0
            && GetTickCount().wrapping_sub(input.dwTime) >= 300_000
    }
}

#[cfg(target_os = "macos")]
pub fn maintenance_idle() -> bool {
    use core_foundation::{
        base::{CFRelease, TCFType},
        string::{CFString, CFStringRef},
    };
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> *const core::ffi::c_void;
        fn IOPSGetProvidingPowerSourceType(info: *const core::ffi::c_void) -> CFStringRef;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    // SAFETY: release the snapshot after reading its borrowed power source.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return false;
        }
        let kind = IOPSGetProvidingPowerSourceType(info);
        let ac = !kind.is_null() && CFString::wrap_under_get_rule(kind) == "AC Power";
        CFRelease(info);
        ac && CGEventSourceSecondsSinceLastEventType(0, u32::MAX) >= 300.
    }
}

#[cfg(windows)]
pub struct Load(windows_sys::Win32::System::Ioctl::DISK_PERFORMANCE);
#[cfg(windows)]
impl Load {
    pub fn sample(root: &std::path::Path) -> Option<Self> {
        use std::{
            fs::File,
            os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        };
        use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::*};
        let drive = root
            .to_str()?
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)?;
        let handle = File::options()
            .access_mode(0)
            .share_mode(7)
            .open(format!(r"\\.\{drive}:"))
            .ok()?;
        let mut data = DISK_PERFORMANCE::default();
        let mut bytes = 0;
        // SAFETY: query cumulative counters only. No performance settings are changed.
        let ok = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                IOCTL_DISK_PERFORMANCE,
                std::ptr::null(),
                0,
                std::ptr::from_mut(&mut data).cast(),
                size_of::<DISK_PERFORMANCE>() as u32,
                &mut bytes,
                std::ptr::null_mut(),
            )
        };
        (ok != 0 && bytes as usize >= size_of::<DISK_PERFORMANCE>()).then_some(Self(data))
    }
    pub fn quiet_since(&self, old: &Self) -> bool {
        let elapsed = self.0.QueryTime.saturating_sub(old.0.QueryTime);
        let idle = self.0.IdleTime.saturating_sub(old.0.IdleTime);
        self.0.StorageDeviceNumber == old.0.StorageDeviceNumber
            && self.0.QueueDepth < 2
            && elapsed > 0
            && idle >= elapsed / 10 * 7
    }
}

#[cfg(target_os = "macos")]
pub struct Load(Instant, i64, i64);
#[cfg(target_os = "macos")]
impl Load {
    pub fn sample(_: &std::path::Path) -> Option<Self> {
        use core_foundation::{
            base::{CFRelease, TCFType},
            string::CFString,
        };
        use std::ffi::c_void;
        type Ref = *const c_void;
        #[link(name = "IOKit", kind = "framework")]
        unsafe extern "C" {
            fn IOServiceMatching(name: *const i8) -> *mut c_void;
            fn IOServiceGetMatchingServices(port: u32, matching: *mut c_void, out: *mut u32)
            -> i32;
            fn IOIteratorNext(iter: u32) -> u32;
            fn IOObjectRelease(obj: u32) -> i32;
            fn IORegistryEntryCreateCFProperty(
                obj: u32,
                key: Ref,
                allocator: Ref,
                opts: u32,
            ) -> Ref;
        }
        unsafe extern "C" {
            fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
            fn CFNumberGetValue(value: Ref, kind: isize, out: *mut i64) -> bool;
            fn CFGetTypeID(value: Ref) -> usize;
            fn CFDictionaryGetTypeID() -> usize;
            fn CFNumberGetTypeID() -> usize;
        }
        let mut iter = 0;
        let mut total = 0i64;
        let mut ops = 0i64;
        let mut found = false;
        // SAFETY: IOKit consumes the matching dictionary. Check CF object types
        // before borrowing numbers, and release each copied property and handle.
        unsafe {
            let matching = IOServiceMatching(c"IOBlockStorageDriver".as_ptr());
            if matching.is_null() || IOServiceGetMatchingServices(0, matching, &mut iter) != 0 {
                return None;
            }
            loop {
                let obj = IOIteratorNext(iter);
                if obj == 0 {
                    break;
                }
                let stats = IORegistryEntryCreateCFProperty(
                    obj,
                    CFString::new("Statistics").as_CFTypeRef(),
                    std::ptr::null(),
                    0,
                );
                IOObjectRelease(obj);
                if stats.is_null() {
                    continue;
                }
                if CFGetTypeID(stats) == CFDictionaryGetTypeID() {
                    let read = |key: &str| {
                        let value = CFDictionaryGetValue(stats, CFString::new(key).as_CFTypeRef());
                        let mut n = 0;
                        (!value.is_null()
                            && CFGetTypeID(value) == CFNumberGetTypeID()
                            && CFNumberGetValue(value, 4, &mut n))
                        .then_some(n)
                    };
                    if let (Some(r), Some(w), Some(a), Some(b)) = (
                        read("Bytes (Read)"),
                        read("Bytes (Write)"),
                        read("Operations (Read)"),
                        read("Operations (Write)"),
                    ) {
                        found = true;
                        total = total.saturating_add(r).saturating_add(w);
                        ops = ops.saturating_add(a).saturating_add(b);
                    }
                }
                CFRelease(stats);
            }
            IOObjectRelease(iter);
        }
        found.then_some(Self(Instant::now(), total, ops))
    }
    pub fn quiet_since(&self, old: &Self) -> bool {
        let sec = self.0.duration_since(old.0).as_secs_f64();
        self.1 >= old.1
            && self.2 >= old.2
            && ((self.1 - old.1) as f64) < sec * 8_388_608.
            && ((self.2 - old.2) as f64) < sec * 200.
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_jobs_and_idle_scans_do_not_sleep() {
        for activity in [Activity::Idle, Activity::Active, Activity::Battery] {
            for typing in [false, true] {
                assert_eq!(rest_ms(activity, typing, Duration::from_millis(5)), 0);
            }
        }
        assert_eq!(rest_ms(Activity::Idle, false, Duration::MAX), 0);
    }
    #[test]
    fn typing_and_battery_yield_earlier_without_accumulating_debt() {
        let short = Duration::from_millis(6);
        assert_eq!(rest_ms(Activity::Idle, true, short), 8);
        assert_eq!(rest_ms(Activity::Battery, true, short), 8);
        assert_eq!(rest_ms(Activity::Battery, false, short), 0);
        let medium = Duration::from_millis(12);
        assert_eq!(rest_ms(Activity::Battery, false, medium), 6);
        assert_eq!(rest_ms(Activity::Active, false, medium), 0);
        assert_eq!(rest_ms(Activity::Active, false, Duration::MAX), 2);
        assert_eq!(rest_ms(Activity::Battery, true, Duration::MAX), 8);
    }
}
