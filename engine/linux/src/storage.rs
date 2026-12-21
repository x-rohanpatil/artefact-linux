//! XDG-compliant local storage for Artefact Linux.
//!
//! - Config: `~/.config/artefact/settings.json`
//! - Data:   `~/.local/share/artefact/library.json`
//! - Cache:  `~/.cache/artefact/`
//!
//! Uses atomic temp-file + rename writes so crashes never corrupt user data.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::models::{AppSettings, CheckItem, LibraryData, Note};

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
        let config_dir = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from(".config"))
            .join("artefact");
        let data_dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from(".local/share"))
            .join("artefact");
        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from(".cache"))
            .join("artefact");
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
        match read_json::<LibraryData>(&self.library_file) {
            Some(lib) => lib,
            None => seed_welcome_library(),
        }
    }

    pub fn save_library(&self, library: &LibraryData) -> Result<(), String> {
        write_json_atomic(&self.library_file, library)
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

/// First-run welcome cards mirroring the Android desk's initial warmth.
fn seed_welcome_library() -> LibraryData {
    let welcome = Note::new_text(
        "Welcome to Artefact",
        "# Your quiet desktop desk\n\nOpen **PDF**, **Word** (.docx/.doc/.odt/.rtf), **PowerPoint** (.pptx/.ppt), **Excel** (.xlsx/.xlsb/.ods/.csv), or **Markdown** files directly with the native Rust core.\n\n- Press `Ctrl+O` to open a document\n- Press `Ctrl+F` to search inside any page\n- Press `Ctrl+S` to save edits\n- Press `Ctrl+Z` / `Ctrl+Shift+Z` to undo/redo\n\n> Everything runs locally on your machine with zero cloud or FFI overhead.",
    );
    let checklist = Note::new_list(
        "Quick start",
        vec![
            CheckItem::new("Open a PDF with Ctrl+O"),
            CheckItem::new("Try highlighting or adding a comment"),
            CheckItem::new("Explore Office files (.docx, .xlsx, .pptx)"),
            CheckItem::new("Switch Light / Dark Aurora in Settings"),
        ],
    );
    LibraryData {
        recents: Vec::new(),
        workspaces: Vec::new(),
        notes: vec![welcome, checklist],
        folders: Vec::new(),
    }
}
