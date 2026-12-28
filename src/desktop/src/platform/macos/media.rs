//! Only monitor after opt-in, only while the panel is visible.
#[path = "netease.rs"]
mod netease;
#[path = "now_playing.rs"]
mod now_playing;
#[path = "system_media.rs"]
mod system_media;
use crate::{App, MediaInfo};
use slint::ComponentHandle;
use std::{
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct Track {
    #[serde(skip)]
    cover: Option<Arc<now_playing::Cover>>,
    player: String,
    id: String,
    title: String,
    artist: String,
    playing: bool,
    #[serde(default)]
    permission: bool,
    #[serde(default = "available")]
    can_play: bool,
    #[serde(default = "available")]
    can_prev: bool,
    #[serde(default = "available")]
    can_next: bool,
}

impl Track {
    fn into_info(self) -> MediaInfo {
        MediaInfo {
            active: true,
            system_control: self.player == system_media::ID,
            title: self.title.into(),
            artist: self.artist.into(),
            playing: self.playing,
            can_play: self.can_play,
            can_next: self.can_next,
            can_prev: self.can_prev,
            needs_access: self.permission,
            cover: self.cover.as_ref().map(|c| c.image()).unwrap_or_default(),
        }
    }

    fn same_item(&self, other: &Self) -> bool {
        self.player == other.player
            && self.id == other.id
            && self.title == other.title
            && self.artist == other.artist
    }
}
#[derive(Default)]
pub struct Controller {
    worker: Option<Worker>,
    recent: Arc<Mutex<system_media::Recent>>,
    armed: Option<(String, Track)>,
}
struct Worker {
    active: Arc<AtomicBool>,
    shown: Arc<Mutex<Option<Track>>>,
    actions: Sender<(String, Track)>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn available() -> bool {
    true
}

fn running(id: &str) -> Option<i32> {
    objc2::rc::autoreleasepool(|_| {
        let name = objc2_foundation::NSString::from_str(id);
        let apps =
            objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(&name);
        (!apps.is_empty()).then(|| apps.objectAtIndex(0).processIdentifier())
    })
}

fn player(
    recent: &Mutex<system_media::Recent>,
    action: Option<(&str, &Track)>,
) -> Result<Option<Track>, ()> {
    if let Some((key, t)) = action {
        if t.player == now_playing::ID {
            return now_playing::send(key, t);
        }
    } else if let Some(t) = now_playing::current() {
        return Ok(Some(t));
    }
    fallback(recent, action)
}
fn fallback(
    recent: &Mutex<system_media::Recent>,
    action: Option<(&str, &Track)>,
) -> Result<Option<Track>, ()> {
    let netease = running(netease::ID);
    // Never reroute a queued click to whichever player became active later.
    if let Some((key, target)) = action {
        if target.player == system_media::ID {
            let current = player(recent, None)?;
            if current.as_ref() == Some(target) && !target.permission {
                system_media::send(key)?;
            }
            return Ok(current);
        }
        if target.player == netease::ID {
            let Some(pid) = netease.filter(|p| p.to_string() == target.id) else {
                return Ok(None);
            };
            netease::session(pid, action)?;
            std::thread::sleep(Duration::from_millis(120));
            return player(recent, None);
        }
        return scripted(action);
    }
    let system = recent.lock().unwrap().session();
    if let Some((t, true)) = system {
        return Ok(Some(t));
    }
    let music = scripted(None);
    if music
        .as_ref()
        .is_ok_and(|m| m.as_ref().is_some_and(|t| t.playing))
    {
        return music;
    }
    let native = netease.map(|pid| netease::session(pid, None));
    if let Some(Ok(t)) = &native {
        if t.playing {
            return Ok(Some(t.clone()));
        }
    }
    if let Some((t, _)) = system {
        return Ok(Some(t));
    }
    let Some(native) = native else { return music };
    match (music, native) {
        (Ok(Some(t)), other) if !other.as_ref().is_ok_and(|v| v.playing) => Ok(Some(t)),
        (_, v) => v.map(Some),
    }
}

fn scripted(action: Option<(&str, &Track)>) -> Result<Option<Track>, ()> {
    if running("com.apple.Music").is_none() && running("com.spotify.client").is_none() {
        return Ok(None);
    }
    let mut script = Command::new("/usr/bin/osascript");
    script.args(["-l", "JavaScript", "-e", include_str!("player.js"), "--"]);
    if let Some((action, track)) = action {
        script.args([action, &track.player, &track.id]);
    }
    let output = script.output().map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| ())
}

impl Controller {
    pub fn sync(&mut self, ui: &App, visible: bool) {
        if !visible {
            self.armed = None;
            if self.worker.take().is_some() {
                ui.set_media(MediaInfo::default());
            }
            return;
        }
        if self.worker.is_some() {
            return;
        }
        let (actions, rx) = mpsc::channel::<(String, Track)>();
        let active = Arc::new(AtomicBool::new(true));
        let shown = Arc::new(Mutex::new(None));
        self.worker = Some(Worker {
            active: active.clone(),
            shown: shown.clone(),
            actions,
        });
        let weak = ui.as_weak();
        let recent = self.recent.clone();
        std::thread::spawn(move || {
            let mut action = None;
            let mut previous: Result<Option<Track>, ()> = Ok(None);
            while active.load(Ordering::Acquire) {
                let mut result = player(
                    &recent,
                    action
                        .as_ref()
                        .map(|(s, t): &(String, Track)| (s.as_str(), t)),
                );
                if let (Ok(Some(t)), Ok(Some(old))) = (&mut result, &previous)
                    && t.same_item(old)
                    && t.cover.is_none()
                {
                    t.cover = old.cover.clone();
                }
                if result != previous {
                    previous = result.clone();
                    let active = active.clone();
                    let shown = shown.clone();
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        if !active.load(Ordering::Acquire) {
                            return;
                        }
                        if result.is_err() {
                            ui.invoke_command("media-error".into());
                        }
                        let track = result.unwrap_or(None);
                        *shown.lock().unwrap() = track.clone();
                        ui.set_media(track.map_or_else(MediaInfo::default, Track::into_info));
                    });
                }
                let delay = if previous.is_err() {
                    15
                } else if matches!(&previous,Ok(Some(t)) if t.player==now_playing::ID) {
                    1
                } else {
                    3
                };
                action = match rx.recv_timeout(Duration::from_secs(delay)) {
                    Ok(a) => Some(a),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
            }
        });
    }

    pub fn command(&mut self, name: &str) {
        let Some(worker) = &self.worker else { return };
        let Some(track) = worker.shown.lock().unwrap().clone() else {
            self.armed = None;
            return;
        };
        if track.permission {
            if name == "media-access" {
                let _ = Command::new("/usr/bin/open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility").status();
            }
            self.armed = None;
            return;
        }
        if let Some(action) = name.strip_prefix("media-down-") {
            self.armed = Some((action.into(), track));
        } else if let Some(action) = name.strip_prefix("media-") {
            if let Some(button) = action.strip_prefix("cancel-") {
                if self.armed.as_ref().is_some_and(|(s, _)| {
                    button == s || (button == "main" && matches!(s.as_str(), "play" | "pause"))
                }) {
                    self.armed = None;
                }
            } else if self.armed.take() == Some((action.to_owned(), track.clone())) {
                let _ = worker.actions.send((action.to_owned(), track));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_actions_never_control_a_different_track() {
        let (actions, rx) = mpsc::channel();
        let track = Track {
            cover: None,
            player: "sample".into(),
            id: "a".into(),
            title: "曲目".into(),
            artist: String::new(),
            playing: true,
            permission: false,
            can_play: true,
            can_prev: true,
            can_next: true,
        };
        let shown = Arc::new(Mutex::new(Some(track.clone())));
        let mut controller = Controller {
            worker: Some(Worker {
                actions,
                shown: shown.clone(),
                active: Arc::new(AtomicBool::new(true)),
            }),
            ..Default::default()
        };
        controller.command("media-down-pause");
        shown.lock().unwrap().as_mut().unwrap().id = "b".into();
        controller.command("media-pause");
        assert!(rx.try_recv().is_err());
        controller.command("media-down-next");
        controller.command("media-cancel-next");
        controller.command("media-next");
        assert!(rx.try_recv().is_err());
        controller.command("media-down-play");
        controller.command("media-cancel");
        controller.command("media-play");
        assert!(rx.try_recv().is_err());
        controller.command("media-down-pause");
        controller.command("media-pause");
        let (name, current) = rx.try_recv().unwrap();
        assert_eq!((name.as_str(), current.id.as_str()), ("pause", "b"));
    }
}
