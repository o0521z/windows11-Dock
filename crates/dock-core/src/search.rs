//! Lightweight fuzzy quick-search engine (`Alt+Space`) for apps, open windows, and system commands.

use crate::state::DockState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResultKind {
    RunningWindow { hwnd: u64 },
    PinnedApp { executable: String },
    SystemCommand { command_id: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub subtitle: String,
    pub score: i32,
    pub kind: SearchResultKind,
}

const SYSTEM_COMMANDS: &[(&str, &str, &str)] = &[
    ("lock", "Lock PC", "Lock Windows session"),
    ("settings", "Windows Settings", "Open ms-settings:"),
    ("taskmgr", "Task Manager", "Launch Windows Task Manager"),
    ("toggle_blocks", "Toggle Separate Blocks", "Switch between unified pill and Astradock capsule blocks"),
    ("toggle_autohide", "Toggle Auto-Hide", "Show or auto-hide the dock at the screen edge"),
    ("cycle_theme", "Switch Dock Theme", "Cycle Glass Dark / Glass Light / Monolith presets"),
];

/// Searches open windows, pinned apps, and built-in commands with subsequence fuzzy scoring.
pub fn search_dock(query: &str, state: &DockState, limit: usize) -> Vec<SearchResult> {
    let q = query.trim().to_ascii_lowercase();
    let mut results = Vec::new();

    // 1. Open windows (highest priority when matching).
    for item in &state.items {
        for win in &item.windows {
            let haystack = format!("{} {}", win.title, item.name).to_ascii_lowercase();
            if let Some(base_score) = fuzzy_score(&q, &haystack) {
                results.push(SearchResult {
                    title: if win.title.is_empty() {
                        item.name.clone()
                    } else {
                        win.title.clone()
                    },
                    subtitle: format!("Open window · {}", item.name),
                    score: base_score.saturating_add(30),
                    kind: SearchResultKind::RunningWindow { hwnd: win.hwnd },
                });
            }
        }
    }

    // 2. Pinned applications.
    for app in &state.config.pinned_apps {
        let haystack = format!("{} {}", app.name, app.executable).to_ascii_lowercase();
        if let Some(base_score) = fuzzy_score(&q, &haystack) {
            results.push(SearchResult {
                title: app.name.clone(),
                subtitle: format!("App · {}", app.executable),
                score: base_score.saturating_add(15),
                kind: SearchResultKind::PinnedApp {
                    executable: app.executable.clone(),
                },
            });
        }
    }

    // 3. Built-in system & dock commands.
    for &(cmd_id, title, subtitle) in SYSTEM_COMMANDS {
        let haystack = format!("{} {} {}", cmd_id, title, subtitle).to_ascii_lowercase();
        if let Some(base_score) = fuzzy_score(&q, &haystack) {
            results.push(SearchResult {
                title: title.to_string(),
                subtitle: subtitle.to_string(),
                score: base_score,
                kind: SearchResultKind::SystemCommand { command_id: cmd_id },
            });
        }
    }

    results.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    results.truncate(limit);
    results
}

fn fuzzy_score(query: &str, target: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(10);
    }
    if target == query {
        return Some(200);
    }
    if target.starts_with(query) {
        return Some(140);
    }
    if let Some(pos) = target.find(query) {
        return Some(100 - pos.min(50) as i32);
    }

    // Subsequence match (e.g. "wt" matches "windows terminal").
    let mut score: i32 = 40;
    let mut q_chars = query.chars().peekable();
    let mut consecutive: i32 = 0;
    for ch in target.chars() {
        if let Some(&needed) = q_chars.peek() {
            if ch == needed {
                q_chars.next();
                consecutive = consecutive.saturating_add(1);
                score = score.saturating_add(6).saturating_add(consecutive.saturating_mul(3));
            } else {
                consecutive = 0;
            }
        } else {
            break;
        }
    }

    if q_chars.peek().is_none() {
        Some(score)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;
    use crate::state::{DockEvent, WindowInfo};

    #[test]
    fn matching_long_subsequence_saturates_even_with_bonus() {
        let mut state = DockState::new(DockConfig::default());
        state.apply(DockEvent::PinDroppedFile { path: "editor.exe".into() });
        let run = "a".repeat(40_000);
        state.config.pinned_apps[0].name = format!("{run}-b");
        let hits = search_dock(&format!("{run}b"), &state, 1);
        assert_eq!(hits.first().map(|h| h.score), Some(i32::MAX));
    }

    #[test]
    fn fuzzy_search_prioritizes_open_windows_and_matches_commands() {
        let mut state = DockState::new(DockConfig::default());
        state.config.dock.only_show_minimized = false;
        state.apply(DockEvent::WindowsSynced(vec![WindowInfo {
            hwnd: 99,
            process_id: 12,
            title: "Cargo Build — Terminal".into(),
            executable_path: "wt.exe".into(),
            is_foreground: true,
            is_minimized: false,
        }]));

        let hits = search_dock("term", &state, 5);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].kind, SearchResultKind::RunningWindow { hwnd: 99 });

        let cmd_hits = search_dock("lock", &state, 5);
        assert!(cmd_hits.iter().any(|r| matches!(
            r.kind,
            SearchResultKind::SystemCommand { command_id: "lock" }
        )));

        // Stress test: very long query must never panic or overflow scoring.
        let huge_query = "a".repeat(50_000);
        let huge_hits = search_dock(&huge_query, &state, 5);
        assert!(huge_hits.is_empty());
    }
}

