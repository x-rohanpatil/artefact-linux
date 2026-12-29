//! Core desktop data models for settings, library items, notes, checklists, and UI state.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const APP_NAME: &str = "Paperfall";
pub const APP_ID: &str = "paperfall";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn as_index(self) -> i32 {
        match self {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        }
    }

    pub fn from_index(i: i32) -> Self {
        match i {
            1 => ThemeChoice::Light,
            2 => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeChoice,
    pub clean_appearance: bool,
    /// 0 = Off, 1 = Light, 2 = Full
    pub glass_intensity: i32,
    pub reduce_motion: bool,
    /// Interface text scale percentage: 90, 100, 115, 125
    pub ui_scale_pct: i32,
    pub toolbar_labels: bool,
    pub system_font: bool,
    pub default_zoom_pct: i32,
    /// Default highlight swatch index (0=Yellow, 1=Green, 2=Blue, 3=Pink, 4=Orange, 5=Purple)
    pub default_highlight_color_idx: i32,
    pub confirm_unsaved_close: bool,
    pub remember_last_page: bool,
    pub recents_limit: i32,
    pub author_name: String,
    pub sidebar_collapsed: bool,
    pub reading_night_mode: bool,
    pub auto_open_last: bool,
    pub reader_horizontal: bool,
    pub reader_dark_canvas: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Light,
            clean_appearance: false,
            glass_intensity: 2,
            reduce_motion: false,
            ui_scale_pct: 100,
            toolbar_labels: true,
            system_font: false,
            default_zoom_pct: 100,
            default_highlight_color_idx: 0,
            confirm_unsaved_close: true,
            remember_last_page: true,
            recents_limit: 40,
            author_name: {
                #[cfg(target_os = "linux")]
                {
                    std::env::var("USER").unwrap_or_else(|_| "Reader".into())
                }
                #[cfg(not(target_os = "linux"))]
                {
                    std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "Reader".into())
                }
            },
            sidebar_collapsed: false,
            reading_night_mode: false,
            auto_open_last: false,
            reader_horizontal: false,
            reader_dark_canvas: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentFile {
    pub path: String,
    pub name: String,
    /// Kind tag: "PDF", "DOCX", "PPTX", "XLSX", "MD", "IMG", etc.
    pub kind: String,
    pub last_opened: i64,
    pub size_bytes: u64,
    pub page_count: u32,
    pub last_page: u32,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedWorkspace {
    pub id: String,
    pub name: String,
    pub path: String,
    pub accent_hex: String,
}

impl PinnedWorkspace {
    pub fn new(name: String, path: String) -> Self {
        let palette = ["#0A84FF", "#5E5CE6", "#00BFB3", "#FF9F0A", "#FF4F8B", "#34C759"];
        let idx = name.len() % palette.len();
        Self { id: Uuid::new_v4().to_string(), name, path, accent_hex: palette.get(idx).copied().unwrap_or("#0A84FF").into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    #[default]
    Text,
    List,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckItem {
    pub id: String,
    pub text: String,
    pub done: bool,
    #[serde(default)]
    pub completed_at: Option<i64>,
}

impl CheckItem {
    #[allow(dead_code)]
    pub fn new(text: impl Into<String>) -> Self {
        Self { id: Uuid::new_v4().to_string(), text: text.into(), done: false, completed_at: None }
    }

    #[allow(dead_code)]
    pub fn toggle(&mut self) {
        self.done = !self.done;
        self.completed_at = if self.done { Some(chrono::Utc::now().timestamp_millis()) } else { None };
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub kind: NoteKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub items: Vec<CheckItem>,
    #[serde(default)]
    pub archived: Vec<CheckItem>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub folder: String,
    /// Pastel/jewel card tone: 0=Paper, 1=Butter, 2=Peach, 3=Sage, 4=Sky, 5=Lavender, 6=Blush, 7=Orchid
    #[serde(default)]
    pub tone: i32,
    #[serde(default)]
    pub is_sticky: bool,
    pub created: i64,
    pub updated: i64,
}

impl Note {
    pub fn new_text(title: impl Into<String>, body: impl Into<String>) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            kind: NoteKind::Text,
            title: title.into(),
            body: body.into(),
            items: Vec::new(),
            archived: Vec::new(),
            pinned: false,
            folder: String::new(),
            tone: 0,
            is_sticky: false,
            created: now,
            updated: now,
        }
    }

    pub fn new_sticky(title: impl Into<String>, body: impl Into<String>, tone: i32) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            kind: NoteKind::Text,
            title: title.into(),
            body: body.into(),
            items: Vec::new(),
            archived: Vec::new(),
            pinned: false,
            folder: String::new(),
            tone: tone.clamp(0, 7),
            is_sticky: true,
            created: now,
            updated: now,
        }
    }

    #[allow(dead_code)]
    pub fn new_list(title: impl Into<String>, items: Vec<CheckItem>) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            kind: NoteKind::List,
            title: title.into(),
            body: String::new(),
            items,
            archived: Vec::new(),
            pinned: false,
            folder: String::new(),
            tone: 3,
            is_sticky: false,
            created: now,
            updated: now,
        }
    }

    pub fn touch(&mut self) {
        self.updated = chrono::Utc::now().timestamp_millis();
    }

    #[allow(dead_code)]
    pub fn archive_completed(&mut self) {
        let mut kept = Vec::new();
        let mut done = Vec::new();
        for item in self.items.drain(..) {
            if item.done {
                done.push(item);
            } else {
                kept.push(item);
            }
        }
        if !done.is_empty() {
            done.append(&mut self.archived);
            self.archived = done;
            self.touch();
        }
        self.items = kept;
    }

    pub fn summary(&self) -> String {
        match self.kind {
            NoteKind::Text => {
                let first = self.body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Empty note");
                first.trim_start_matches('#').trim().to_string()
            }
            NoteKind::List => {
                let done = self.items.iter().filter(|i| i.done).count();
                format!("{done}/{} completed", self.items.len())
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubTask {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

impl SubTask {
    pub fn new(text: impl Into<String>) -> Self {
        Self { id: Uuid::new_v4().to_string(), text: text.into(), done: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskList {
    pub id: String,
    pub name: String,
    /// Palette index: 0=Sky, 1=Tomato, 2=Tangerine, 3=Mint, 4=Grape, 5=Bubblegum, 6=Lime
    #[serde(default)]
    pub color_idx: i32,
}

impl TaskList {
    pub fn new(name: impl Into<String>, color_idx: i32) -> Self {
        Self { id: Uuid::new_v4().to_string(), name: name.into(), color_idx: color_idx.rem_euclid(7) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub list_id: String,
    /// ISO date string "YYYY-MM-DD" or empty if unscheduled.
    #[serde(default)]
    pub due_date: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub subtasks: Vec<SubTask>,
    pub created: i64,
    pub updated: i64,
}

impl TaskItem {
    pub fn new(title: impl Into<String>, list_id: String, due_date: String) -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            description: String::new(),
            done: false,
            archived: false,
            list_id,
            due_date,
            tags: Vec::new(),
            subtasks: Vec::new(),
            created: now,
            updated: now,
        }
    }

    pub fn touch(&mut self) {
        self.updated = chrono::Utc::now().timestamp_millis();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LibraryData {
    #[serde(default)]
    pub recents: Vec<RecentFile>,
    #[serde(default)]
    pub workspaces: Vec<PinnedWorkspace>,
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub tasks: Vec<TaskItem>,
    #[serde(default)]
    pub task_lists: Vec<TaskList>,
    #[serde(default)]
    pub tags: Vec<String>,
}
