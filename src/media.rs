use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Debug, Clone, Serialize, Default)]
pub struct MediaSnapshot {
    pub has_session: bool,
    pub source: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub cover_data_url: Option<String>,
}

pub enum MediaCommand {
    PlayPause,
    Next,
    Prev,
    Seek(f64),
}

pub struct MediaController {
    snapshot: Arc<Mutex<MediaSnapshot>>,
    cover: Arc<Mutex<Option<(u64, Vec<u8>, String)>>>,
    paused: Arc<AtomicBool>,
    tx: Sender<MediaCommand>,
}

impl MediaController {
    pub fn start() -> Self {
        let snapshot = Arc::new(Mutex::new(MediaSnapshot::default()));
        let snapshot_bg = Arc::clone(&snapshot);
        let cover: Arc<Mutex<Option<(u64, Vec<u8>, String)>>> = Arc::new(Mutex::new(None));
        let cover_bg = Arc::clone(&cover);
        let paused = Arc::new(AtomicBool::new(false));
        let paused_bg = Arc::clone(&paused);
        let (tx, rx) = mpsc::channel::<MediaCommand>();

        thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }

            let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
            let mut cached_key: String = String::new();
            let mut cached_cover: Option<String> = None;
            let mut cover_rev: u64 = 0;

            loop {
                let mut pending_cmds = Vec::new();
                while let Ok(cmd) = rx.try_recv() {
                    pending_cmds.push(cmd);
                }

                if paused_bg.load(Ordering::Relaxed) && pending_cmds.is_empty() {
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }

                if manager.is_none() {
                    manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                        .ok()
                        .and_then(|op| op.get().ok());
                }

                let active_session = manager.as_ref().and_then(pick_session);

                for cmd in pending_cmds {
                    if let Some(ref session) = active_session {
                        match cmd {
                            MediaCommand::PlayPause => {
                                if let Ok(op) = session.TryTogglePlayPauseAsync() {
                                    let _ = op.get();
                                }
                            }
                            MediaCommand::Next => {
                                if let Ok(op) = session.TrySkipNextAsync() {
                                    let _ = op.get();
                                }
                            }
                            MediaCommand::Prev => {
                                if let Ok(op) = session.TrySkipPreviousAsync() {
                                    let _ = op.get();
                                }
                            }
                            MediaCommand::Seek(sec) => {
                                let ticks = (sec.max(0.0) * 10_000_000.0) as i64;
                                if let Ok(op) = session.TryChangePlaybackPositionAsync(ticks) {
                                    let _ = op.get();
                                }
                            }
                        }
                    }
                }

                let next_snap = match active_session {
                    Some(ref session) => read_session_snapshot(
                        session,
                        &mut cached_key,
                        &mut cached_cover,
                        &mut cover_rev,
                        &cover_bg,
                    ),
                    None => {
                        if !cached_key.is_empty() || cached_cover.is_some() {
                            cached_key.clear();
                            cached_cover = None;
                            if let Ok(mut cg) = cover_bg.lock() {
                                *cg = None;
                            }
                        }
                        MediaSnapshot::default()
                    }
                };

                if let Ok(mut guard) = snapshot_bg.lock() {
                    *guard = next_snap;
                }

                thread::sleep(Duration::from_millis(600));
            }

            #[allow(unreachable_code)]
            unsafe {
                CoUninitialize();
            }
        });

        Self {
            snapshot,
            cover,
            paused,
            tx,
        }
    }

    pub fn snapshot(&self) -> MediaSnapshot {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn current_cover(&self) -> Option<(Vec<u8>, String)> {
        self.cover
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|(_, bytes, mime)| (bytes.clone(), mime.clone())))
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.send(cmd);
    }
}

fn pick_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    if let Ok(sessions) = manager.GetSessions() {
        let count = sessions.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(sess) = sessions.GetAt(i) {
                if let Ok(app_id) = sess.SourceAppUserModelId() {
                    let s = app_id.to_string().to_lowercase();
                    if s.contains("spotify") {
                        return Some(sess);
                    }
                }
            }
        }
    }
    manager.GetCurrentSession().ok()
}

fn read_session_snapshot(
    session: &GlobalSystemMediaTransportControlsSession,
    cached_key: &mut String,
    cached_cover: &mut Option<String>,
    cover_rev: &mut u64,
    cover_store: &Mutex<Option<(u64, Vec<u8>, String)>>,
) -> MediaSnapshot {
    let source = session
        .SourceAppUserModelId()
        .map(|s| s.to_string())
        .unwrap_or_default();

    let is_playing = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let (position_sec, duration_sec) = session
        .GetTimelineProperties()
        .map(|tl| {
            let pos = tl.Position().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
            let end = tl.EndTime().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
            (pos.max(0.0), end.max(0.0))
        })
        .unwrap_or((0.0, 0.0));

    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();

    if let Ok(op) = session.TryGetMediaPropertiesAsync() {
        if let Ok(props) = op.get() {
            title = props.Title().map(|s| s.to_string()).unwrap_or_default();
            artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
            album = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();

            let key = format!("{title}||{artist}||{album}");
            if key != *cached_key {
                *cached_key = key;
                let fetched = props
                    .Thumbnail()
                    .ok()
                    .and_then(|thumb| read_thumbnail_bytes(&thumb));
                if let Some((bytes, mime)) = fetched {
                    *cover_rev = cover_rev.wrapping_add(1);
                    if let Ok(mut cg) = cover_store.lock() {
                        *cg = Some((*cover_rev, bytes, mime));
                    }
                    *cached_cover = Some(format!("/api/media/cover?v={}", *cover_rev));
                } else {
                    if let Ok(mut cg) = cover_store.lock() {
                        *cg = None;
                    }
                    *cached_cover = None;
                }
            }
        }
    }

    MediaSnapshot {
        has_session: !title.is_empty() || is_playing,
        source,
        title,
        artist,
        album,
        is_playing,
        position_sec,
        duration_sec,
        cover_data_url: cached_cover.clone(),
    }
}

fn read_thumbnail_bytes(
    thumb: &windows::Storage::Streams::IRandomAccessStreamReference,
) -> Option<(Vec<u8>, String)> {
    let stream = thumb.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 2 * 1024 * 1024 {
        return None;
    }

    let content_type = stream
        .ContentType()
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "image/jpeg".to_string());
    let mime = if content_type.is_empty() {
        "image/jpeg".to_string()
    } else {
        content_type
    };

    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()?;
    if loaded == 0 {
        return None;
    }

    let mut buf = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some((buf, mime))
}
