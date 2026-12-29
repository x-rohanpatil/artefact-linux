//! Native file dialogs, external path launching, and system theme detection.
//!
//! - Linux: XDG Desktop Portals (`ashpd`), `dbus-send`, `xdg-open`, `gdbus`/`gsettings`.
//! - Windows / other platforms: `rfd` file dialogs, the `open` crate, and a safe theme fallback.

use std::path::PathBuf;

#[cfg(target_os = "linux")]
use ashpd::desktop::file_chooser::{FileFilter, OpenFileRequest, SaveFileRequest};

/// Decode a `file://` portal URI (including `%XX` percent-encoding) into a local `PathBuf`.
#[cfg(target_os = "linux")]
fn file_uri_to_path(uri: &ashpd::Uri) -> Option<PathBuf> {
    let raw = uri.as_str().strip_prefix("file://")?;
    // Strip optional `localhost` authority if present.
    let path_str = raw.strip_prefix("localhost").unwrap_or(raw);
    let bytes = path_str.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let val = u8::from_str_radix(hex, 16).ok()?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// Open a native file picker for documents (PDF, Office, Markdown, Images),
/// optionally starting inside `current_folder`.
#[cfg(target_os = "linux")]
pub fn open_document_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let doc_filter = FileFilter::new("Documents (PDF, Office, Markdown)")
                .glob("*.pdf")
                .glob("*.docx")
                .glob("*.doc")
                .glob("*.odt")
                .glob("*.rtf")
                .glob("*.pptx")
                .glob("*.ppt")
                .glob("*.xlsx")
                .glob("*.xlsb")
                .glob("*.xls")
                .glob("*.ods")
                .glob("*.csv")
                .glob("*.tsv")
                .glob("*.md")
                .glob("*.txt");
            let pdf_filter = FileFilter::new("PDF Documents").glob("*.pdf");
            let office_filter =
                FileFilter::new("Office Documents").glob("*.docx").glob("*.pptx").glob("*.xlsx").glob("*.odt").glob("*.ods").glob("*.csv");
            let img_filter = FileFilter::new("Images").glob("*.png").glob("*.jpg").glob("*.jpeg").glob("*.webp").glob("*.tiff");
            let all_filter = FileFilter::new("All Files").glob("*");

            OpenFileRequest::default()
                .title("Open Document")
                .accept_label("Open")
                .multiple(false)
                .filter(doc_filter)
                .filter(pdf_filter)
                .filter(office_filter)
                .filter(img_filter)
                .filter(all_filter)
        };

        let builder = match current_folder.filter(|p| p.is_dir()) {
            Some(folder) => {
                let canon = std::fs::canonicalize(&folder).unwrap_or(folder);
                make_req().current_folder(canon).unwrap_or_else(|_| make_req())
            }
            None => make_req(),
        };

        let req = builder.send().await.ok()?;

        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Open a native single-file picker for merging a Word / rich-text document into the open doc.
#[cfg(target_os = "linux")]
pub fn open_single_word_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let word_filter =
                FileFilter::new("Word & Text Documents").glob("*.docx").glob("*.doc").glob("*.odt").glob("*.rtf").glob("*.txt").glob("*.md");
            let all_filter = FileFilter::new("All Files").glob("*");
            OpenFileRequest::default().title("Select Document to Append").accept_label("Merge").multiple(false).filter(word_filter).filter(all_filter)
        };
        let builder = match current_folder.filter(|p| p.is_dir()) {
            Some(folder) => {
                let canon = std::fs::canonicalize(&folder).unwrap_or(folder);
                make_req().current_folder(canon).unwrap_or_else(|_| make_req())
            }
            None => make_req(),
        };
        let req = builder.send().await.ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Open a native single-file picker for appending a PDF / document during Merge.
#[cfg(target_os = "linux")]
pub fn open_single_pdf_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let pdf_filter = FileFilter::new("PDF & Office Documents")
                .glob("*.pdf")
                .glob("*.docx")
                .glob("*.pptx")
                .glob("*.xlsx")
                .glob("*.png")
                .glob("*.jpg")
                .glob("*.jpeg");
            let all_filter = FileFilter::new("All Files").glob("*");
            OpenFileRequest::default()
                .title("Select PDF to Merge With Current Document")
                .accept_label("Merge")
                .multiple(false)
                .filter(pdf_filter)
                .filter(all_filter)
        };
        let builder = match current_folder.filter(|p| p.is_dir()) {
            Some(folder) => {
                let canon = std::fs::canonicalize(&folder).unwrap_or(folder);
                make_req().current_folder(canon).unwrap_or_else(|_| make_req())
            }
            None => make_req(),
        };
        let req = builder.send().await.ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Open a native multi-file picker for merging PDFs.
#[cfg(target_os = "linux")]
pub fn open_multiple_pdfs_dialog(current_folder: Option<PathBuf>) -> Vec<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let pdf_filter = FileFilter::new("PDF Documents (*.pdf)").glob("*.pdf");
            let all_filter = FileFilter::new("All Files").glob("*");
            OpenFileRequest::default().title("Select PDFs to Merge").accept_label("Select").multiple(true).filter(pdf_filter).filter(all_filter)
        };
        let builder = match current_folder.filter(|p| p.is_dir()) {
            Some(folder) => {
                let canon = std::fs::canonicalize(&folder).unwrap_or(folder);
                make_req().current_folder(canon).unwrap_or_else(|_| make_req())
            }
            None => make_req(),
        };
        let Ok(req) = builder.send().await else {
            return Vec::new();
        };
        let Ok(response) = req.response() else {
            return Vec::new();
        };
        response.uris().iter().filter_map(file_uri_to_path).collect()
    })
}

/// Open a native multi-file picker for Images to PDF (PNG, JPEG, TIFF, GIF, BMP).
#[cfg(target_os = "linux")]
pub fn open_multiple_images_dialog(current_folder: Option<PathBuf>) -> Vec<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let img_filter = FileFilter::new("Images (PNG, JPEG, TIFF, GIF, BMP)")
                .glob("*.png")
                .glob("*.jpg")
                .glob("*.jpeg")
                .glob("*.tif")
                .glob("*.tiff")
                .glob("*.gif")
                .glob("*.bmp");
            let all_filter = FileFilter::new("All Files").glob("*");
            OpenFileRequest::default().title("Select Images for PDF").accept_label("Select").multiple(true).filter(img_filter).filter(all_filter)
        };
        let builder = match current_folder.filter(|p| p.is_dir()) {
            Some(folder) => {
                let canon = std::fs::canonicalize(&folder).unwrap_or(folder);
                make_req().current_folder(canon).unwrap_or_else(|_| make_req())
            }
            None => make_req(),
        };
        let Ok(req) = builder.send().await else {
            return Vec::new();
        };
        let Ok(response) = req.response() else {
            return Vec::new();
        };
        response.uris().iter().filter_map(file_uri_to_path).collect()
    })
}

/// Open a native single-file picker for convertible Office documents (.docx, .xlsx, .pptx, .rtf).
#[cfg(target_os = "linux")]
pub fn open_office_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let office_filter =
                FileFilter::new("Office Documents (.docx, .xlsx, .pptx, .rtf)").glob("*.docx").glob("*.xlsx").glob("*.pptx").glob("*.rtf");
            let all_filter = FileFilter::new("All Files").glob("*");
            OpenFileRequest::default().title("Select Office Document").accept_label("Select").multiple(false).filter(office_filter).filter(all_filter)
        };
        let builder = match current_folder.filter(|p| p.is_dir()) {
            Some(folder) => {
                let canon = std::fs::canonicalize(&folder).unwrap_or(folder);
                make_req().current_folder(canon).unwrap_or_else(|_| make_req())
            }
            None => make_req(),
        };
        let req = builder.send().await.ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Open a native image picker for importing a signature picture (PNG/JPEG/PDF).
#[cfg(target_os = "linux")]
pub fn open_signature_image_dialog() -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let img_filter = FileFilter::new("Signature Images (PNG, JPEG, PDF)").glob("*.png").glob("*.jpg").glob("*.jpeg").glob("*.pdf");
        let req = OpenFileRequest::default()
            .title("Select Signature Image")
            .accept_label("Use Signature")
            .multiple(false)
            .filter(img_filter)
            .send()
            .await
            .ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Open a native folder picker for pinning a workspace directory or choosing split output folder.
#[cfg(target_os = "linux")]
pub fn open_folder_dialog_titled(title: &str, accept: &str) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let req = OpenFileRequest::default().title(title).accept_label(accept).directory(true).send().await.ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Reveal or share a local document via the desktop FileManager1 DBus interface,
/// falling back to `xdg-open` on its parent folder when unavailable.
#[cfg(target_os = "linux")]
pub fn share_or_reveal_file(path: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Err("File no longer exists on disk".into());
    }
    let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut uri = String::from("file://");
    for byte in canon.to_string_lossy().as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                uri.push(*byte as char);
            }
            b => {
                uri.push('%');
                uri.push_str(&format!("{b:02X}"));
            }
        }
    }
    let dbus_ok = std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{uri}"),
            "string:",
        ])
        .status()
        .is_ok_and(|s| s.success());
    if dbus_ok {
        return Ok(());
    }
    let target = canon.parent().unwrap_or(canon.as_path());
    open_path_external(&target.to_string_lossy()).map_err(|e| format!("Could not open file manager: {e}"))
}

/// Launch a file or directory using the desktop's default handler (`xdg-open`).
#[cfg(target_os = "linux")]
pub fn open_path_external(path: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open").arg(path).spawn().map(|_| ()).map_err(|e| format!("Could not open path: {e}"))
}

/// Detect whether the desktop prefers a dark colour scheme via XDG Portal (`gdbus`),
/// `gsettings`, or environment variables. May block on desktop D-Bus; run on a worker thread.
#[cfg(target_os = "linux")]
pub fn detect_system_dark() -> bool {
    // 1. XDG Desktop Portal (works across KDE, GNOME, Hyprland, Sway, COSMIC)
    if let Ok(out) = std::process::Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "color-scheme",
        ])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if s.contains("uint32 1") {
                return true;
            }
            if s.contains("uint32 2") {
                return false;
            }
        }
    }
    // 2. gsettings color-scheme / gtk-theme fallback
    if let Ok(out) = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "color-scheme"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            if s.contains("prefer-dark") {
                return true;
            }
            if s.contains("prefer-light") {
                return false;
            }
        }
    }
    if let Ok(out) = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "gtk-theme"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            if s.contains("dark") {
                return true;
            }
        }
    }
    // 3. Lightweight environment variable hints
    detect_system_dark_env().unwrap_or(false)
}

/// Non-blocking environment variable fallback for system dark mode detection.
pub fn detect_system_dark_env() -> Option<bool> {
    if let Ok(t) = std::env::var("GTK_THEME") {
        if t.to_ascii_lowercase().contains("dark") {
            return Some(true);
        }
    }
    if let Ok(fgbg) = std::env::var("COLORFGBG") {
        if let Some(bg) = fgbg.rsplit(';').next().and_then(|v| v.trim().parse::<i32>().ok()) {
            if (0..8).contains(&bg) {
                return Some(true);
            }
        }
    }
    None
}

/// Open a native folder picker for pinning a workspace directory.
pub fn open_folder_dialog() -> Option<PathBuf> {
    open_folder_dialog_titled("Pin Workspace Folder", "Pin Folder")
}

/// Pick a writable default folder for Save/Export dialogs.
fn default_save_folder(preferred: Option<&std::path::Path>) -> Option<PathBuf> {
    if let Some(dir) = preferred.filter(|p| p.is_dir()) {
        if is_dir_writable(dir) {
            return Some(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        }
    }
    #[cfg(target_os = "linux")]
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    #[cfg(not(target_os = "linux"))]
    let home = dirs::home_dir()?;
    #[cfg(not(target_os = "linux"))]
    if let Some(docs) = dirs::document_dir() {
        if docs.is_dir() && is_dir_writable(&docs) {
            return Some(docs);
        }
    }
    let docs = home.join("Documents");
    if docs.is_dir() && is_dir_writable(&docs) {
        return Some(docs);
    }
    if home.is_dir() && is_dir_writable(&home) {
        return Some(home);
    }
    None
}

fn is_dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(format!(".{}-write-probe-{}", crate::models::APP_ID, std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Ensure a saved filename carries the requested extension when the user omits one.
pub fn ensure_extension(mut path: PathBuf, required_ext: Option<&str>) -> PathBuf {
    let Some(ext) = required_ext.map(|e| e.trim_start_matches('.')).filter(|e| !e.is_empty()) else {
        return path;
    };
    let has_ext = path.extension().and_then(|e| e.to_str()).is_some_and(|e| !e.is_empty());
    if !has_ext {
        let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
        name.push(".");
        name.push(ext);
        path.set_file_name(name);
    }
    path
}

/// Open a native save-file dialog with a suggested filename, writable default folder, and filter.
#[cfg(target_os = "linux")]
pub fn save_file_dialog(title: &str, suggested_name: &str, preferred_folder: Option<PathBuf>, extension: Option<&str>) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            let mut req = SaveFileRequest::default().title(title).accept_label("Save").current_name(suggested_name);
            if let Some(ext) = extension.map(|e| e.trim_start_matches('.')).filter(|e| !e.is_empty()) {
                let label = match ext {
                    "md" => "Markdown (*.md)",
                    "txt" => "Plain Text (*.txt)",
                    "pdf" => "PDF Document (*.pdf)",
                    "docx" => "Word Document (*.docx)",
                    "xlsx" => "Spreadsheet (*.xlsx)",
                    "json" => "Settings Backup (*.json)",
                    _ => "Document",
                };
                req = req.filter(FileFilter::new(label).glob(&format!("*.{ext}"))).filter(FileFilter::new("All Files").glob("*"));
            }
            req
        };

        let builder = match default_save_folder(preferred_folder.as_deref()) {
            Some(folder) => make_req().current_folder(folder).unwrap_or_else(|_| make_req()),
            None => make_req(),
        };

        let req = builder.send().await.ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        let raw_path = file_uri_to_path(uri)?;
        Some(ensure_extension(raw_path, extension))
    })
}

/// Open a native file picker for importing a JSON settings backup.
#[cfg(target_os = "linux")]
pub fn open_json_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let make_req = || {
            OpenFileRequest::default()
                .title("Import Settings Backup")
                .accept_label("Import")
                .filter(FileFilter::new("Settings Backup (*.json)").glob("*.json"))
                .filter(FileFilter::new("All Files").glob("*"))
        };
        let builder = match default_save_folder(current_folder.as_deref()) {
            Some(folder) => make_req().current_folder(folder).unwrap_or_else(|_| make_req()),
            None => make_req(),
        };
        let req = builder.send().await.ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

// ---- Non-Linux (Windows) implementations using `rfd` and `open` ----

#[cfg(not(target_os = "linux"))]
fn dialog_with_folder(title: &str, current_folder: Option<PathBuf>) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new().set_title(title);
    match current_folder.filter(|p| p.is_dir()) {
        Some(folder) => dialog.set_directory(folder),
        None => dialog,
    }
}

#[cfg(not(target_os = "linux"))]
fn filter_label_for_ext(ext: &str) -> &'static str {
    match ext {
        "md" => "Markdown (*.md)",
        "txt" => "Plain Text (*.txt)",
        "pdf" => "PDF Document (*.pdf)",
        "docx" => "Word Document (*.docx)",
        "xlsx" => "Spreadsheet (*.xlsx)",
        "json" => "Settings Backup (*.json)",
        _ => "Document",
    }
}

/// Open a native file picker for documents (PDF, Office, Markdown, Images),
/// optionally starting inside `current_folder`.
#[cfg(not(target_os = "linux"))]
pub fn open_document_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    dialog_with_folder("Open Document", current_folder)
        .add_filter(
            "Documents (PDF, Office, Markdown)",
            &["pdf", "docx", "doc", "odt", "rtf", "pptx", "ppt", "xlsx", "xlsb", "xls", "ods", "csv", "tsv", "md", "txt"],
        )
        .add_filter("PDF Documents", &["pdf"])
        .add_filter("Office Documents", &["docx", "pptx", "xlsx", "odt", "ods", "csv"])
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "tiff"])
        .add_filter("All Files", &["*"])
        .pick_file()
}

/// Open a native single-file picker for merging a Word / rich-text document into the open doc.
#[cfg(not(target_os = "linux"))]
pub fn open_single_word_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    dialog_with_folder("Select Document to Append", current_folder)
        .add_filter("Word & Text Documents", &["docx", "doc", "odt", "rtf", "txt", "md"])
        .add_filter("All Files", &["*"])
        .pick_file()
}

/// Open a native single-file picker for appending a PDF / document during Merge.
#[cfg(not(target_os = "linux"))]
pub fn open_single_pdf_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    dialog_with_folder("Select PDF to Merge With Current Document", current_folder)
        .add_filter("PDF & Office Documents", &["pdf", "docx", "pptx", "xlsx", "png", "jpg", "jpeg"])
        .add_filter("All Files", &["*"])
        .pick_file()
}

/// Open a native multi-file picker for merging PDFs.
#[cfg(not(target_os = "linux"))]
pub fn open_multiple_pdfs_dialog(current_folder: Option<PathBuf>) -> Vec<PathBuf> {
    dialog_with_folder("Select PDFs to Merge", current_folder)
        .add_filter("PDF Documents (*.pdf)", &["pdf"])
        .add_filter("All Files", &["*"])
        .pick_files()
        .unwrap_or_default()
}

/// Open a native multi-file picker for Images to PDF (PNG, JPEG, TIFF, GIF, BMP).
#[cfg(not(target_os = "linux"))]
pub fn open_multiple_images_dialog(current_folder: Option<PathBuf>) -> Vec<PathBuf> {
    dialog_with_folder("Select Images for PDF", current_folder)
        .add_filter("Images (PNG, JPEG, TIFF, GIF, BMP)", &["png", "jpg", "jpeg", "tif", "tiff", "gif", "bmp"])
        .add_filter("All Files", &["*"])
        .pick_files()
        .unwrap_or_default()
}

/// Open a native single-file picker for convertible Office documents (.docx, .xlsx, .pptx, .rtf).
#[cfg(not(target_os = "linux"))]
pub fn open_office_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    dialog_with_folder("Select Office Document", current_folder)
        .add_filter("Office Documents (.docx, .xlsx, .pptx, .rtf)", &["docx", "xlsx", "pptx", "rtf"])
        .add_filter("All Files", &["*"])
        .pick_file()
}

/// Open a native image picker for importing a signature picture (PNG/JPEG/PDF).
#[cfg(not(target_os = "linux"))]
pub fn open_signature_image_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Select Signature Image")
        .add_filter("Signature Images (PNG, JPEG, PDF)", &["png", "jpg", "jpeg", "pdf"])
        .pick_file()
}

/// Open a native folder picker for pinning a workspace directory or choosing split output folder.
#[cfg(not(target_os = "linux"))]
pub fn open_folder_dialog_titled(title: &str, _accept: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title).pick_folder()
}

/// Reveal a local document in the platform file manager, falling back to opening its parent folder.
#[cfg(not(target_os = "linux"))]
pub fn share_or_reveal_file(path: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Err("File no longer exists on disk".into());
    }
    #[cfg(target_os = "windows")]
    {
        let display = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let raw = display.to_string_lossy();
        let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let explorer_ok = std::process::Command::new("explorer.exe").arg(format!("/select,{clean}")).spawn().is_ok();
        if explorer_ok {
            return Ok(());
        }
    }
    let target = p.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(p);
    open_path_external(&target.to_string_lossy()).map_err(|e| format!("Could not open file manager: {e}"))
}

/// Launch a file or directory using the platform's default handler.
#[cfg(not(target_os = "linux"))]
pub fn open_path_external(path: &str) -> Result<(), String> {
    open::that_detached(path).map_err(|e| format!("Could not open path: {e}"))
}

/// Safe non-blocking fallback for system dark mode detection on non-Linux platforms.
#[cfg(not(target_os = "linux"))]
pub fn detect_system_dark() -> bool {
    detect_system_dark_env().unwrap_or(false)
}

/// Open a native save-file dialog with a suggested filename, writable default folder, and filter.
#[cfg(not(target_os = "linux"))]
pub fn save_file_dialog(title: &str, suggested_name: &str, preferred_folder: Option<PathBuf>, extension: Option<&str>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title(title).set_file_name(suggested_name);
    if let Some(folder) = default_save_folder(preferred_folder.as_deref()) {
        dialog = dialog.set_directory(folder);
    }
    if let Some(ext) = extension.map(|e| e.trim_start_matches('.')).filter(|e| !e.is_empty()) {
        dialog = dialog.add_filter(filter_label_for_ext(ext), &[ext]).add_filter("All Files", &["*"]);
    }
    dialog.save_file().map(|p| ensure_extension(p, extension))
}

/// Open a native file picker for importing a JSON settings backup.
#[cfg(not(target_os = "linux"))]
pub fn open_json_dialog(current_folder: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title("Import Settings Backup")
        .add_filter("Settings Backup (*.json)", &["json"])
        .add_filter("All Files", &["*"]);
    if let Some(folder) = default_save_folder(current_folder.as_deref()) {
        dialog = dialog.set_directory(folder);
    }
    dialog.pick_file()
}
