//! One worker exists only while the optional pane is expanded. Rapid selection
//! changes supersede pending work. All Slint property writes stay on the UI thread.
use super::State;
use crate::{
    App, Preview,
    files::Verified,
    platform::files::preview::{self, Content, Details},
};
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

struct Request {
    ticket: u64,
    item: Verified,
    query: String,
}

pub(super) struct Session {
    tx: Sender<Request>,
    current: Arc<AtomicU64>,
    shown: Option<Verified>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.current.fetch_add(1, Ordering::AcqRel);
        // Dropping the only sender wakes the worker. No UI-thread join.
    }
}

impl Session {
    fn start(ui: &App, roots: Vec<PathBuf>) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let current = Arc::<AtomicU64>::default();
        let token = current.clone();
        let weak = ui.as_weak();
        thread::Builder::new()
            .name("file-preview".into())
            .spawn(move || run(weak, &roots, token, rx))?;
        Ok(Self {
            tx,
            current,
            shown: None,
        })
    }

    fn target(&mut self, ui: &App, item: Verified) {
        if self.shown.as_ref() == Some(&item) {
            return;
        }
        let ticket = self.current.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let pane = ui.global::<Preview>();
        clear(&pane);
        let path = &item.hit.path;
        pane.set_item(path.to_string_lossy().as_ref().into());
        pane.set_stamp(item.identity.stamp().into());
        pane.set_name(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref()
                .into(),
        );
        pane.set_folder(item.hit.is_dir);
        pane.set_badge(super::file_search::badge(path).into());
        pane.set_message("正在读取…".into());
        self.shown = Some(item.clone());
        if self
            .tx
            .send(Request {
                ticket,
                item,
                query: ui.get_query().to_string(),
            })
            .is_err()
        {
            pane.set_message("预览已停止，请重新展开".into());
        }
    }
}

fn run(weak: slint::Weak<App>, roots: &[PathBuf], current: Arc<AtomicU64>, rx: Receiver<Request>) {
    let mut last = None;
    let mut revision = None;
    let mut failure = None;
    loop {
        let request = if let Some(request) = last.take() {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(newer) => {
                    revision = None;
                    newer
                }
                Err(RecvTimeoutError::Timeout) => request,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            revision = None;
            let Ok(request) = rx.recv() else { return };
            request
        };
        let request = if let Some(newer) = rx.try_iter().last() {
            revision = None;
            newer
        } else {
            request
        };
        let ticket = request.ticket;
        let cancelled = || ticket != current.load(Ordering::Acquire);
        if cancelled() {
            continue;
        }
        let hit = &request.item.hit;
        let result = preview::read(
            roots,
            &hit.path,
            hit.is_dir,
            request.item.identity,
            revision,
            cancelled,
        );
        if cancelled() {
            continue;
        }
        let outcome = match result {
            Ok(None) => {
                last = Some(request);
                continue;
            }
            Ok(Some(details)) => {
                failure = None;
                revision = Some(details.revision);
                Ok(details)
            }
            Err(reason) => {
                // An in-place write or a momentary lock may leave the very
                // same result selected. Recover without a refresh loop.
                revision = None;
                if failure.replace(ticket) == Some(ticket) {
                    last = Some(request);
                    continue;
                }
                Err(reason)
            }
        };
        let token = current.clone();
        let path = hit.path.clone();
        let stamp = request.item.identity.stamp();
        let query = request.query.clone();
        last = Some(request);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let pane = ui.global::<Preview>();
            if token.load(Ordering::Acquire) != ticket
                || !ui.window().is_visible()
                || !ui.get_file_mode()
                || !pane.get_enabled()
                || !pane.get_expanded()
                || ui.get_query() != query
                || !ui
                    .get_rows()
                    .row_data(ui.get_selected() as usize)
                    .is_some_and(|row| {
                        row.id == path.to_string_lossy().as_ref() && row.file_stamp == stamp
                    })
            {
                return;
            }
            clear(&pane);
            match outcome {
                Ok(details) => display(&pane, &path, details),
                Err(reason) => {
                    pane.set_message(reason.into());
                    ui.invoke_command("refresh".into());
                }
            }
        });
    }
}

fn clear(pane: &Preview) {
    pane.set_kind("".into());
    pane.set_size("".into());
    pane.set_location("".into());
    pane.set_dimensions("".into());
    pane.set_modified("".into());
    pane.set_message("".into());
    pane.set_picture(Image::default());
    pane.set_excerpt("".into());
}

fn display(pane: &Preview, path: &std::path::Path, details: Details) {
    pane.set_kind(details.kind.into());
    pane.set_size(details.size.into());
    pane.set_modified(details.modified.into());
    if let Some(parent) = path.parent() {
        pane.set_location(parent.to_string_lossy().as_ref().into());
    }
    match details.content {
        Content::Image(image) => {
            let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &image.rgba,
                image.width,
                image.height,
            );
            pane.set_picture(Image::from_rgba8(pixels));
            pane.set_dimensions(image.dimensions.into());
        }
        Content::Text(text) => pane.set_excerpt(text.into()),
        Content::Icon => (),
        Content::Message(reason) => pane.set_message(reason.into()),
    }
}

impl State {
    pub(super) fn close_preview(&mut self, ui: &App) -> bool {
        self.files.preview = None;
        let pane = ui.global::<Preview>();
        if !pane.get_expanded() {
            return false;
        }
        pane.set_expanded(false);
        clear(&pane);
        pane.set_item("".into());
        pane.set_stamp("".into());
        pane.set_name("".into());
        pane.set_folder(false);
        pane.set_badge("".into());
        true
    }

    pub(super) fn toggle_preview(&mut self, ui: &App) {
        if self.close_preview(ui)
            || !ui.get_file_mode()
            || !ui.window().is_visible()
            || !ui.global::<Preview>().get_enabled()
            || ui.get_selected() < 0
        {
            return;
        }
        match Session::start(ui, self.files.roots.clone()) {
            Ok(session) => {
                self.choosing_result = true;
                self.files.preview = Some(session);
                ui.global::<Preview>().set_expanded(true);
                self.sync_preview(ui);
            }
            Err(_) => self.toast(ui, "无法启动文件预览"),
        }
    }

    pub(super) fn sync_preview(&mut self, ui: &App) {
        let Some(item) = self.files.select(ui.get_selected()) else {
            self.close_preview(ui);
            return;
        };
        let pane = ui.global::<Preview>();
        let moved = self
            .files
            .preview
            .as_ref()
            .and_then(|session| session.shown.as_ref())
            .is_some_and(|prev| prev.hit.path != item.hit.path);
        if !pane.get_enabled() || moved {
            self.close_preview(ui);
        } else if let Some(session) = self.files.preview.as_mut() {
            session.target(ui, item);
        }
    }
}
