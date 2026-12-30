//! Keep only the current Slint viewport and a small LRU of decoded pixels.
use crate::{App, Entry, platform::apps};
use igo_core::{AppEntry, Catalog};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer};
use std::{
    cell::{OnceCell, RefCell},
    collections::VecDeque,
    ops::Range,
    sync::{Arc, Condvar, Mutex},
    thread,
};

// At 200% DPI 64 × 70 × 70 RGBA pixels take at most 1.2 MiB.
const CACHE_ENTRIES: usize = 64;
const MAX_SCALE: f32 = 4.;
type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[derive(PartialEq)]
struct View {
    rows: ModelRc<Entry>,
    range: Range<usize>,
    size: u32,
}

impl View {
    // Rows are retained by VecModel even after their UI delegates are recycled.
    fn release(&self, keep: Range<usize>) {
        for index in self.range.clone() {
            if !keep.contains(&index)
                && let Some(mut row) = self.rows.row_data(index)
                && row.icon.size().width != 0
            {
                row.icon = Image::default();
                self.rows.set_row_data(index, row);
            }
        }
    }
}

struct Request {
    app: AppEntry,
    size: u32,
    // The same app can appear in both recents and favorites.
    indices: Vec<usize>,
}

impl Request {
    fn apply(self, rows: &ModelRc<Entry>, pixels: Pixels) {
        let icon = Image::from_rgba8(pixels);
        for index in self.indices {
            if let Some(mut row) = rows.row_data(index)
                && row.id.as_str() == self.app.id
                && !row.missing
            {
                row.icon = icon.clone();
                rows.set_row_data(index, row);
            }
        }
    }
}

struct Cached {
    id: String,
    size: u32,
    pixels: Option<Pixels>,
}

#[derive(Default)]
struct Queue {
    generation: u64,
    pending: VecDeque<Request>,
    cache: VecDeque<Cached>,
    stopped: bool,
}

impl Queue {
    fn replace(&mut self, pending: VecDeque<Request>) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = pending;
    }

    fn take_cached(&mut self, request: &Request) -> Option<Cached> {
        let pos = self
            .cache
            .iter()
            .position(|item| item.id == request.app.id && item.size == request.size)?;
        self.cache.remove(pos)
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

pub(super) struct Icons {
    ui: slint::Weak<App>,
    shared: Arc<Shared>,
    view: RefCell<Option<View>>,
    worker: OnceCell<thread::JoinHandle<()>>,
}

impl Icons {
    pub fn new(ui: &App) -> Self {
        // 独立于应用目录和视口缓存。系统关联查询不阻塞首帧或首次输入。
        let weak = ui.as_weak();
        let _ = thread::Builder::new()
            .name("igo-browser-icon".into())
            .spawn(move || {
                const SIDE: u32 = 96;
                if let Some(bytes) = apps::browser_icon(SIDE)
                    && bytes.len() == (SIDE * SIDE * 4) as usize
                {
                    let pixels = Pixels::clone_from_slice(&bytes, SIDE, SIDE);
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.set_browser_icon(Image::from_rgba8(pixels));
                    });
                }
            });
        Self {
            ui: ui.as_weak(),
            shared: Arc::default(),
            view: RefCell::default(),
            worker: OnceCell::new(),
        }
    }

    pub fn update(&self, ui: &App, catalog: &Catalog, enabled: bool) {
        if !enabled || ui.get_settings() {
            self.clear();
            return;
        }
        let rows = ui.get_rows();
        let first = ui.get_result_first() as usize;
        let tile = ui.get_home() || ui.get_app_grid();
        let scale = ui.window().scale_factor().clamp(0.5, MAX_SCALE);
        let view = View {
            range: first..first + ui.get_result_count() as usize,
            size: ((if tile { 35. } else { 31. }) * scale).round() as u32,
            rows,
        };
        if self.view.borrow().as_ref() == Some(&view) {
            return;
        }
        let mut pending = VecDeque::<Request>::new();
        for index in view.range.clone() {
            let Some(row) = view.rows.row_data(index) else {
                continue;
            };
            if row.id.is_empty() || row.missing || row.icon.size().width == view.size {
                continue;
            }
            let Some(app) = catalog.get(row.id.as_str()) else {
                continue;
            };
            if let Some(request) = pending.iter_mut().find(|r| r.app.id == app.id) {
                request.indices.push(index);
            } else {
                pending.push_back(Request {
                    app: app.clone(),
                    size: view.size,
                    indices: vec![index],
                });
            }
        }
        if !pending.is_empty() && self.worker.get().is_none() {
            let shared = self.shared.clone();
            let weak = self.ui.clone();
            let Ok(worker) = thread::Builder::new()
                .name("igo-icons".into())
                .spawn(move || run(shared, weak))
            else {
                // Keep the built-in fallback. A later update may retry.
                self.clear();
                return;
            };
            let _ = self.worker.set(worker);
        }
        // Restore cache hits in this UI turn, before the new model first paints.
        let mut hits = Vec::new();
        {
            let mut queue = self.shared.queue.lock().unwrap();
            let mut misses = VecDeque::new();
            for request in pending {
                if let Some(cached) = queue.take_cached(&request) {
                    if let Some(pixels) = cached.pixels.clone() {
                        hits.push((request, pixels));
                    }
                    queue.cache.push_front(cached);
                } else {
                    misses.push_back(request);
                }
            }
            queue.replace(misses);
            if !queue.pending.is_empty() {
                self.shared.ready.notify_one();
            }
        }
        let previous = self.view.take();
        if let Some(old) = previous
            && old.rows == view.rows
        {
            old.release(if old.size == view.size {
                view.range.clone()
            } else {
                0..0
            });
        }
        for (request, pixels) in hits {
            request.apply(&view.rows, pixels);
        }
        self.view.replace(Some(view));
    }

    pub fn clear(&self) {
        {
            let mut queue = self.shared.queue.lock().unwrap();
            queue.replace(VecDeque::new());
            queue.cache.clear();
        }
        if let Some(old) = self.view.take() {
            old.release(0..0);
        }
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        let mut queue = self.shared.queue.lock().unwrap();
        queue.replace(VecDeque::new());
        queue.stopped = true;
        self.shared.ready.notify_one();
        // Never block UI shutdown on an in-progress Shell call. The detached
        // worker observes stopped before publishing or starting another icon.
    }
}

fn run(shared: Arc<Shared>, weak: slint::Weak<App>) {
    loop {
        let (generation, request) = {
            let queue = shared.queue.lock().unwrap();
            let mut queue = shared
                .ready
                .wait_while(queue, |q| !q.stopped && q.pending.is_empty())
                .unwrap();
            if queue.stopped {
                return;
            }
            let Some(request) = queue.pending.pop_front() else {
                continue;
            };
            (queue.generation, request)
        };
        // No locks across Shell extraction, Slint scheduling, or model writes.
        let item = Cached {
            id: request.app.id.clone(),
            size: request.size,
            pixels: decode(&request.app, request.size),
        };
        let pixels = item.pixels.clone();
        {
            let mut queue = shared.queue.lock().unwrap();
            if queue.stopped {
                return;
            }
            if queue.generation != generation {
                continue;
            }
            queue.cache.push_front(item);
            queue.cache.truncate(CACHE_ENTRIES);
        }
        let Some(pixels) = pixels else { continue };
        let state = shared.clone();
        if weak
            .upgrade_in_event_loop(move |ui| {
                if state.queue.lock().unwrap().generation != generation || ui.get_settings() {
                    return;
                }
                request.apply(&ui.get_rows(), pixels);
            })
            .is_err()
        {
            return;
        }
    }
}

fn decode(app: &AppEntry, size: u32) -> Option<Pixels> {
    let bytes = apps::icon(app, size)?;
    if bytes.len() != (size * size * 4) as usize {
        return None;
    }
    Some(Pixels::clone_from_slice(&bytes, size, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_the_view_discards_queued_work_and_invalidates_callbacks() {
        let mut queue = Queue::default();
        let request = Request {
            app: AppEntry {
                kind: igo_core::AppKind::Shortcut,
                id: "demo".into(),
                name: "Demo".into(),
                source: String::new(),
            },
            size: 35,
            indices: vec![0, 6],
        };
        queue.cache.push_front(Cached {
            id: request.app.id.clone(),
            size: 31,
            pixels: None,
        });
        assert!(queue.take_cached(&request).is_none());
        queue.replace(VecDeque::from([request]));
        let old = queue.generation;
        queue.replace(VecDeque::new());
        assert!(queue.pending.is_empty());
        assert_ne!(queue.generation, old);
    }
}
