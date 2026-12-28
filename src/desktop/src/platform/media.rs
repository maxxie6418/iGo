//! Only the UI thread constructs Slint images. Each visible interval owns a
//! separate native subscription so old callbacks cannot update a reopened panel.
mod cover;
mod worker;

use crate::{App, MediaInfo};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use worker::{Gesture, Update, Worker};

#[derive(Default)]
pub struct Controller {
    worker: Option<Worker>,
    gesture: Gesture,
}

impl Controller {
    pub fn sync(&mut self, ui: &App, visible: bool) {
        if !visible {
            if self.worker.take().is_some() {
                self.gesture.cancel();
                ui.set_media(MediaInfo::default());
            }
            return;
        }
        if self.worker.is_some() {
            return;
        }
        let weak = ui.as_weak();
        let live = Arc::new(AtomicBool::new(true));
        let shown = Arc::new(AtomicU64::new(0));
        let current = live.clone();
        let rendered = shown.clone();
        self.worker = Some(Worker::start(live, shown, move |update| {
            let current = current.clone();
            let rendered = rendered.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if !current.load(Ordering::Acquire) {
                    return;
                }
                match update {
                    Update::Clear => {
                        rendered.store(0, Ordering::Release);
                        ui.set_media(MediaInfo::default());
                    }
                    Update::Display(generation, track, playback) => {
                        let cover = rendered.load(Ordering::Acquire) == generation;
                        let info = MediaInfo {
                            active: true,
                            needs_access: false,
                            system_control: false,
                            title: track.title.into(),
                            artist: track.artist.into(),
                            playing: playback.playing,
                            can_play: playback.main().is_some(),
                            can_prev: playback.previous,
                            can_next: playback.next,
                            cover: if cover {
                                ui.get_media().cover
                            } else {
                                Image::default()
                            },
                        };
                        rendered.store(generation, Ordering::Release);
                        ui.set_media(info);
                    }
                    Update::Artwork(generation, art) => {
                        if rendered.load(Ordering::Acquire) == generation {
                            let mut info = ui.get_media();
                            let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                                &art.rgba, art.width, art.height,
                            );
                            info.cover = Image::from_rgba8(pixels);
                            ui.set_media(info);
                        }
                    }
                    Update::Error => ui.invoke_command("media-error".into()),
                }
            });
        }));
    }

    pub fn command(&mut self, name: &str) {
        if let Some(worker) = &self.worker
            && let Some(action) = self
                .gesture
                .input(name, worker.shown.load(Ordering::Acquire))
        {
            worker.send(action);
        }
    }
}
