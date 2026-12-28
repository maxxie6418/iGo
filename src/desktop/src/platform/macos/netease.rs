//! NetEase Music exposes its transport through the standard macOS Controls
//! menu, even with the player window hidden. Never activate it or post keys.
use super::Track;
use core_foundation::{
    array::CFArray,
    base::{CFType, CFTypeID, CFTypeRef, TCFType},
    boolean::CFBoolean,
    string::{CFString, CFStringRef},
};

pub(super) const ID: &str = "com.netease.163music";

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, timeout: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        key: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementPerformAction(element: CFTypeRef, action: CFStringRef) -> i32;
}

fn attribute(element: &CFType, key: &str) -> Option<CFType> {
    let mut value = std::ptr::null();
    let key = CFString::new(key);
    // SAFETY: Elements are returned by AX or type-checked in children().
    // Copy transfers ownership of one Core Foundation object on success.
    unsafe {
        if element.type_of() != AXUIElementGetTypeID()
            || AXUIElementCopyAttributeValue(
                element.as_CFTypeRef(),
                key.as_concrete_TypeRef(),
                &mut value,
            ) != 0
            || value.is_null()
        {
            return None;
        }
        Some(CFType::wrap_under_create_rule(value))
    }
}

fn children(element: &CFType) -> Vec<CFType> {
    let Some(array) = attribute(element, "AXChildren").and_then(|a| a.downcast_into::<CFArray>())
    else {
        return Vec::new();
    };
    // SAFETY: AXChildren returns a CFArray of retained accessibility elements.
    array
        .iter()
        .map(|v| unsafe { CFType::wrap_under_get_rule(*v) })
        .collect()
}

fn title(element: &CFType) -> String {
    attribute(element, "AXTitle")
        .and_then(|s| s.downcast_into::<CFString>())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn transport(label: &str) -> Option<&'static str> {
    match label.trim() {
        "播放" | "Play" => Some("play"),
        "暂停" | "暫停" | "Pause" => Some("pause"),
        "上一个" | "上一個" | "上一首" | "Previous" | "Previous Track" => Some("prev"),
        "下一个" | "下一個" | "下一首" | "Next" | "Next Track" => Some("next"),
        _ => None,
    }
}

pub(super) fn session(pid: i32, action: Option<(&str, &Track)>) -> Result<Track, ()> {
    let mut track = Track {
        cover: None,
        player: ID.into(),
        id: pid.to_string(),
        title: "网易云音乐".into(),
        artist: String::new(),
        playing: false,
        permission: false,
        can_prev: false,
        can_next: false,
        can_play: false,
    };
    // SAFETY: Read-only trust check. Do not prompt on a timer or on launch.
    if !unsafe { AXIsProcessTrusted() } {
        track.permission = true;
        track.artist = "需辅助功能权限".into();
        return Ok(track);
    }
    // SAFETY: pid belongs to the running player. The Create result is owned.
    let app = unsafe {
        let raw = AXUIElementCreateApplication(pid);
        if raw.is_null() {
            return Err(());
        }
        AXUIElementSetMessagingTimeout(raw, 0.4);
        CFType::wrap_under_create_rule(raw)
    };
    let bar = attribute(&app, "AXMenuBar").ok_or(())?;
    let menu = children(&bar)
        .into_iter()
        .find(|el| matches!(title(el).as_str(), "控制" | "Controls" | "Control"))
        .ok_or(())?;
    let submenu = children(&menu).into_iter().next().ok_or(())?;
    let mut target = None;
    let mut found = false;
    for item in children(&submenu) {
        let Some(command) = transport(&title(&item)) else {
            continue;
        };
        let enabled = attribute(&item, "AXEnabled")
            .and_then(|v| v.downcast_into::<CFBoolean>())
            .is_some_and(bool::from);
        match command {
            "play" | "pause" => {
                found = true;
                track.playing = command == "pause";
                track.can_play = enabled;
            }
            "next" => track.can_next = enabled,
            "prev" => track.can_prev = enabled,
            _ => continue,
        }
        if enabled && action.is_some_and(|(name, _)| name == command) {
            target = Some(item);
        }
    }
    if !found {
        return Err(());
    }
    track.artist = if track.playing {
        "正在播放"
    } else {
        "已暂停"
    }
    .into();
    if let Some((command, expected)) = action {
        if *expected != track {
            return Ok(track);
        }
        let item = target.ok_or(())?;
        if transport(&title(&item)) != Some(command) {
            return Ok(track);
        }
        let press = CFString::new("AXPress");
        // SAFETY: Only a validated transport item of the same player process.
        if unsafe { AXUIElementPerformAction(item.as_CFTypeRef(), press.as_concrete_TypeRef()) }
            != 0
        {
            return Err(());
        }
    }
    Ok(track)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_player_transport_menu_items_are_accepted() {
        for (name, action) in [
            ("播放", "play"),
            ("暂停", "pause"),
            ("上一个", "prev"),
            ("下一个", "next"),
            ("暫停", "pause"),
            ("Previous Track", "prev"),
        ] {
            assert_eq!(transport(name), Some(action));
        }
        for name in ["随机播放", "循环播放", "上一个标签页", ""] {
            assert_eq!(transport(name), None);
        }
    }
    #[test]
    #[ignore = "Read the transport menu of a running NetEase Music instance without pressing any controls"]
    fn read_live_menu() {
        let pid = super::super::running(ID).expect("NetEase Music not running");
        let track = session(pid, None).unwrap();
        assert!(!track.permission && track.can_play && track.can_prev && track.can_next);
    }
}
