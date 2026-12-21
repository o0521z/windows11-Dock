use serde::{Deserialize, Serialize};

/// Windows Named Pipe endpoint shared between `dock-app`, `dock-watchdog`,
/// and any future optional C++ Hook Helper DLL (e.g. deep system tray capture).
pub const PIPE_NAME: &str = r"\\.\pipe\windows11-dock-ipc";

/// Versioned JSON-line messages exchanged over `PIPE_NAME`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    /// Sent by `dock-app` on startup so helpers/watchdog can verify liveness.
    Hello { pid: u32, version: String },
    /// Sent by an external hook helper when a system tray icon updates.
    TrayIconUpdated {
        uid: u32,
        owner_hwnd: u64,
        tooltip: String,
        visible: bool,
    },
    /// Sent by an external hook helper when a tray icon is removed.
    TrayIconRemoved { uid: u32, owner_hwnd: u64 },
    /// Sent by `dock-app` requesting a clean restore of the Windows taskbar.
    RestoreTaskbarNow,
    /// Graceful shutdown notification.
    Shutdown,
}

impl IpcMessage {
    pub fn to_json_line(&self) -> Result<String, serde_json::Error> {
        let mut s = serde_json::to_string(self)?;
        s.push('\n');
        Ok(s)
    }

    pub fn from_json_line(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_json_line_roundtrip() {
        let msg = IpcMessage::TrayIconUpdated {
            uid: 42,
            owner_hwnd: 0x1234,
            tooltip: "Network Connected".into(),
            visible: true,
        };
        let encoded = msg.to_json_line().expect("encode");
        assert!(encoded.ends_with('\n'));
        let decoded = IpcMessage::from_json_line(&encoded).expect("decode");
        assert_eq!(msg, decoded);
    }
}

