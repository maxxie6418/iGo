//! A visible panel follows Windows' current media session. WinRT callbacks
//! only enqueue events. A single MTA worker owns all subscription tokens.
use super::cover::{self, Artwork};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Win32::{
        Foundation::E_ACCESSDENIED,
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
    core::{HSTRING, Result},
};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Action {
    Play,
    Pause,
    Toggle,
    Previous,
    Next,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Main,
    Previous,
    Next,
}

impl Action {
    fn button(self) -> Button {
        match self {
            Self::Play | Self::Pause | Self::Toggle => Button::Main,
            Self::Previous => Button::Previous,
            Self::Next => Button::Next,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Playback {
    pub playing: bool,
    pub previous: bool,
    pub next: bool,
    play: bool,
    pause: bool,
    toggle: bool,
}

impl Playback {
    fn read(session: &Session) -> Result<Self> {
        let info = session.GetPlaybackInfo()?;
        let status = info.PlaybackStatus()?;
        let controls = info.Controls()?;
        let playing = status == Status::Playing;
        let playable = matches!(status, Status::Paused | Status::Stopped | Status::Opened);
        Ok(Self {
            playing,
            previous: controls.IsPreviousEnabled()?,
            next: controls.IsNextEnabled()?,
            play: playable && controls.IsPlayEnabled()?,
            pause: playing && controls.IsPauseEnabled()?,
            toggle: (playing || playable) && controls.IsPlayPauseToggleEnabled()?,
        })
    }

    pub fn main(self) -> Option<Action> {
        match self {
            Self {
                playing: true,
                pause: true,
                ..
            } => Some(Action::Pause),
            Self {
                playing: false,
                play: true,
                ..
            } => Some(Action::Play),
            Self { toggle: true, .. } => Some(Action::Toggle),
            _ => None,
        }
    }

    fn resolve(self, action: Action) -> Option<Action> {
        match action {
            Action::Play if !self.playing => self.main(),
            Action::Pause if self.playing => self.main(),
            Action::Next if self.next => Some(action),
            Action::Previous if self.previous => Some(action),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Track {
    pub title: String,
    pub artist: String,
}

fn label(value: Result<HSTRING>) -> String {
    value
        .unwrap_or_default()
        .to_string_lossy()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(256)
        .collect()
}

impl Track {
    fn read(properties: Option<&Properties>) -> Self {
        let title = properties.map(|p| label(p.Title())).unwrap_or_default();
        let artist = properties
            .map(|p| {
                let artist = label(p.Artist());
                if artist.is_empty() {
                    label(p.AlbumArtist())
                } else {
                    artist
                }
            })
            .unwrap_or_default();
        Self {
            title: if title.is_empty() {
                "媒体播放".into()
            } else {
                title
            },
            artist,
        }
    }
}

pub(super) enum Update {
    Clear,
    Display(u64, Track, Playback),
    Artwork(u64, Artwork),
    Error,
}

pub(super) enum Event {
    Stop,
    Ready(Result<Manager>),
    Current(u64),
    Changed(u64),
    Playback(u64),
    Properties(u64, Result<Properties>),
    Artwork(u64, Artwork),
    Command(u64, Action, Arc<AtomicBool>),
    Completed(u64, bool),
}

/// A player subscription can outlive several tracks. Its callbacks must
/// carry the player's identity, not the current track's generation.
#[derive(Clone)]
struct Sources {
    latest: Arc<AtomicU64>,
    live: Arc<AtomicBool>,
}

impl Sources {
    fn new(live: Arc<AtomicBool>) -> Self {
        Self {
            latest: Arc::default(),
            live,
        }
    }

    fn refresh(&self, tx: &Sender<Event>) {
        // Invalidate queued commands immediately, including an A → B → A
        // switch while the worker is still reading capabilities from A.
        let id = self.latest.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let _ = tx.send(Event::Current(id));
    }

    fn current(&self, id: u64) -> bool {
        self.live.load(Ordering::Acquire) && self.latest.load(Ordering::Acquire) == id
    }

    fn accepts(&self, source: u64, track: u64, event: &Event) -> bool {
        self.current(source)
            && match event {
                Event::Current(id) | Event::Changed(id) | Event::Playback(id) => *id == source,
                Event::Properties(id, _) | Event::Artwork(id, _) | Event::Completed(id, _) => {
                    *id == track
                }
                Event::Command(id, _, revoked) => *id == track && !revoked.load(Ordering::Acquire),
                Event::Stop | Event::Ready(_) => false,
            }
    }
}

/// Bind the intended source and action on pointer down. A collapsed or
/// disabled control revokes even commands that are waiting on the worker.
#[derive(Default)]
pub(super) struct Gesture {
    armed: Option<(u64, Action)>,
    // Lazily shared by outstanding commands for each button. Losing Next
    // on the final track must not cancel an otherwise valid Pause click.
    revoked: [Option<Arc<AtomicBool>>; 3],
}
impl Gesture {
    pub fn cancel(&mut self) {
        for button in [Button::Main, Button::Previous, Button::Next] {
            self.cancel_button(button);
        }
    }
    fn cancel_button(&mut self, button: Button) {
        if self
            .armed
            .is_some_and(|(_, action)| action.button() == button)
        {
            self.armed = None;
        }
        if let Some(token) = self.revoked[button as usize].take() {
            token.store(true, Ordering::Release);
        }
    }
    pub fn input(&mut self, name: &str, generation: u64) -> Option<Event> {
        if name == "media-cancel" || generation == 0 {
            self.cancel();
            return None;
        }
        if let Some(button) = name.strip_prefix("media-cancel-") {
            self.cancel_button(match button {
                "main" => Button::Main,
                "prev" => Button::Previous,
                "next" => Button::Next,
                _ => return None,
            });
            return None;
        }
        let previous = self.armed.take();
        let name = name.strip_prefix("media-")?;
        let down = name.strip_prefix("down-");
        let action = match down.unwrap_or(name) {
            "prev" => Action::Previous,
            "next" => Action::Next,
            "play" => Action::Play,
            "pause" => Action::Pause,
            _ => return None,
        };
        if down.is_some() {
            self.armed = Some((generation, action));
            return None;
        }
        (previous == Some((generation, action))).then(|| {
            let token = self.revoked[action.button() as usize].get_or_insert_default();
            Event::Command(generation, action, token.clone())
        })
    }
}

pub(super) struct Worker {
    tx: Sender<Event>,
    live: Arc<AtomicBool>,
    pub shown: Arc<AtomicU64>,
}

impl Worker {
    pub fn start(
        live: Arc<AtomicBool>,
        shown: Arc<AtomicU64>,
        publish: impl Fn(Update) + Send + Clone + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = Self {
            tx: tx.clone(),
            live: live.clone(),
            shown,
        };
        let error = publish.clone();
        if thread::Builder::new()
            .name("media".into())
            .spawn(move || {
                if observe(&tx, rx, &live, &publish).is_err() && live.load(Ordering::Acquire) {
                    publish(Update::Clear);
                    publish(Update::Error);
                }
            })
            .is_err()
        {
            error(Update::Error);
        }
        worker
    }

    pub fn send(&self, event: Event) {
        let _ = self.tx.send(event);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        self.send(Event::Stop);
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: matched to the successful RoInitialize on this worker.
        unsafe { RoUninitialize() }
    }
}

struct ManagerEvents {
    manager: Manager,
    token: i64,
    sources: Sources,
}
impl Drop for ManagerEvents {
    fn drop(&mut self) {
        let _ = self.manager.RemoveCurrentSessionChanged(self.token);
    }
}

struct Active {
    source: u64,
    session: Session,
    playback: i64,
    properties: i64,
    track: Track,
}
impl Drop for Active {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
        let _ = self.session.RemoveMediaPropertiesChanged(self.properties);
    }
}

impl Active {
    fn subscribe(session: Session, source: u64, tx: &Sender<Event>) -> Result<Self> {
        let notify = tx.clone();
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = notify.send(Event::Playback(source));
            Ok(())
        }))?;
        let notify = tx.clone();
        let properties = session
            .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = notify.send(Event::Changed(source));
                Ok(())
            }))
            .inspect_err(|_| {
                let _ = session.RemovePlaybackInfoChanged(playback);
            })?;
        Ok(Self {
            source,
            session,
            playback,
            properties,
            track: Track::read(None),
        })
    }

    fn request(&self, generation: u64, tx: Sender<Event>) -> Result<()> {
        self.session
            .TryGetMediaPropertiesAsync()?
            .when(move |result| {
                let _ = tx.send(Event::Properties(generation, result));
            })
    }

    fn act(
        &self,
        watch: &ManagerEvents,
        action: Action,
        generation: u64,
        tx: Sender<Event>,
        revoked: &AtomicBool,
    ) -> Result<()> {
        // Read capabilities again: a delayed Pause must never toggle a
        // newly paused player back into Playing.
        let Some(command) = Playback::read(&self.session)?.resolve(action) else {
            return Ok(());
        };
        // Check the manager *after* potentially slow player calls. Never
        // fall through to a global transport key or a different session.
        if watch.manager.GetCurrentSession().as_ref() != Ok(&self.session) {
            watch.sources.refresh(&tx);
            return Ok(());
        }
        if revoked.load(Ordering::Acquire) || !watch.sources.current(self.source) {
            return Ok(());
        }
        match command {
            Action::Play => self.session.TryPlayAsync()?,
            Action::Pause => self.session.TryPauseAsync()?,
            Action::Toggle => self.session.TryTogglePlayPauseAsync()?,
            Action::Next => self.session.TrySkipNextAsync()?,
            Action::Previous => self.session.TrySkipPreviousAsync()?,
        }
        .when(move |result| {
            let _ = tx.send(Event::Completed(generation, result.unwrap_or(false)));
        })
    }
}

// WinRT reports a missing current player as a null object, and a player
// closing during a subscription can fail the next read. Both release the
// slot without ending the manager subscription. Report denied access once.
fn available<T>(result: Result<T>, denied: &mut bool, publish: &impl Fn(Update)) -> Option<T> {
    result
        .map_err(|error| {
            publish(Update::Clear);
            if !*denied && error.code() == E_ACCESSDENIED {
                *denied = true;
                publish(Update::Error);
            }
        })
        .ok()
}

fn observe(
    tx: &Sender<Event>,
    rx: Receiver<Event>,
    live: &Arc<AtomicBool>,
    publish: &impl Fn(Update),
) -> Result<()> {
    // SAFETY: dedicated fresh worker, all native subscriptions drop before the apartment.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let _apartment = Apartment;
    let notify = tx.clone();
    Manager::RequestAsync()?.when(move |manager| {
        let _ = notify.send(Event::Ready(manager));
    })?;
    let Ok(Event::Ready(manager)) = rx.recv() else {
        return Ok(());
    };
    if !live.load(Ordering::Acquire) {
        return Ok(());
    }
    let manager = manager?;
    let notify = tx.clone();
    let sources = Sources::new(live.clone());
    let changed = sources.clone();
    let token = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        changed.refresh(&notify);
        Ok(())
    }))?;
    let watch = ManagerEvents {
        manager,
        token,
        sources,
    };
    let sources = &watch.sources;
    let mut active: Option<Active> = None;
    let mut generation = 0u64;
    let mut denied = false;
    sources.refresh(tx);
    while let Ok(event) = rx.recv() {
        if !live.load(Ordering::Acquire) || matches!(event, Event::Stop) {
            break;
        }
        if let Event::Current(source) = event {
            if !sources.current(source) {
                continue;
            }
            drop(active.take());
            let session = watch
                .manager
                .GetCurrentSession()
                .and_then(|session| Active::subscribe(session, source, tx));
            if sources.current(source) {
                active = available(session, &mut denied, publish);
            }
        }
        let Some(current) = &mut active else { continue };
        if !sources.accepts(current.source, generation, &event) {
            continue;
        }
        match event {
            Event::Current(_) | Event::Changed(_) => {
                generation = generation.wrapping_add(1).max(1);
                current.track = Track::read(None);
                // Metadata is optional: a player may expose only controls.
                let _ = current.request(generation, tx.clone());
            }
            Event::Playback(_) => {}
            Event::Properties(id, Ok(properties)) => {
                current.track = Track::read(Some(&properties));
                let notify = tx.clone();
                let _ = cover::read(&properties, live.clone(), move |cover| {
                    let _ = notify.send(Event::Artwork(id, cover));
                });
            }
            Event::Artwork(id, cover) => {
                publish(Update::Artwork(id, cover));
                continue;
            }
            Event::Command(id, action, revoked) => {
                if current
                    .act(&watch, action, id, tx.clone(), &revoked)
                    .is_err()
                    && sources.current(current.source)
                {
                    publish(Update::Error);
                }
                if !sources.current(current.source) {
                    continue;
                }
            }
            Event::Completed(_, ok) => {
                if !ok {
                    publish(Update::Error);
                }
            }
            _ => continue,
        }
        let playback = Playback::read(&current.session);
        if !sources.current(current.source) {
            continue;
        }
        if let Some(playback) = available(playback, &mut denied, publish) {
            denied = false;
            publish(Update::Display(generation, current.track.clone(), playback));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_player_callbacks_do_not_refresh_the_new_song() {
        let (tx, rx) = mpsc::channel();
        let sources = Sources::new(Arc::new(AtomicBool::new(true)));
        let next = || {
            sources.refresh(&tx);
            let Event::Current(id) = rx.try_recv().unwrap() else {
                unreachable!()
            };
            id
        };
        let a = next();
        let b = next();
        let late_art = Event::Artwork(
            8,
            Artwork {
                width: 1,
                height: 1,
                rgba: vec![42; 4],
            },
        );
        for late in [
            Event::Changed(a),
            Event::Playback(a),
            Event::Current(a),
            Event::Properties(8, Err(windows::core::Error::empty())),
            late_art,
            Event::Completed(8, false),
        ] {
            assert!(!sources.accepts(b, 9, &late));
        }
        // Active player callbacks must survive more than one track change.
        for track in [9, 10] {
            assert!(sources.accepts(b, track, &Event::Playback(b)));
            assert!(sources.accepts(b, track, &Event::Changed(b)));
            assert!(sources.accepts(b, track, &Event::Completed(track, true)));
        }
    }

    #[test]
    fn switch_during_dispatch_or_shutdown_revokes_queued_commands() {
        let (tx, rx) = mpsc::channel();
        let live = Arc::new(AtomicBool::new(true));
        let sources = Sources::new(live.clone());
        let worker = Worker {
            tx,
            live,
            shown: Arc::default(),
        };
        let mut gesture = Gesture::default();
        sources.refresh(&worker.tx);
        let Event::Current(a) = rx.try_recv().unwrap() else {
            unreachable!()
        };
        gesture.input("media-down-pause", 10);
        let pause = gesture.input("media-pause", 10).unwrap();
        assert!(sources.accepts(a, 10, &pause));
        assert!(!sources.accepts(a, 11, &pause));
        sources.refresh(&worker.tx);
        sources.refresh(&worker.tx);
        // A → B → A, before the worker has even drained the event queue.
        assert!(!sources.current(a));
        assert!(!sources.accepts(a, 10, &pause));
        let Event::Current(b) = rx.try_recv().unwrap() else {
            unreachable!()
        };
        let Event::Current(reopened) = rx.try_recv().unwrap() else {
            unreachable!()
        };
        assert!(!sources.current(b));
        assert!(sources.current(reopened));
        assert!(!sources.accepts(reopened, 11, &pause));
        gesture.input("media-down-next", 11);
        let next = gesture.input("media-next", 11).unwrap();
        assert!(sources.accepts(reopened, 11, &next));
        gesture.cancel();
        assert!(!sources.accepts(reopened, 11, &next));
        gesture.input("media-down-play", 11);
        let play = gesture.input("media-play", 11).unwrap();
        assert!(sources.accepts(reopened, 11, &play));
        drop(worker);
        assert!(!sources.current(reopened));
        assert!(!sources.accepts(reopened, 11, &play));
        assert!(matches!(rx.try_recv(), Ok(Event::Stop)));
    }

    #[test]
    fn missing_and_denied_sources_clear_without_repeated_toasts() {
        let (tx, rx) = mpsc::channel();
        let notify = |update| tx.send(update).unwrap();
        let mut denied = false;
        let missing = Err::<(), _>(windows::core::Error::empty());
        assert!(available(missing, &mut denied, &notify).is_none());
        assert!(matches!(rx.try_recv(), Ok(Update::Clear)));
        assert!(rx.try_recv().is_err());
        for first in [true, false] {
            let failure = Err::<(), _>(windows::core::Error::from_hresult(E_ACCESSDENIED));
            assert!(available(failure, &mut denied, &notify).is_none());
            assert!(matches!(rx.try_recv(), Ok(Update::Clear)));
            if first {
                assert!(matches!(rx.try_recv(), Ok(Update::Error)));
            }
            assert!(rx.try_recv().is_err());
        }
        assert_eq!(available(Ok("B"), &mut denied, &notify), Some("B"));
    }

    #[test]
    fn playback_checks_current_capabilities_before_dispatch() {
        let state = Playback {
            playing: true,
            play: true,
            next: true,
            ..Default::default()
        };
        assert_eq!(state.main(), None);
        assert_eq!(state.resolve(Action::Next), Some(Action::Next));
        assert_eq!(state.resolve(Action::Previous), None);
        let toggler = Playback {
            toggle: true,
            ..state
        };
        assert_eq!(toggler.resolve(Action::Pause), Some(Action::Toggle));
        assert_eq!(toggler.resolve(Action::Play), None);
        assert_eq!(
            Playback {
                pause: true,
                ..toggler
            }
            .main(),
            Some(Action::Pause)
        );
        let paused = Playback {
            playing: false,
            ..toggler
        };
        assert_eq!(paused.resolve(Action::Pause), None);
        assert_eq!(paused.resolve(Action::Play), Some(Action::Play));
    }

    #[test]
    fn missing_session_and_unknown_commands_never_act() {
        let mut gesture = Gesture::default();
        assert!(gesture.input("media-down-play", 0).is_none());
        assert!(gesture.input("media-play", 1).is_none());
        assert!(gesture.input("media-down-stop", 1).is_none());
        assert!(gesture.input("media-stop", 1).is_none());
        assert!(gesture.input("media-down-next", 3).is_none());
        assert!(matches!(
            gesture.input("media-next", 3),
            Some(Event::Command(3, Action::Next, _))
        ));
        assert!(gesture.input("media-next", 3).is_none());
    }

    #[test]
    fn disabled_skip_does_not_cancel_a_pause_on_the_same_track() {
        let mut gesture = Gesture::default();
        gesture.input("media-down-next", 2);
        let Some(Event::Command(_, _, skip)) = gesture.input("media-next", 2) else {
            unreachable!()
        };
        gesture.input("media-down-pause", 2);
        gesture.input("media-cancel-next", 2);
        assert!(skip.load(Ordering::Acquire));
        let Some(Event::Command(_, _, pause)) = gesture.input("media-pause", 2) else {
            panic!("the main button is still available")
        };
        gesture.input("media-cancel-prev", 2);
        assert!(!pause.load(Ordering::Acquire));
        gesture.input("media-down-play", 2);
        gesture.input("media-cancel-main", 2);
        assert!(pause.load(Ordering::Acquire));
        assert!(gesture.input("media-play", 2).is_none());
        gesture.input("media-down-next", 2);
        let Some(Event::Command(_, _, fresh)) = gesture.input("media-next", 2) else {
            unreachable!()
        };
        assert!(!fresh.load(Ordering::Acquire));
        assert!(skip.load(Ordering::Acquire));
        gesture.cancel();
        assert!(fresh.load(Ordering::Acquire));
    }

    #[test]
    fn changing_player_or_button_invalidates_the_entire_gesture() {
        let mut gesture = Gesture::default();
        for action in ["play", "pause", "next", "prev"] {
            let down = format!("media-down-{action}");
            let up = format!("media-{action}");
            gesture.input(&down, 1);
            assert!(gesture.input(&up, 2).is_none());
            gesture.input(&down, 2);
            gesture.input("media-cancel", 2);
            assert!(gesture.input(&up, 2).is_none());
            gesture.input(&down, 3);
            let Some(Event::Command(3, _, revoked)) = gesture.input(&up, 3) else {
                panic!("identical press and release should work");
            };
            assert!(!revoked.load(Ordering::Acquire));
            gesture.cancel();
            assert!(revoked.load(Ordering::Acquire));
        }
        gesture.input("media-down-pause", 1);
        assert!(gesture.input("media-play", 1).is_none());
    }

    #[test]
    #[ignore = "requires an interactive Windows session; never sends transport controls"]
    fn observe_without_controlling_players() {
        let (tx, rx) = mpsc::channel();
        let live = Arc::new(AtomicBool::new(true));
        let worker = Worker::start(live.clone(), Arc::default(), move |update| {
            let _ = tx.send(update);
        });
        let update = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        match update {
            Update::Clear => println!("No system player"),
            Update::Display(..) => println!("System player available"),
            _ => panic!("Initial discovery failed"),
        }
        drop(worker);
        assert!(!live.load(Ordering::Acquire));
        // Metadata may already have been queued between discovery and drop.
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Update::Error) => panic!("Player access failed"),
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("Media worker did not exit"),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}
