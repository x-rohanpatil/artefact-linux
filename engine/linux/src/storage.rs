//! XDG-compliant local storage for Paperfall.
//!
//! - Config: `~/.config/paperfall/settings.json`
//! - Data:   `~/.local/share/paperfall/library.json`
//! - Cache:  `~/.cache/paperfall/`
//!
//! Uses atomic temp-file + rename writes so crashes never corrupt user data.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::models::{AppSettings, LibraryData, Note, SubTask, TaskItem, TaskList, APP_ID, APP_NAME};

const LEGACY_APP_ID: &str = "artefact";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub settings_file: PathBuf,
    pub library_file: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let config_root = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".config"));
        let data_root = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".local/share"));
        let cache_root = dirs::cache_dir().unwrap_or_else(|| PathBuf::from(".cache"));

        let config_dir = config_root.join(APP_ID);
        let data_dir = data_root.join(APP_ID);
        let cache_dir = cache_root.join(APP_ID);

        // One-time non-destructive copy from legacy Artefact directories on first run.
        copy_legacy_file(&config_root.join(LEGACY_APP_ID), &config_dir, "settings.json");
        copy_legacy_file(&data_root.join(LEGACY_APP_ID), &data_dir, "library.json");

        let _ = fs::create_dir_all(&config_dir);
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&cache_dir);
        Self {
            settings_file: config_dir.join("settings.json"),
            library_file: data_dir.join("library.json"),
            config_dir,
            data_dir,
            cache_dir,
        }
    }

    pub fn load_settings(&self) -> AppSettings {
        read_json(&self.settings_file).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), String> {
        write_json_atomic(&self.settings_file, settings)
    }

    pub fn load_library(&self) -> LibraryData {
        let mut lib = match read_json::<LibraryData>(&self.library_file) {
            Some(lib) => lib,
            None => seed_welcome_library(),
        };
        ensure_default_lists(&mut lib);
        lib
    }

    pub fn save_library(&self, library: &LibraryData) -> Result<(), String> {
        write_json_atomic(&self.library_file, library)
    }
}

fn copy_legacy_file(old_dir: &Path, new_dir: &Path, file_name: &str) {
    if new_dir.exists() || !old_dir.is_dir() {
        return;
    }
    let src = old_dir.join(file_name);
    if !src.is_file() {
        return;
    }
    if let Err(e) = fs::create_dir_all(new_dir) {
        log::warn!("Could not create {} for legacy migration: {e}", new_dir.display());
        return;
    }
    let dst = new_dir.join(file_name);
    if let Err(e) = fs::copy(&src, &dst) {
        log::warn!("Could not copy {} to {}: {e}", src.display(), dst.display());
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let parent = path.parent().ok_or("invalid path")?;
    fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    let json = serde_json::to_vec_pretty(value).map_err(|e| format!("serialize: {e}"))?;
    let tmp = parent.join(format!(
        ".{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("data")
    ));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("create tmp: {e}"))?;
        f.write_all(&json).map_err(|e| format!("write tmp: {e}"))?;
        f.sync_all().map_err(|e| format!("sync tmp: {e}"))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {}: {e}", path.display())
    })
}

fn ensure_default_lists(lib: &mut LibraryData) {
    if lib.task_lists.is_empty() {
        lib.task_lists = vec![
            TaskList::new("Personal", 0), // Sky
            TaskList::new("Work", 4),     // Grape
            TaskList::new("Study", 3),    // Mint
        ];
    }
    if lib.tags.is_empty() {
        lib.tags = vec!["Priority".into(), "Reading".into(), "Ideas".into()];
    }
}

/// First-run welcome notes, sticky wall cards, lists, and tasks.
fn seed_welcome_library() -> LibraryData {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let tomorrow = (chrono::Local::now() + chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();

    let personal = TaskList::new("Personal", 0);
    let work = TaskList::new("Work", 4);
    let study = TaskList::new("Study", 3);

    let mut t1 = TaskItem::new("Open a PDF and try Ctrl+scroll zoom", personal.id.clone(), today.clone());
    t1.description = "Zoom smoothly up to 500% anchored right under the cursor.".into();
    t1.tags = vec!["Reading".into()];
    t1.subtasks = vec![
        SubTask::new("Try Vertical Continuous mode"),
        SubTask::new("Switch to Horizontal with Ctrl+M"),
    ];

    let mut t2 = TaskItem::new("Pin your Downloads or project folder", work.id.clone(), today);
    t2.tags = vec!["Priority".into()];

    let mut t3 = TaskItem::new("Summarize key highlights into a note", study.id.clone(), tomorrow);
    t3.description = "Press Ctrl+F inside a document to find and highlight passages.".into();
    t3.tags = vec!["Reading".into(), "Ideas".into()];

    let welcome = Note::new_text(
        format!("Welcome to {APP_NAME}"),
        "Keep your reading notes, meeting outlines, and quick thoughts together in one local workspace.\n\nShortcuts to remember:\n- Ctrl+O to open a document\n- Ctrl+F to find inside any page\n- Ctrl+S to save your notes or edits\n- Ctrl+M to switch vertical and horizontal reading modes\n- F11 for fullscreen reading",
    );
    let s1 = Note::new_sticky(
        "Reading list",
        "Finish chapter 3 and highlight key quotes for weekend review.",
        1, // Butter
    );
    let s2 = Note::new_sticky(
        "Ideas",
        "Organize lecture PDFs by semester in pinned sidebar folders.",
        4, // Sky
    );
    let s3 = Note::new_sticky(
        "Reminders",
        "Switch between Light and Dark themes in Settings whenever the room dims.",
        3, // Sage
    );
    LibraryData {
        recents: Vec::new(),
        workspaces: Vec::new(),
        notes: vec![welcome, s1, s2, s3],
        folders: Vec::new(),
        tasks: vec![t1, t2, t3],
        task_lists: vec![personal, work, study],
        tags: vec!["Priority".into(), "Reading".into(), "Ideas".into()],
    }
}
