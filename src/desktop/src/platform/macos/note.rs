//! The Slint window owns placement and toolbar controls. Only the scrollable
//! document is native, retained across mode switches for selection and undo.
#[path = "note/document.rs"]
mod document;
#[path = "note/lines.rs"]
mod lines;
#[path = "note/view.rs"]
mod view;

use super::window;
use crate::App;
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSPasteboard, NSPasteboardTypeRTF, NSPasteboardTypeString, NSScrollView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use view::NoteView;

struct Pane {
    scroll: Retained<NSScrollView>,
    text: Retained<NoteView>,
    dark: Option<bool>,
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.text.setDelegate(None);
        self.scroll.removeFromSuperview();
    }
}

#[derive(Default)]
pub struct Editor(Option<Pane>);

impl Editor {
    pub fn is_composing(&self) -> bool {
        self.0.as_ref().is_some_and(|pane| pane.text.composing())
    }

    pub fn show(
        &mut self,
        ui: &App,
        host: &slint::Window,
        bounds: [f32; 4],
        dark: bool,
        initial: Option<&[u8]>,
        focus: bool,
    ) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("便签需要主线程")?;
        let win = window::host_window(host).ok_or("便签窗口未就绪")?;
        let parent = win.contentView().ok_or("便签窗口未就绪")?;
        let [x, y, width, height] = bounds.map(f64::from);
        let top = if parent.isFlipped() {
            y
        } else {
            parent.bounds().size.height - y - height
        };
        let rect = NSRect::new(
            NSPoint::new(x, top),
            NSSize::new(width.max(1.), height.max(1.)),
        );
        if self.0.is_none() {
            let initial = initial.ok_or("便签正文未载入")?;
            let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect);
            scroll.setDrawsBackground(false);
            scroll.setHasVerticalScroller(true);
            scroll.setHasHorizontalScroller(false);
            scroll.setAutohidesScrollers(true);
            let text = NoteView::create(ui, scroll.contentSize(), initial, mtm)?;
            scroll.setDocumentView(Some(&text));
            self.0 = Some(Pane {
                scroll,
                text,
                dark: None,
            });
        }
        let pane = self.0.as_mut().unwrap();
        if pane.scroll.window().as_deref() != Some(&*win) {
            pane.text.close_slash();
            parent.addSubview(&pane.scroll);
        }
        if pane.scroll.frame() != rect {
            pane.scroll.setFrame(rect);
            pane.text
                .setMinSize(NSSize::new(0., pane.scroll.contentSize().height));
        }
        pane.text.update_layout(ui.get_detached());
        if pane.dark != Some(dark) {
            // SAFETY: Both names are immutable framework constants.
            let name = unsafe {
                if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            pane.scroll
                .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
            pane.dark = Some(dark);
        }
        pane.scroll.setHidden(false);
        if focus && !pane.text.is_focused() {
            win.makeFirstResponder(Some(&pane.text));
        } else if !focus && !ui.get_detached() && ui.get_tool_focus() >= 0 && pane.text.is_focused()
        {
            win.makeFirstResponder(Some(&parent));
        }
        Ok(())
    }

    pub fn hide(&mut self, _ui: &App) {
        let Some(pane) = &self.0 else { return };
        if pane.scroll.isHidden() {
            return;
        }
        pane.text.close_slash();
        pane.text.cancel_marked();
        if pane.text.is_focused()
            && let Some(win) = pane.scroll.window()
            && let Some(parent) = win.contentView()
        {
            win.makeFirstResponder(Some(&parent));
        }
        pane.scroll.setHidden(true);
    }

    pub fn focus(&self) {
        if let Some(pane) = &self.0
            && let Some(win) = pane.scroll.window()
        {
            win.makeFirstResponder(Some(&pane.text));
        }
    }

    pub fn command(&mut self, _ui: &App, op: &str) -> Result<(), String> {
        let pane = self
            .0
            .as_ref()
            .filter(|p| !p.scroll.isHidden())
            .ok_or("便签尚未打开")?;
        if pane.text.composing() {
            return Err("请先完成输入法组字".into());
        }
        pane.text.close_slash();
        if let Some(win) = pane.scroll.window()
            && !pane.text.is_focused()
        {
            win.makeFirstResponder(Some(&pane.text));
        }
        if op == "copy" {
            if pane.text.string().length() == 0 {
                return Err("便签为空".into());
            }
            let data = document::encode(&pane.text.contents())?;
            let board = NSPasteboard::generalPasteboard();
            board.clearContents();
            // SAFETY: Immutable framework pasteboard types, with a native
            // string and matching RTF data. Only this explicit action writes.
            let ok = unsafe {
                board.setString_forType(&pane.text.string(), NSPasteboardTypeString)
                    && board.setData_forType(Some(&data), NSPasteboardTypeRTF)
            };
            if !ok {
                return Err("复制便签失败，请重试".into());
            }
        } else if !pane.text.format(op) {
            return Err("无法应用便签格式".into());
        }
        Ok(())
    }

    pub fn set_clocks(&self, values: Vec<(usize, String, String)>) {
        if let Some(pane) = &self.0 {
            pane.text.set_clocks(values);
        }
    }
    pub fn set_pin(&self, index: Option<usize>) {
        if let Some(pane) = &self.0 {
            pane.text.set_pin(index);
        }
    }
    pub fn paragraphs(&self) -> Option<(Vec<String>, usize)> {
        let view = &self.0.as_ref()?.text;
        if view.composing() {
            return None;
        }
        let s = view.string().to_string();
        let pos = view.selectedRange().location;
        Some((
            s.split('\n').map(str::to_owned).collect(),
            s.encode_utf16().take(pos).filter(|&c| c == 10).count(),
        ))
    }
    pub fn go_to(&self, index: usize) {
        if let Some(p) = self.0.as_ref() {
            let s = p.text.string().to_string();
            let pos = s
                .split('\n')
                .take(index)
                .map(|s| s.encode_utf16().count() + 1)
                .sum::<usize>()
                .min(s.encode_utf16().count());
            let range = objc2_foundation::NSRange::new(pos, 0);
            p.text.setSelectedRange(range);
            p.text.scrollRangeToVisible(range);
        }
    }
    pub fn append(&mut self, text: &str) -> Result<(), String> {
        let v = &self.0.as_ref().ok_or("便签尚未打开")?.text;
        if v.composing() {
            return Err("请先完成输入法组字".into());
        }
        let old = v.string();
        let value = if old.length() == 0 || old.to_string().ends_with('\n') {
            text.to_owned()
        } else {
            format!("\n{text}")
        };
        v.setSelectedRange(objc2_foundation::NSRange::new(old.length(), 0));
        if !v.insert(&document::Face::typing(&v.typingAttributes()).string(&value)) {
            return Err("无法追加便签".into());
        }
        Ok(())
    }
    pub fn make_task(&self, index: usize) {
        self.go_to(index);
        if let Some(p) = self.0.as_ref() {
            let _ = p
                .text
                .insert(&document::Face::typing(&p.text.typingAttributes()).string("☐ "));
        }
    }

    pub fn snapshot(&self) -> Result<Vec<u8>, String> {
        let pane = self.0.as_ref().ok_or("便签尚未打开")?;
        pane.text.snapshot()
    }

    pub fn length(&self) -> usize {
        self.0.as_ref().map_or(0, |p| p.text.length())
    }

    pub fn active(&self) -> i32 {
        self.0.as_ref().map_or(0, |p| p.text.active())
    }

    #[cfg(test)]
    #[allow(dead_code)] // Exercised by the separate desktop test executable.
    pub fn test_insert(&mut self, text: &str) {
        let pane = self.0.as_ref().expect("note visible");
        let view = &pane.text;
        assert!(view.insert(&document::Face::typing(&view.typingAttributes()).string(text)));
    }
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn test_capture(&self, check_clock: bool) {
        let pane = self.0.as_ref().unwrap();
        if check_clock {
            // The native desktop fixture runs on AppKit's main thread.
            lines::check_editing();
        }
        let dir = std::env::var_os("IGO_MAC_SNAPSHOTS");
        if check_clock || dir.is_some() {
            use objc2_app_kit::NSBitmapImageFileType;
            use objc2_foundation::NSDictionary;
            let bounds = pane.scroll.bounds();
            let selection = pane.text.selectedRange();
            let bitmap = pane
                .scroll
                .bitmapImageRepForCachingDisplayInRect(bounds)
                .expect("cache note");
            pane.scroll
                .cacheDisplayInRect_toBitmapImageRep(bounds, &bitmap);
            // SAFETY: An empty PNG properties dictionary requests defaults.
            let png = unsafe {
                bitmap.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            }
            .expect("encode note");
            if check_clock {
                let frame = image::load_from_memory(&png.to_vec()).unwrap().to_rgba8();
                assert_eq!(pane.text.selectedRange(), selection);
                let gutter = (frame.width() as f64 * (1. - 112. / bounds.size.width)) as u32;
                let ink = frame
                    .enumerate_pixels()
                    .filter(|(x, _, color)| *x > gutter && color[3] > 64)
                    .count();
                assert!(ink > 1000, "missing reminder chip");
                assert!(pane.text.textContainerOrigin().x < 20.);
                if pane.text.test_pin_range() {
                    // Require a continuous stroke in the text, away from the
                    // reminder. The fixture grows the paragraph after pinning.
                    let scale = frame.width() as f64 / bounds.size.width;
                    let line = frame.rows().any(|row| {
                        let mut run = 0;
                        row.take(gutter as usize).any(|pixel| {
                            let [r, g, b, a] = pixel.0;
                            if a > 64 && r > 145 && r.saturating_sub(g.max(b)) > 48 {
                                run += 1;
                            } else {
                                run = 0;
                            }
                            f64::from(run) >= 12. * scale
                        })
                    });
                    assert!(line, "missing pinned paragraph underline");
                }
            }
            if let Some(dir) = dir {
                std::fs::write(
                    std::path::Path::new(&dir).join(if check_clock {
                        "native-note.png"
                    } else {
                        "launcher-note.png"
                    }),
                    png.to_vec(),
                )
                .unwrap();
            }
        }
    }
}
