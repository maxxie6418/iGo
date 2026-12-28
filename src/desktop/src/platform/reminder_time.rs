//! Convert Unix seconds to the user's local wall clock. Round-trip validation
//! rejects dates normalized by libc and nonexistent times during DST changes.
type Parts = [u16; 5];

pub fn format(at: u64) -> Option<String> {
    let [year, month, day, hour, minute] = local(at)?;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"
    ))
}
pub fn parse(input: &str) -> Option<u64> {
    let input = input.trim();
    if !input.is_ascii() || input.len() != 16 {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| input.get(range)?.parse::<u16>().ok();
    let parts = [
        digits(0..4)?,
        digits(5..7)?,
        digits(8..10)?,
        digits(11..13)?,
        digits(14..16)?,
    ];
    if parts[0] < 1970 {
        return None;
    }
    let at = unix(parts)?;
    (format(at)? == input).then_some(at)
}

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
        TzSpecificLocalTimeToSystemTime,
    },
};
#[cfg(windows)]
const OFFSET: u64 = 11_644_473_600;
#[cfg(windows)]
fn local(at: u64) -> Option<Parts> {
    let ticks = at.checked_add(OFFSET)?.checked_mul(10_000_000)?;
    let file = FILETIME {
        dwHighDateTime: (ticks >> 32) as u32,
        dwLowDateTime: ticks as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut wall = SYSTEMTIME::default();
    // SAFETY: both outputs are valid, and a null time zone means the current system setting.
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut wall) == 0
        {
            return None;
        }
    }
    Some([wall.wYear, wall.wMonth, wall.wDay, wall.wHour, wall.wMinute])
}
#[cfg(windows)]
fn unix([w_year, w_month, w_day, w_hour, w_minute]: Parts) -> Option<u64> {
    let wall = SYSTEMTIME {
        wYear: w_year,
        wMonth: w_month,
        wDay: w_day,
        wHour: w_hour,
        wMinute: w_minute,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut file = FILETIME::default();
    // SAFETY: use the system time zone and distinct initialized input/output buffers.
    unsafe {
        if TzSpecificLocalTimeToSystemTime(std::ptr::null(), &wall, &mut utc) == 0
            || SystemTimeToFileTime(&utc, &mut file) == 0
        {
            return None;
        }
    }
    let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
    (ticks / 10_000_000).checked_sub(OFFSET)
}

#[cfg(target_os = "macos")]
fn local(at: u64) -> Option<Parts> {
    let time: libc::time_t = at.try_into().ok()?;
    // SAFETY: localtime_r initializes the provided tm on success.
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    let t = unsafe { libc::localtime_r(&time, out.as_mut_ptr()).as_ref()? };
    Some([
        (t.tm_year + 1900).try_into().ok()?,
        (t.tm_mon + 1) as u16,
        t.tm_mday as u16,
        t.tm_hour as u16,
        t.tm_min as u16,
    ])
}
#[cfg(target_os = "macos")]
fn unix([year, month, day, hour, minute]: Parts) -> Option<u64> {
    // SAFETY: tm contains integers and a nullable zone pointer. mktime applies the user's local DST rules.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    t.tm_year = i32::from(year) - 1900;
    t.tm_mon = i32::from(month) - 1;
    t.tm_mday = day.into();
    t.tm_hour = hour.into();
    t.tm_min = minute.into();
    t.tm_isdst = -1;
    unsafe { libc::mktime(&mut t) }.try_into().ok()
}
#[test]
fn local_clock_roundtrips() {
    let when = "2028-02-29 12:35";
    assert_eq!(format(parse(when).unwrap()).as_deref(), Some(when));
    for bad in [
        "2027-02-29 12:00",
        "2026-03-01 24:00",
        "2027-03-01 12:60",
        "今天六点",
        "2027/03/01 12:00",
    ] {
        assert!(parse(bad).is_none())
    }
}
