//! Core Audio reports open output streams, not Now Playing metadata.
//! Only macOS chooses the recipient of a system media key.
use super::Track;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_graphics::{CGEvent, CGEventTapLocation, CGPreflightPostEventAccess};
use std::{
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};

pub(super) const ID: &str = "system";
#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
fn address(key: &[u8; 4]) -> Address {
    Address {
        selector: u32::from_be_bytes(*key),
        scope: u32::from_be_bytes(*b"glob"),
        element: 0,
    }
}
#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        obj: u32,
        a: &Address,
        n: u32,
        q: *const c_void,
        size: &mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        obj: u32,
        a: &Address,
        n: u32,
        q: *const c_void,
        size: &mut u32,
        out: *mut c_void,
    ) -> i32;
}
unsafe extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
}
fn read(obj: u32, key: &[u8; 4], out: &mut [u32]) -> Option<usize> {
    let mut size = std::mem::size_of_val(out) as u32;
    // Only used with arrays of AudioObjectID or 32-bit scalar properties.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            &address(key),
            0,
            ptr::null(),
            &mut size,
            out.as_mut_ptr().cast(),
        )
    };
    (status == 0 && size % 4 == 0 && size as usize <= std::mem::size_of_val(out))
        .then_some(size as usize / 4)
}
fn scalar(obj: u32, key: &[u8; 4]) -> Option<u32> {
    let mut value = [0];
    (read(obj, key, &mut value)? == 1).then_some(value[0])
}
fn app(pid: u32) -> Option<String> {
    let mut path = [0u8; 4096];
    let n = unsafe { proc_pidpath(pid as i32, path.as_mut_ptr().cast(), path.len() as u32) };
    if n <= 0 {
        return None;
    }
    let path = std::str::from_utf8(path.get(..n as usize)?).ok()?;
    if path.contains("/WebKit.framework/") {
        return Some("网页媒体".into());
    }
    let outer = match path.split_once(".app/Contents/") {
        Some((outer, _)) => outer,
        None if path.starts_with("/System/") || path.starts_with("/usr/") => return None,
        None => path,
    };
    let name = outer.rsplit('/').next()?;
    (!matches!(
        name,
        "Siri" | "SystemUIServer" | "NotificationCenter" | "ControlCenter"
    ))
    .then(|| name.to_owned())
}
fn outputs() -> Vec<(u32, String)> {
    let mut bytes = 0;
    if unsafe { AudioObjectGetPropertyDataSize(1, &address(b"prs#"), 0, ptr::null(), &mut bytes) }
        != 0
        || !(4..=65536).contains(&bytes)
    {
        return vec![];
    }
    let mut objects = vec![0; bytes as usize / 4];
    let count = read(1, b"prs#", &mut objects).unwrap_or(0);
    let mut sessions: Vec<_> = objects[..count]
        .iter()
        .filter_map(|&obj| {
            if scalar(obj, b"piro")? == 0 {
                return None;
            }
            let pid = scalar(obj, b"ppid")?;
            if pid == std::process::id() {
                return None;
            }
            Some((pid, app(pid)?))
        })
        .collect();
    sessions.sort_unstable();
    sessions.dedup();
    sessions
}

#[derive(Default)]
pub(super) struct Recent(Option<(Instant, Vec<(u32, String)>)>);
impl Recent {
    pub(super) fn session(&mut self) -> Option<(Track, bool)> {
        let current = outputs();
        // When another application has output, let macOS route media keys
        // even if a dedicated player also reports playing.
        let prefer_system = current.iter().any(|(_, name)| {
            !matches!(
                name.as_str(),
                "Music" | "Spotify" | "NeteaseMusic" | "网易云音乐"
            )
        });
        if !current.is_empty() {
            self.0 = Some((Instant::now(), current));
        }
        let (when, sources) = self.0.as_ref()?;
        if when.elapsed() > Duration::from_secs(300)
            || sources
                .iter()
                .any(|(pid, name)| app(*pid).as_ref() != Some(name))
        {
            self.0 = None;
            return None;
        }
        let access = CGPreflightPostEventAccess();
        Some((
            Track {
                cover: None,
                player: ID.into(),
                id: sources
                    .iter()
                    .map(|s| s.0.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
                title: "系统媒体".into(),
                artist: if !access {
                    "需辅助功能".into()
                } else if sources.len() == 1 {
                    sources[0].1.clone()
                } else {
                    "多个音频来源".into()
                },
                playing: false,
                permission: !access,
                can_play: access,
                can_prev: access,
                can_next: access,
            },
            prefer_system,
        ))
    }
}
fn events(action: &str) -> Option<[objc2::rc::Retained<CGEvent>; 2]> {
    let code = match action {
        "play" | "pause" => 16,
        "next" => 17,
        "prev" => 18,
        _ => return None,
    };
    let make = |flags: isize| {
        NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::SystemDefined,Default::default(),NSEventModifierFlags(flags as usize),0.,0,None,8,(code<<16)|flags,-1
        )?.CGEvent()
    };
    Some([make(0xa00)?, make(0xb00)?])
}
pub(super) fn send(action: &str) -> Result<(), ()> {
    if !CGPreflightPostEventAccess() {
        return Err(());
    }
    objc2::rc::autoreleasepool(|_| {
        for event in events(action).ok_or(())? {
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
        Ok(())
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds_system_keys_without_posting() {
        objc2::rc::autoreleasepool(|_| {
            for (action, key) in [("play", 16), ("pause", 16), ("next", 17), ("prev", 18)] {
                for (e, state) in events(action).unwrap().iter().zip([0xa00, 0xb00]) {
                    let event = NSEvent::eventWithCGEvent(e).unwrap();
                    assert_eq!(event.data1(), (key << 16) | state);
                }
            }
            assert!(events("unknown").is_none());
        })
    }
    #[test]
    #[ignore = "requires a running browser audio fixture"]
    fn browser_output() {
        let (session, preferred) = Recent::default().session().unwrap();
        assert!(preferred);
        assert_eq!(session.player, ID);
        assert_eq!(
            super::super::fallback(&std::sync::Mutex::default(), None)
                .unwrap()
                .unwrap()
                .player,
            ID
        );
        assert!(outputs().iter().any(|(_, s)| s.contains("Chromium")
            || s.contains("Headless")
            || s.to_ascii_lowercase().contains("chrome")));
    }
}
