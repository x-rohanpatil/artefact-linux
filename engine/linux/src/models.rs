//! Core desktop data models for settings, library items, notes, checklists, and UI state.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
    pub toolbar_labels: bool,
    pub system_font: bool,
    pub default_zoom_pct: i32,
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
            toolbar_labels: true,
            system_font: false,
            default_zoom_pct: 100,
            author_name: std::env::var("USER").unwrap_or_else(|_| "Reader".into()),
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
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            path,
            accent_hex: palette[idx].into(),
        }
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
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            text: text.into(),
            done: false,
            completed_at: None,
        }
    }

    pub fn toggle(&mut self) {
        self.done = !self.done;
        self.completed_at = if self.done {
            Some(chrono::Utc::now().timestamp_millis())
        } else {
            None
        };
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
            created: now,
            updated: now,
        }
    }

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
            created: now,
            updated: now,
        }
    }

    pub fn touch(&mut self) {
        self.updated = chrono::Utc::now().timestamp_millis();
    }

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
            done.extend(self.archived.drain(..));
            self.archived = done;
            self.touch();
        }
        self.items = kept;
    }

    pub fn summary(&self) -> String {
        match self.kind {
            NoteKind::Text => {
                let first = self
                    .body
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("Empty note");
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
}
