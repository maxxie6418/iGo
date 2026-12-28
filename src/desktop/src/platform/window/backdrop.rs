//! Desktop Acrylic covers the entire HWND, even outside its window region.
//! HostBackdropBrush can be clipped. A composition target on the Slint HWND
//! would cover Skia's software (GDI) output, so put it immediately underneath.
use super::{
    glass::{Frame, Scene},
    saturation::Brushes,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    ptr::null_mut,
    rc::Rc,
};
use windows::{
    System::{DispatcherQueue, DispatcherQueueController},
    UI::Composition::{Compositor, Desktop::DesktopWindowTarget},
    Win32::System::WinRT::{
        Composition::ICompositorDesktopInterop, CreateDispatcherQueueController, DQTAT_COM_STA,
        DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    },
    core::{Error, Interface, Result},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Dwm::*,
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

thread_local! {
    // Winit pumps dispatcher work on this thread. Share the queue with reminders.
    static COMPOSITION: OnceCell<(Compositor, Option<DispatcherQueueController>)> = const { OnceCell::new() };
    static LAYERS: RefCell<HashMap<HWND, Rc<Layer>>> = RefCell::default();
}

fn compositor() -> Result<Compositor> {
    COMPOSITION.with(|state| {
        if let Some((comp, _)) = state.get() {
            return Ok(comp.clone());
        }
        let controller = if DispatcherQueue::GetForCurrentThread().is_ok() {
            None
        } else {
            // SAFETY: attach only to this existing UI thread, with its STA.
            Some(unsafe {
                CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_STA,
                })?
            })
        };
        let comp = Compositor::new()?;
        let _ = state.set((comp.clone(), controller));
        Ok(comp)
    })
}

struct Layer {
    hwnd: HWND,
    target: Option<DesktopWindowTarget>,
    brushes: Brushes,
    scene: RefCell<Option<Scene>>,
    pad: Cell<i32>,
}

impl Drop for Layer {
    fn drop(&mut self) {
        drop(self.target.take());
        // SAFETY: this hidden or visible tool window belongs to the UI thread.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

impl Layer {
    fn new() -> Result<Self> {
        let comp = compositor()?;
        let interop: ICompositorDesktopInterop = comp.cast()?;
        let brushes = Brushes::new(&comp)?;
        // SAFETY: system class, no callbacks or borrowed user data. Never
        // activate, take keyboard focus, or add a taskbar / Alt+Tab entry.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                w!("STATIC"),
                null_mut(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            if hwnd.is_null() {
                return Err(Error::from_thread());
            }
            let mut layer = Self {
                hwnd,
                target: None,
                brushes,
                scene: RefCell::new(None),
                pad: Cell::new(0),
            };
            let value = 1i32;
            windows::core::HRESULT(DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH as u32,
                (&value as *const i32).cast(),
                size_of_val(&value) as u32,
            ))
            .ok()?;
            let target =
                interop.CreateDesktopWindowTarget(windows::Win32::Foundation::HWND(hwnd), false)?;
            layer.target = Some(target);
            Ok(layer)
        }
    }

    fn render(&self, panel: HWND, frame: Frame) -> Result<()> {
        let mut scene = self.scene.borrow_mut();
        if let Some(current) = scene.as_mut()
            && current.fit(frame)?
        {
            return Ok(());
        }
        let target = self.target.as_ref().expect("live composition target");
        *scene = Some(Scene::draw(&compositor()?, &self.brushes, target, frame)?);
        drop(scene);
        self.pad.set(frame.pad());
        self.position(panel);
        Ok(())
    }

    fn position(&self, panel: HWND) {
        let mut rect = RECT::default();
        // SAFETY: the subclass is attached only while the peer is alive.
        unsafe {
            let pad = self.pad.get();
            if pad == 0
                || IsWindowVisible(panel) == 0
                || IsIconic(panel) != 0
                || GetWindowRect(panel, &mut rect) == 0
            {
                ShowWindow(self.hwnd, SW_HIDE);
                return;
            }
            // Activation and region updates also send WM_WINDOWPOSCHANGED.
            // Keep the current surface if only the foreground was refreshed.
            let mut last = RECT::default();
            if IsWindowVisible(self.hwnd) != 0
                && GetWindow(panel, GW_HWNDNEXT) == self.hwnd
                && GetWindowRect(self.hwnd, &mut last) != 0
                && (last.left, last.top, last.right, last.bottom)
                    == (
                        rect.left - pad,
                        rect.top - pad,
                        rect.right + pad,
                        rect.bottom + pad,
                    )
            {
                return;
            }
            SetWindowPos(
                self.hwnd,
                panel,
                rect.left - pad,
                rect.top - pad,
                rect.right - rect.left + 2 * pad,
                rect.bottom - rect.top + 2 * pad,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
            );
        }
    }
}

fn layer(panel: HWND) -> Option<Rc<Layer>> {
    // Never borrow the map across a synchronous window message.
    LAYERS.with_borrow(|layers| layers.get(&panel).cloned())
}

unsafe extern "system" fn follow(
    panel: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    match msg {
        WM_WINDOWPOSCHANGED => {
            if let Some(layer) = layer(panel) {
                layer.position(panel);
            }
        }
        WM_NCDESTROY => remove(panel),
        _ => {}
    }
    unsafe { DefSubclassProc(panel, msg, wp, lp) }
}

pub(super) fn attach(panel: HWND, frame: Frame) -> Result<()> {
    if let Some(current) = layer(panel) {
        return current.render(panel, frame);
    }
    let new = Rc::new(Layer::new()?);
    // SAFETY: both windows are owned by the current thread. No raw state
    // pointers survive removal or HWND reuse.
    if unsafe { SetWindowSubclass(panel, Some(follow), 1, 0) } == 0 {
        return Err(Error::from_thread());
    }
    LAYERS.with_borrow_mut(|layers| layers.insert(panel, new.clone()));
    new.render(panel, frame)
}

pub(super) fn remove(panel: HWND) {
    if let Some(layer) = LAYERS.with_borrow_mut(|layers| layers.remove(&panel)) {
        unsafe { RemoveWindowSubclass(panel, Some(follow), 1) };
        drop(layer);
    }
}
