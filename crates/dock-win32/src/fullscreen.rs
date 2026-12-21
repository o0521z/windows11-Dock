//! Fullscreen game / video detection so the dock steps aside automatically.

/// Returns `true` when an exclusive D3D fullscreen game or fullscreen presentation is active.
pub fn is_fullscreen_app_active() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Shell::{
            SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE,
            QUNS_RUNNING_D3D_FULL_SCREEN,
        };

        match SHQueryUserNotificationState() {
            Ok(state) => matches!(
                state,
                QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_BUSY | QUNS_PRESENTATION_MODE
            ),
            Err(_) => false,
        }
    }

    #[cfg(not(windows))]
    {
        false
    }
}

