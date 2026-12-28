//! Optional local media-control integration. Only consume the system-selected
//! session; never query tabs, resolve artwork URLs or write media data to disk.
use super::Track;
use base64::prelude::{BASE64_STANDARD, Engine};
use serde::Deserialize;
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

pub(super) const ID: &str = "now-playing";
const TOOL: &str = "/opt/homebrew/bin/media-control";
const MAX_IMAGE: usize = 2 * 1024 * 1024;
const MAX_JSON: u64 = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Cover(image::RgbaImage);
impl Cover {
    fn decode(encoded: &str) -> Option<Self> {
        if encoded.len() > MAX_IMAGE.div_ceil(3) * 4 {
            return None;
        }
        let bytes = BASE64_STANDARD.decode(encoded).ok()?;
        if bytes.len() > MAX_IMAGE {
            return None;
        }
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(80 * 1024 * 1024);
        reader.limits(limits);
        Some(Self(reader.decode().ok()?.thumbnail(102, 102).into_rgba8()))
    }
    pub(super) fn image(&self) -> slint::Image {
        let (w, h) = self.0.dimensions();
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
            self.0.as_raw(),
            w,
            h,
        ))
    }
}

#[derive(Deserialize)]
struct Capability {
    id: u32,
    enabled: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    process_identifier: u32,
    content_item_identifier: Option<String>,
    title: String,
    artist: Option<String>,
    playing: bool,
    supported_commands: Option<Vec<Capability>>,
    artwork_data: Option<String>,
    artwork_mime_type: Option<String>,
}
impl Session {
    fn track(self) -> Option<Track> {
        if self.process_identifier == 0 || self.title.trim().is_empty() {
            return None;
        }
        let can_play = control(&self, if self.playing { "pause" } else { "play" }).is_some();
        let can_prev = control(&self, "prev").is_some();
        let can_next = control(&self, "next").is_some();
        Some(Track {
            player: ID.into(),
            id: format!(
                "{}:{}",
                self.process_identifier,
                self.content_item_identifier.unwrap_or_default()
            ),
            title: self.title.trim().to_owned(),
            artist: self.artist.unwrap_or_default().trim().to_owned(),
            playing: self.playing,
            permission: false,
            can_play,
            can_next,
            can_prev,
            cover: self
                .artwork_data
                .as_deref()
                .and_then(Cover::decode)
                .map(Arc::new),
        })
    }
}

// Bound both the helper's lifetime and the amount read from its pipe. This
// worker must still be able to close when a player or helper stops responding.
fn invoke(arg: &str) -> Option<Vec<u8>> {
    let mut child = Command::new(TOOL)
        .arg(arg)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let result = stdout.take(MAX_JSON + 1).read_to_end(&mut buf);
        let _ = tx.send(result.ok().filter(|&n| n <= MAX_JSON as usize).map(|_| buf));
    });
    let end = Instant::now() + Duration::from_millis(1500);
    if let Ok(Some(data)) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success().then_some(data),
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(4)),
                _ => break,
            }
        }
    }
    // SAFETY: this unreaped child leads its own process group.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.wait();
    None
}
fn snapshot() -> Option<Session> {
    serde_json::from_slice(&invoke("get")?).ok()
}
pub(super) fn current() -> Option<Track> {
    let first = snapshot()?;
    // Artwork is often published just after the first metadata notification.
    if first.artwork_data.is_none() && first.artwork_mime_type.is_some() {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(latest) = snapshot() {
            return latest.track();
        }
    }
    first.track()
}
fn control(s: &Session, key: &str) -> Option<&'static str> {
    let has = |id| {
        s.supported_commands
            .as_ref()
            .is_none_or(|list| list.iter().any(|c| c.id == id && c.enabled))
    };
    match key {
        "play" if !s.playing && has(0) => Some("play"),
        "pause" if s.playing && has(1) => Some("pause"),
        "play" if !s.playing && has(2) => Some("toggle-play-pause"),
        "pause" if s.playing && has(2) => Some("toggle-play-pause"),
        "next" if has(4) => Some("next-track"),
        "prev" if has(5) => Some("previous-track"),
        _ => None,
    }
}
pub(super) fn send(key: &str, expected: &Track) -> Result<Option<Track>, ()> {
    let Some(s) = snapshot() else { return Ok(None) };
    let cmd = control(&s, key);
    let actual = s.track();
    if let Some(cmd) = cmd
        && actual
            .as_ref()
            .is_some_and(|t| t.same_item(expected) && t.playing == expected.playing)
    {
        invoke(cmd).ok_or(())?;
        std::thread::sleep(Duration::from_millis(120));
        return Ok(current());
    }
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Session {
        serde_json::from_str(r#"{"processIdentifier":1,"title":"Test","artist":"Artist","playing":true,"supportedCommands":[{"id":2,"enabled":true},{"id":4,"enabled":false}],"artworkData":"broken"}"#).unwrap()
    }
    #[test]
    fn respects_controls_and_keeps_text_without_cover() {
        let s = example();
        assert_eq!(control(&s, "pause"), Some("toggle-play-pause"));
        assert_eq!(control(&s, "next"), None);
        assert_eq!(control(&s, "play"), None);
        let t = s.track().unwrap();
        assert!(t.cover.is_none() && t.playing && t.can_play && !t.can_next && !t.can_prev);
        assert_eq!(t.artist, "Artist");
        assert!(Cover::decode(&"A".repeat(MAX_IMAGE * 2)).is_none());
    }
    #[test]
    #[ignore = "requires isolated Chromium Media Session fixture"]
    fn live_browser_metadata() {
        let t = super::super::player(&std::sync::Mutex::default(), None)
            .unwrap()
            .unwrap();
        assert_eq!(t.player, ID);
        let t = t.into_info();
        assert_eq!(t.title, "iGo Fixture");
        assert_eq!(t.artist, "Test Artist");
        assert!(t.playing && !t.system_control && t.active);
        assert!(t.cover.size().width > 0);
    }
    #[test]
    #[ignore = "requires paused Chromium Media Session fixture"]
    fn paused_browser_metadata() {
        let info = current().unwrap().into_info();
        assert_eq!(info.title, "iGo Fixture");
        assert!(!info.playing && info.active && info.cover.size().width > 0);
    }
    #[test]
    fn new_track_cannot_inherit_last_cover() {
        let t = example().track().unwrap();
        let mut other = t.clone();
        other.playing = false;
        assert!(t.same_item(&other));
        other.title = "Next".into();
        assert!(!t.same_item(&other));
        other.title = t.title.clone();
        other.id = "new pid".into();
        assert!(!t.same_item(&other));
    }
    #[test]
    #[ignore = "requires a current system session with artist and artwork"]
    fn live_metadata() {
        let t = current().unwrap();
        assert!(!t.title.is_empty() && !t.artist.is_empty());
        let c = t.cover.unwrap();
        assert!(c.0.width() > 0 && c.0.width() <= 102 && c.0.height() <= 102);
    }
}
