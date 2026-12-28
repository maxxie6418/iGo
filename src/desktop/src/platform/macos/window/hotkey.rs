//! Carbon registers only the selected shortcut. No event tap or input monitoring.
use crate::App;
use slint::ComponentHandle;
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::null_mut,
};

const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;
const SPACE: u32 = 0x31;
const K: u32 = 0x28;
const SHORTCUTS: [(&str, u32, u32); 4] = [
    ("Ctrl+Shift+Space", CONTROL | SHIFT, SPACE),
    ("Option+Space", OPTION, SPACE),
    ("Ctrl+Option+Space", CONTROL | OPTION, SPACE),
    ("Ctrl+Option+K", CONTROL | OPTION, K),
];

pub fn shortcut_names() -> [&'static str; SHORTCUTS.len()] {
    SHORTCUTS.map(|s| s.0)
}

type Handle = *mut c_void;

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[repr(C)]
#[derive(Default, PartialEq)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

const SIGNATURE: u32 = u32::from_be_bytes(*b"iSpD");
const PRESSED: EventTypeSpec = EventTypeSpec {
    class: u32::from_be_bytes(*b"keyb"),
    kind: 5,
};
const NOT_HANDLED: i32 = -9874;

// HIToolbox/CarbonEvents{,Core}.h. ByteCount and ItemCount are pointer-sized.
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> Handle;
    fn InstallEventHandler(
        target: Handle,
        callback: unsafe extern "C" fn(Handle, Handle, Handle) -> i32,
        count: usize,
        events: *const EventTypeSpec,
        context: Handle,
        handler: *mut Handle,
    ) -> i32;
    fn RemoveEventHandler(handler: Handle) -> i32;
    fn GetEventParameter(
        event: Handle,
        name: u32,
        requested: u32,
        actual: *mut u32,
        capacity: usize,
        size: *mut usize,
        data: *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: Handle,
        options: u32,
        registration: *mut Handle,
    ) -> i32;
    fn UnregisterEventHotKey(registration: Handle) -> i32;
}

// The application event target and the Slint component live on the same
// main thread. Keep borrowed Rust pointers out of native callbacks.
thread_local! {
    static TARGET: RefCell<Option<slint::Weak<App>>> = const { RefCell::new(None) };
    static ACTIVE: Cell<u32> = const { Cell::new(0) };
}

unsafe extern "C" fn on_press(_: Handle, event: Handle, _: Handle) -> i32 {
    let mut id = EventHotKeyId::default();
    // SAFETY: Carbon lends the press event for this call. The buffer matches
    // the requested type and the installed event kind.
    let status = unsafe {
        GetEventParameter(
            event,
            u32::from_be_bytes(*b"----"),
            u32::from_be_bytes(*b"hkid"),
            null_mut(),
            size_of::<EventHotKeyId>(),
            null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != 0 || id.signature != SIGNATURE || id.id == 0 || ACTIVE.get() != id.id {
        return NOT_HANDLED;
    }
    let Ok(Some(weak)) = TARGET.try_with(|slot| slot.borrow().clone()) else {
        return NOT_HANDLED;
    };
    let _ = weak.upgrade_in_event_loop(move |ui| {
        // A previously queued event can outlive a settings change.
        if ACTIVE.get() == id.id {
            ui.invoke_command("toggle".into());
        }
    });
    0
}

pub(super) struct Shortcuts {
    target: Handle,
    handler: Handle,
    registration: Cell<Handle>,
}

impl Shortcuts {
    pub fn install(ui: &App) -> Result<Self, String> {
        let _mtm = super::main_thread();
        let mut handler = null_mut();
        // SAFETY: register on the main thread. Carbon copies the event spec
        // and returns an opaque handle owned until Drop.
        let target = unsafe { GetApplicationEventTarget() };
        if target.is_null()
            || unsafe {
                InstallEventHandler(target, on_press, 1, &PRESSED, null_mut(), &mut handler)
            } != 0
        {
            return Err("无法初始化 iGo 快捷键".into());
        }
        TARGET.set(Some(ui.as_weak()));
        Ok(Self {
            target,
            handler,
            registration: Cell::new(null_mut()),
        })
    }

    pub fn active(&self) -> bool {
        !self.registration.get().is_null()
    }

    pub fn change(&self, name: &str) -> Result<(), String> {
        let (id, modifiers, key) = if let Some((index, &(_, mods, key))) = SHORTCUTS
            .iter()
            .enumerate()
            .find(|(_, s)| s.0 == name.replace("Alt+", "Option+"))
        {
            (index as u32 + 1, mods, key)
        } else {
            let (flags, key) = crate::platform::hotkeys::parse(name).ok_or("不支持此快捷键")?;
            let mut mods = 0;
            if flags & 1 != 0 {
                mods |= CONTROL;
            }
            if flags & 2 != 0 {
                mods |= OPTION;
            }
            if flags & 4 != 0 {
                mods |= SHIFT;
            }
            let code = match key {
                b'A'..=b'Z' => [
                    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9,
                    13, 7, 16, 6,
                ][usize::from(key - b'A')],
                b'0'..=b'9' => [29, 18, 19, 20, 21, 23, 22, 26, 28, 25][usize::from(key - b'0')],
                _ => SPACE,
            };
            (1000 + flags * 128 + u32::from(key), mods, code)
        };
        if ACTIVE.get() == id {
            return Ok(());
        }
        let previous = self.registration.get();
        let mut next = null_mut();
        let event = EventHotKeyId {
            signature: SIGNATURE,
            id,
        };
        const EXCLUSIVE: u32 = 1;
        // SAFETY: valid application target and main-thread-only guard.
        // Secure the new combination before giving up the current key.
        unsafe {
            if RegisterEventHotKey(key, modifiers, event, self.target, EXCLUSIVE, &mut next) != 0 {
                return Err(format!("{name} 已被占用或不可用，请选择其他快捷键"));
            }
            if !previous.is_null() && UnregisterEventHotKey(previous) != 0 {
                UnregisterEventHotKey(next);
                return Err("无法释放原快捷键，请稍后重试".into());
            }
        }
        self.registration.set(next);
        ACTIVE.set(id);
        Ok(())
    }
}

impl Drop for Shortcuts {
    fn drop(&mut self) {
        ACTIVE.set(0);
        TARGET.set(None);
        // SAFETY: these non-Send handles are owned by this main-thread guard.
        unsafe {
            if self.active() {
                UnregisterEventHotKey(self.registration.get());
            }
            RemoveEventHandler(self.handler);
        }
    }
}
