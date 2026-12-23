//! Native Wayland/Linux file dialogs via XDG Desktop Portals (`ashpd`).

use std::path::PathBuf;

use ashpd::desktop::file_chooser::{FileFilter, OpenFileRequest, SaveFileRequest};

/// Decode a `file://` portal URI (including `%XX` percent-encoding) into a local `PathBuf`.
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
            let office_filter = FileFilter::new("Office Documents")
                .glob("*.docx")
                .glob("*.pptx")
                .glob("*.xlsx")
                .glob("*.odt")
                .glob("*.ods")
                .glob("*.csv");
            let img_filter = FileFilter::new("Images")
                .glob("*.png")
                .glob("*.jpg")
                .glob("*.jpeg")
                .glob("*.webp")
                .glob("*.tiff");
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

/// Open a native folder picker for pinning a workspace directory.
pub fn open_folder_dialog() -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let req = OpenFileRequest::default()
            .title("Pin Workspace Folder")
            .accept_label("Pin Folder")
            .directory(true)
            .send()
            .await
            .ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}

/// Open a native save-file dialog with a suggested filename.
pub fn save_file_dialog(title: &str, suggested_name: &str) -> Option<PathBuf> {
    futures_lite::future::block_on(async {
        let req = SaveFileRequest::default()
            .title(title)
            .accept_label("Save")
            .current_name(suggested_name)
            .send()
            .await
            .ok()?;
        let response = req.response().ok()?;
        let uri = response.uris().first()?;
        file_uri_to_path(uri)
    })
}
