//! Pure-Rust Spotlight search for apps, windows, files, arithmetic and commands.
use crate::state::DockState;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchCategory {
    #[default]
    All,
    Apps,
    Files,
    Commands,
}
impl SearchCategory {
    pub const ALL: [Self; 4] = [Self::All, Self::Apps, Self::Files, Self::Commands];
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Apps,
            Self::Apps => Self::Files,
            Self::Files => Self::Commands,
            Self::Commands => Self::All,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Apps => "应用",
            Self::Files => "文件",
            Self::Commands => "命令",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedEntry {
    pub name: String,
    pub path: String,
    pub subtitle: String,
    pub is_file: bool,
}
#[derive(Debug, Clone, Default)]
pub struct SearchIndex {
    pub apps: Vec<IndexedEntry>,
    pub files: Vec<IndexedEntry>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResultKind {
    RunningWindow { hwnd: u64 },
    PinnedApp { executable: String },
    InstalledApp { path: String },
    LocalFile { path: String },
    CalculatorResult { value: String },
    SystemCommand { command_id: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub subtitle: String,
    pub score: i32,
    pub kind: SearchResultKind,
}

const SYSTEM_COMMANDS: &[(&str, &str, &str, &str)] = &[
    (
        "lock",
        "锁定屏幕",
        "锁定当前 Windows 会话",
        "lock screen suoping",
    ),
    (
        "settings",
        "系统设置",
        "打开 Windows 设置 (ms-settings:)",
        "settings shezhi",
    ),
    (
        "taskmgr",
        "任务管理器",
        "启动 Windows 任务管理器",
        "taskmgr task manager renwu",
    ),
    (
        "control",
        "控制面板",
        "打开传统控制面板",
        "control panel kongzhimianban",
    ),
    (
        "explorer",
        "文件资源管理器",
        "打开此电脑 / 文件资源管理器",
        "explorer files wenjian",
    ),
    (
        "toggle_blocks",
        "切换独立胶囊分块",
        "统一毛玻璃胶囊 / 分区胶囊切换",
        "blocks capsule fengkai",
    ),
    (
        "toggle_autohide",
        "切换自动隐藏 Dock",
        "开启或关闭 Dock 贴边自动隐藏",
        "autohide hide yincang",
    ),
    (
        "cycle_theme",
        "切换玻璃主题",
        "在深色/浅色毛玻璃与纯色预设间切换",
        "theme zhuti dark light",
    ),
];
pub fn search_dock(query: &str, state: &DockState, limit: usize) -> Vec<SearchResult> {
    search_spotlight(
        query,
        SearchCategory::All,
        state,
        &SearchIndex::default(),
        limit,
    )
}
pub fn search_spotlight(
    query: &str,
    category: SearchCategory,
    state: &DockState,
    index: &SearchIndex,
    limit: usize,
) -> Vec<SearchResult> {
    let trimmed = query.trim();
    let q = trimmed.to_lowercase();
    let mut results = Vec::new();
    if matches!(category, SearchCategory::All | SearchCategory::Commands) && !trimmed.is_empty() {
        if let Some(val) = try_eval_math(trimmed) {
            results.push(SearchResult {
                title: format!("= {val}"),
                subtitle: format!("计算器 · {trimmed}（回车复制结果）"),
                score: i32::MAX - 1,
                kind: SearchResultKind::CalculatorResult { value: val },
            });
        }
    }
    if matches!(category, SearchCategory::All | SearchCategory::Apps) {
        // 1. Open windows (highest priority when matching).
        for item in &state.items {
            for win in &item.windows {
                let haystack = format!("{} {}", win.title, item.name).to_lowercase();
                if let Some(base_score) = fuzzy_score(&q, &haystack) {
                    results.push(SearchResult {
                        title: if win.title.is_empty() {
                            item.name.clone()
                        } else {
                            win.title.clone()
                        },
                        subtitle: format!("运行中窗口 · {}", item.name),
                        score: base_score.saturating_add(35),
                        kind: SearchResultKind::RunningWindow { hwnd: win.hwnd },
                    });
                }
            }
        }

        // 2. Pinned applications.
        for app in &state.config.pinned_apps {
            let haystack = format!("{} {}", app.name, app.executable).to_lowercase();
            if let Some(base_score) = fuzzy_score(&q, &haystack) {
                results.push(SearchResult {
                    title: app.name.clone(),
                    subtitle: format!("固定应用 · {}", app.executable),
                    score: base_score.saturating_add(22),
                    kind: SearchResultKind::PinnedApp {
                        executable: app.executable.clone(),
                    },
                });
            }
        }

        for app in &index.apps {
            if let Some(score) =
                fuzzy_score(&q, &format!("{} {}", app.name, app.subtitle).to_lowercase())
            {
                results.push(SearchResult {
                    title: app.name.clone(),
                    subtitle: format!("应用程序 · {}", app.subtitle),
                    score: score.saturating_add(if q.is_empty() { 8 } else { 20 }),
                    kind: SearchResultKind::InstalledApp {
                        path: app.path.clone(),
                    },
                });
            }
        }
    }
    if category == SearchCategory::Files || category == SearchCategory::All && !q.is_empty() {
        for f in &index.files {
            if let Some(score) =
                fuzzy_score(&q, &format!("{} {}", f.name, f.subtitle).to_lowercase())
            {
                results.push(SearchResult {
                    title: f.name.clone(),
                    subtitle: format!("文件 · {}", f.subtitle),
                    score: score.saturating_add(10),
                    kind: SearchResultKind::LocalFile {
                        path: f.path.clone(),
                    },
                });
            }
        }
    }
    if matches!(category, SearchCategory::All | SearchCategory::Commands) {
        for &(cmd_id, title, subtitle, aliases) in SYSTEM_COMMANDS {
            let haystack = format!("{cmd_id} {title} {subtitle} {aliases}").to_lowercase();
            if let Some(base_score) = fuzzy_score(&q, &haystack) {
                results.push(SearchResult {
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    score: base_score,
                    kind: SearchResultKind::SystemCommand { command_id: cmd_id },
                });
            }
        }
    }
    results.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    let mut seen = std::collections::HashSet::new();
    results.retain(|r| {
        let key = match &r.kind {
            SearchResultKind::LocalFile { path } => path.clone(),
            SearchResultKind::RunningWindow { hwnd } => hwnd.to_string(),
            _ => r.title.to_lowercase(),
        };
        seen.insert((key, std::mem::discriminant(&r.kind)))
    });
    results.truncate(limit);
    results
}

pub fn try_eval_math(input: &str) -> Option<String> {
    let s = input.trim();
    if s.len() > 128
        || !s
            .chars()
            .any(|c| matches!(c, '+' | '-' | '*' | '/' | '×' | '÷'))
    {
        return None;
    }
    let normalized = s
        .replace('×', "*")
        .replace('÷', "/")
        .replace('（', "(")
        .replace('）', ")");
    if !normalized
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | '*' | '/' | '(' | ')' | ' '))
    {
        return None;
    }
    let bytes = normalized.as_bytes();
    let mut pos = 0;
    let val = parse_expr(bytes, &mut pos)?;
    skip_ws(bytes, &mut pos);
    if pos != bytes.len() || !val.is_finite() {
        return None;
    }
    if val != 0.0 && val.abs() < 1e-6 {
        return Some(val.to_string());
    }
    if (val - val.round()).abs() < 1e-9 && val.abs() < 1e15 {
        Some(format!("{}", val.round() as i64))
    } else {
        Some(
            format!("{val:.6}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
        )
    }
}
fn skip_ws(b: &[u8], pos: &mut usize) {
    while b.get(*pos) == Some(&b' ') {
        *pos += 1;
    }
}
fn parse_expr(b: &[u8], pos: &mut usize) -> Option<f64> {
    let mut lhs = parse_term(b, pos)?;
    loop {
        skip_ws(b, pos);
        match b.get(*pos) {
            Some(b'+') => {
                *pos += 1;
                lhs += parse_term(b, pos)?
            }
            Some(b'-') => {
                *pos += 1;
                lhs -= parse_term(b, pos)?
            }
            _ => break,
        }
    }
    Some(lhs)
}
fn parse_term(b: &[u8], pos: &mut usize) -> Option<f64> {
    let mut lhs = parse_factor(b, pos)?;
    loop {
        skip_ws(b, pos);
        match b.get(*pos) {
            Some(b'*') => {
                *pos += 1;
                lhs *= parse_factor(b, pos)?
            }
            Some(b'/') => {
                *pos += 1;
                let rhs = parse_factor(b, pos)?;
                if rhs == 0.0 {
                    return None;
                }
                lhs /= rhs
            }
            _ => break,
        }
    }
    Some(lhs)
}
fn parse_factor(b: &[u8], pos: &mut usize) -> Option<f64> {
    skip_ws(b, pos);
    match *b.get(*pos)? {
        b'+' => {
            *pos += 1;
            parse_factor(b, pos)
        }
        b'-' => {
            *pos += 1;
            Some(-parse_factor(b, pos)?)
        }
        b'(' => {
            *pos += 1;
            let v = parse_expr(b, pos)?;
            skip_ws(b, pos);
            if b.get(*pos) != Some(&b')') {
                return None;
            }
            *pos += 1;
            Some(v)
        }
        _ => {
            let start = *pos;
            let mut dot = false;
            while *pos < b.len() {
                let c = b[*pos];
                if c.is_ascii_digit() {
                    *pos += 1;
                } else if c == b'.' && !dot {
                    dot = true;
                    *pos += 1;
                } else {
                    break;
                }
            }
            std::str::from_utf8(&b[start..*pos]).ok()?.parse().ok()
        }
    }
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
                score = score
                    .saturating_add(6)
                    .saturating_add(consecutive.saturating_mul(3));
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
        state.apply(DockEvent::PinDroppedFile {
            path: "editor.exe".into(),
        });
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

    #[test]
    fn spotlight_math_and_category_filtering() {
        assert_eq!(try_eval_math("128 * 64"), Some("8192".into()));
        assert_eq!(try_eval_math("(24 + 16) / 2"), Some("20".into()));
        assert_eq!(try_eval_math("1 / 0"), None);
        assert_eq!(try_eval_math("42"), None);
        assert_eq!(try_eval_math("1/10000000"), Some("0.0000001".into()));
        assert_eq!(try_eval_math("（24+6）÷3×2"), Some("20".into()));
        let state = DockState::new(DockConfig::default());
        let index = SearchIndex {
            apps: vec![IndexedEntry {
                name: "WeChat".into(),
                path: r"C:\WeChat.lnk".into(),
                subtitle: "开始菜单".into(),
                is_file: false,
            }],
            files: vec![IndexedEntry {
                name: "report.pdf".into(),
                path: r"C:\Users\me\Desktop\report.pdf".into(),
                subtitle: "桌面".into(),
                is_file: true,
            }],
        };
        let app_hits = search_spotlight("wechat", SearchCategory::Apps, &state, &index, 6);
        assert_eq!(app_hits.len(), 1);
        assert!(matches!(
            app_hits[0].kind,
            SearchResultKind::InstalledApp { .. }
        ));
        let file_hits = search_spotlight("report", SearchCategory::Files, &state, &index, 6);
        assert_eq!(file_hits.len(), 1);
        assert!(matches!(
            file_hits[0].kind,
            SearchResultKind::LocalFile { .. }
        ));
    }
}
