//! Only monitor after opt-in, only while the panel is visible. Use public
//! automation interfaces of running players, never private MediaRemote APIs.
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
    player: String,
    id: String,
    title: String,
    artist: String,
    playing: bool,
}

#[derive(Default)]
pub struct Controller {
    worker: Option<Worker>,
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

fn player(action: Option<(&str, &Track)>) -> Result<Option<Track>, ()> {
    // Do not create a script process at all when there is no eligible player.
    let running = objc2::rc::autoreleasepool(|_| {
        ["com.apple.Music", "com.spotify.client"].iter().any(|id| {
            let name = objc2_foundation::NSString::from_str(id);
            !objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(&name)
                .is_empty()
        })
    });
    if !running {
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
        std::thread::spawn(move || {
            let mut action = None;
            let mut previous = Ok(None);
            while active.load(Ordering::Acquire) {
                let result = player(
                    action
                        .as_ref()
                        .map(|(s, t): &(String, Track)| (s.as_str(), t)),
                );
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
                        ui.set_media(track.map_or_else(MediaInfo::default, |t| MediaInfo {
                            active: true,
                            title: t.title.into(),
                            artist: t.artist.into(),
                            playing: t.playing,
                            can_play: true,
                            can_next: true,
                            can_prev: true,
                            ..Default::default()
                        }));
                    });
                }
                let delay = if previous.is_err() { 15 } else { 3 };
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
            player: "sample".into(),
            id: "a".into(),
            title: "曲目".into(),
            artist: String::new(),
            playing: true,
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
