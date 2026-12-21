//! Background Windows WinRT SMTC (`GlobalSystemMediaTransportControls`) monitor.
//!
//! Runs on a dedicated MTA background thread so WinRT async calls never block the UI loop.

use dock_core::NowPlayingInfo;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Non-blocking handle to the background WinRT SMTC Now Playing reader.
pub struct MediaSessionMonitor {
    latest: Arc<Mutex<Option<NowPlayingInfo>>>,
    stop_flag: Arc<AtomicBool>,
}

impl MediaSessionMonitor {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(None));
        let stop_flag = Arc::new(AtomicBool::new(false));

        #[cfg(windows)]
        {
            let latest_bg = Arc::clone(&latest);
            let stop_bg = Arc::clone(&stop_flag);
            let _ = std::thread::Builder::new()
                .name("dock-smtc".into())
                .spawn(move || {
                    run_smtc_loop(latest_bg, stop_bg);
                });
        }

        Self { latest, stop_flag }
    }

    pub fn snapshot(&self) -> Option<NowPlayingInfo> {
        self.latest.lock().ok().and_then(|g| g.clone())
    }
}

impl Drop for MediaSessionMonitor {
    fn drop(&mut self) {
        // Signal background worker to stop without blocking shutdown if a WinRT media session stalls.
        self.stop_flag.store(true, Ordering::Release);
    }
}

#[cfg(windows)]
fn run_smtc_loop(latest: Arc<Mutex<Option<NowPlayingInfo>>>, stop: Arc<AtomicBool>) {
    use std::time::Duration;
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return;
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    let _apartment = Apartment;

    while !stop.load(Ordering::Acquire) {
        let info = query_smtc_once(&stop);
        if let Ok(mut guard) = latest.lock() {
            *guard = info;
        }
        for _ in 0..12 {
            if stop.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(windows)]
fn query_smtc_once(stop: &AtomicBool) -> Option<NowPlayingInfo> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };

    // Both operations expose IAsyncInfo. AsyncStatus::Started has ABI value zero.
    macro_rules! wait_for {
        ($request:expr) => {{
            let op = $request.ok()?;
            let start = std::time::Instant::now();
            while op.Status().ok()?.0 == 0 {
                if stop.load(Ordering::Acquire) || start.elapsed().as_secs() >= 5 {
                    let _ = op.Cancel();
                    return None;
                }
                std::thread::park_timeout(std::time::Duration::from_millis(25));
            }
            op.GetResults().ok()?
        }};
    }
    let manager = wait_for!(GlobalSystemMediaTransportControlsSessionManager::RequestAsync());
    let session = manager.GetCurrentSession().ok()?;
    let props = wait_for!(session.TryGetMediaPropertiesAsync());
    let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
    let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
    let is_playing = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(|status| status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    if title.is_empty() && artist.is_empty() {
        None
    } else {
        Some(NowPlayingInfo {
            title,
            artist,
            is_playing,
        })
    }
}

