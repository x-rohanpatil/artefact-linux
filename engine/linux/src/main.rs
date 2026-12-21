//! Artefact Linux Desktop Application
//!
//! Native Wayland/Linux desktop frontend built with Slint + `ashpd` (XDG Desktop Portals),
//! linked directly to the Artefact Rust core (`artefact-mobile` / `pdfcraft-*` / WordCraft /
//! DeckCraft / GridCraft / LightCraft) with zero FFI overhead.

mod engine_bridge;
mod models;
mod portal;
mod render_util;
mod storage;
mod worker;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use artefact::{DocumentInfo, DocumentKind, SheetInfo};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, Image, ModelRc, Timer, TimerMode, VecModel, Weak};

struct UiContext {
    ui_weak: Weak<MainWindow>,
    state: Rc<RefCell<AppState>>,
    engine: Arc<EngineBridge>,
    worker: Arc<WorkerPool>,
    req_counter: Arc<AtomicU64>,
}

thread_local! {
    static UI_CTX: RefCell<Option<UiContext>> = const { RefCell::new(None) };
}

use crate::engine_bridge::EngineBridge;
use crate::models::{AppSettings, CheckItem, LibraryData, Note, NoteKind, PinnedWorkspace, RecentFile, ThemeChoice};
use crate::render_util::{col_label, file_kind_badge, format_date_ms, format_relative_ms, format_size, to_slint_image};
use crate::storage::AppPaths;
use crate::worker::{WorkerEvent, WorkerJob, WorkerPool};

slint::include_modules!();

struct AppState {
    paths: AppPaths,
    settings: AppSettings,
    library: LibraryData,
    thumbs: HashMap<String, Image>,
    active_doc: Option<DocumentInfo>,
    active_doc_path: Option<String>,
    pending_password_path: Option<String>,
    current_page: u32,
    zoom_pct: i32,
    zoom_f: f32,
    zoom_render_pending: bool,
    zoom_render_timer: Timer,
    scroll_target_x: f32,
    scroll_target_y: f32,
    scroll_last_x: f32,
    scroll_last_y: f32,
    scroll_min_x: f32,
    scroll_min_y: f32,
    last_viewport_w: f32,
    last_viewport_h: f32,
    scroll_active: bool,
    scroll_timer: Timer,
    active_sheet: u32,
    sheets: Vec<SheetInfo>,
    selected_row: u32,
    selected_col: u32,
    active_note_id: Option<String>,
    desk_filter: i32,
    desk_search: String,
    last_page_text: String,
    toast_timer: Timer,
}

fn kind_id(kind: DocumentKind) -> i32 {
    match kind {
        DocumentKind::Pdf => 0,
        DocumentKind::Word => 1,
        DocumentKind::Slides => 2,
        DocumentKind::Sheets => 3,
    }
}

fn resolve_dark(choice: ThemeChoice) -> bool {
    match choice {
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
        ThemeChoice::System => detect_system_dark(),
    }
}

fn detect_system_dark() -> bool {
    // Check GTK_THEME or COLORFGBG as lightweight hint; default light if unknown.
    if let Ok(t) = std::env::var("GTK_THEME") {
        if t.to_ascii_lowercase().contains("dark") {
            return true;
        }
    }
    false
}

fn show_toast(ui: &MainWindow, state: &mut AppState, text: impl Into<String>, error: bool) {
    ui.set_toast_text(text.into().into());
    ui.set_toast_error(error);
    ui.set_toast_visible(true);
    let weak = ui.as_weak();
    state.toast_timer.start(TimerMode::SingleShot, Duration::from_millis(3200), move || {
        if let Some(w) = weak.upgrade() {
            w.set_toast_visible(false);
        }
    });
}

fn sync_workspaces(ui: &MainWindow, state: &AppState) {
    let rows: Vec<WorkspaceRow> = state
        .library
        .workspaces
        .iter()
        .map(|w| WorkspaceRow {
            id: w.id.clone().into(),
            name: w.name.clone().into(),
            path: w.path.clone().into(),
        })
        .collect();
    ui.set_workspaces(ModelRc::new(VecModel::from(rows)));
}

fn sync_dashboard(ui: &MainWindow, state: &AppState) {
    let q = state.desk_search.trim().to_ascii_lowercase();
    let recents: Vec<RecentCardData> = state
        .library
        .recents
        .iter()
        .filter(|r| {
            let matches_filter = match state.desk_filter {
                1 => r.kind == "PDF",
                2 => matches!(
                    r.kind.as_str(),
                    "DOCX" | "DOC" | "ODT" | "RTF" | "PPTX" | "PPT" | "XLSX" | "XLSB" | "XLS" | "ODS" | "CSV" | "TSV"
                ),
                _ => true,
            };
            let matches_q = q.is_empty() || r.name.to_ascii_lowercase().contains(&q);
            matches_filter && matches_q
        })
        .map(|r| {
            let thumb = state.thumbs.get(&r.path);
            RecentCardData {
                path: r.path.clone().into(),
                name: r.name.clone().into(),
                kind: r.kind.clone().into(),
                when_label: format_relative_ms(r.last_opened).into(),
                size_label: format_size(r.size_bytes).into(),
                pages_label: if r.page_count > 0 {
                    format!("{} page{}", r.page_count, if r.page_count == 1 { "" } else { "s" }).into()
                } else {
                    "".into()
                },
                pinned: r.pinned,
                has_thumb: thumb.is_some(),
                thumb: thumb.cloned().unwrap_or_default(),
            }
        })
        .collect();
    ui.set_recents(ModelRc::new(VecModel::from(recents)));

    let desk_notes: Vec<NoteCardData> = state
        .library
        .notes
        .iter()
        .filter(|n| {
            let matches_filter = match state.desk_filter {
                3 => n.kind == NoteKind::Text,
                4 => n.kind == NoteKind::List,
                _ => true,
            };
            let matches_q = q.is_empty()
                || n.title.to_ascii_lowercase().contains(&q)
                || n.body.to_ascii_lowercase().contains(&q);
            matches_filter && matches_q
        })
        .map(|n| NoteCardData {
            id: n.id.clone().into(),
            title: n.title.clone().into(),
            summary: n.summary().into(),
            date_label: format_date_ms(n.updated).into(),
            is_list: n.kind == NoteKind::List,
            pinned: n.pinned,
        })
        .collect();
    ui.set_desk_notes(ModelRc::new(VecModel::from(desk_notes)));
}

fn sync_notes_list(ui: &MainWindow, state: &AppState) {
    let items: Vec<NoteListItem> = state
        .library
        .notes
        .iter()
        .map(|n| NoteListItem {
            id: n.id.clone().into(),
            title: n.title.clone().into(),
            summary: n.summary().into(),
            date_label: format_date_ms(n.updated).into(),
            is_list: n.kind == NoteKind::List,
            pinned: n.pinned,
        })
        .collect();
    ui.set_notes_list(ModelRc::new(VecModel::from(items)));
}

fn build_md_preview(engine: &EngineBridge, source: &str) -> Vec<MdPreviewBlock> {
    engine
        .parse_markdown(source)
        .into_iter()
        .map(|b| MdPreviewBlock {
            kind: b.kind.into(),
            text: b.text.into(),
            is_task: b.is_task,
            checked: b.checked,
        })
        .collect()
}

fn sync_active_note(ui: &MainWindow, state: &AppState, engine: &EngineBridge) {
    let Some(id) = state.active_note_id.as_deref() else {
        ui.set_active_note_id("".into());
        return;
    };
    let Some(note) = state.library.notes.iter().find(|n| n.id == id) else {
        ui.set_active_note_id("".into());
        return;
    };
    ui.set_active_note_id(note.id.clone().into());
    ui.set_active_note_title(note.title.clone().into());
    ui.set_active_note_body(note.body.clone().into());
    ui.set_active_note_is_list(note.kind == NoteKind::List);
    ui.set_active_note_pinned(note.pinned);
    ui.set_archived_count(note.archived.len() as i32);

    let checks: Vec<CheckItemRow> = note
        .items
        .iter()
        .map(|ci| CheckItemRow {
            id: ci.id.clone().into(),
            text: ci.text.clone().into(),
            done: ci.done,
        })
        .collect();
    ui.set_check_items(ModelRc::new(VecModel::from(checks)));

    if note.kind == NoteKind::Text {
        let blocks = build_md_preview(engine, &note.body);
        ui.set_md_blocks(ModelRc::new(VecModel::from(blocks)));
    } else {
        ui.set_md_blocks(ModelRc::new(VecModel::from(Vec::<MdPreviewBlock>::new())));
    }
}

fn sync_doc_meta(ui: &MainWindow, info: &DocumentInfo) {
    ui.set_doc_open(true);
    ui.set_doc_name(info.name.clone().into());
    ui.set_doc_kind(file_kind_badge(&info.name).into());
    ui.set_doc_kind_id(kind_id(info.kind));
    ui.set_doc_dirty(info.dirty);
    ui.set_can_undo(info.undo.is_some());
    ui.set_can_redo(info.redo.is_some());
    ui.set_doc_title(info.title.clone().unwrap_or_default().into());
    ui.set_doc_author(info.author.clone().unwrap_or_default().into());
    ui.set_doc_size(format_size(info.file_size).into());
    ui.set_doc_version(info.pdf_version.clone().into());
    ui.set_doc_encrypted(info.encrypted);
    ui.set_page_count(info.pages.len() as i32);
}

fn sync_outline_and_comments(
    ui: &MainWindow,
    outline: &[artefact::OutlineEntry],
    comments: &[artefact::CommentInfo],
) {
    let ol: Vec<OutlineRow> = outline
        .iter()
        .map(|e| OutlineRow {
            title: e.title.clone().into(),
            level: e.level as i32,
            page: e.page.map(|p| p as i32).unwrap_or(-1),
        })
        .collect();
    ui.set_outline(ModelRc::new(VecModel::from(ol)));

    let cm: Vec<CommentRow> = comments
        .iter()
        .map(|c| CommentRow {
            page: c.page as i32,
            index: c.index as i32,
            kind: c.kind.clone().into(),
            author: c.author.clone().unwrap_or_default().into(),
            contents: c.contents.clone().unwrap_or_default().into(),
        })
        .collect();
    ui.set_comments(ModelRc::new(VecModel::from(cm)));
}

fn request_current_page_render(
    ui: &MainWindow,
    state: &AppState,
    worker: &WorkerPool,
    req_counter: &AtomicU64,
) {
    let Some(doc) = state.active_doc.as_ref() else {
        return;
    };
    if doc.kind == DocumentKind::Sheets {
        worker.send(WorkerJob::LoadSheet {
            doc_id: doc.id,
            sheet: state.active_sheet,
            rows: 60,
            cols: 20,
        });
        return;
    }
    let req_id = req_counter.fetch_add(1, Ordering::Relaxed) + 1;
    let scale = (state.zoom_pct as f32 / 100.0) * 1.5;
    ui.set_rendering(true);
    ui.set_current_page(state.current_page as i32);
    ui.set_zoom_pct(state.zoom_pct);
    worker.send(WorkerJob::RenderPage {
        doc_id: doc.id,
        page: state.current_page,
        scale,
        request_id: req_id,
        kind: doc.kind,
    });
}

fn record_recent(state: &mut AppState, info: &DocumentInfo, path: &str) {
    let existing_pin = state
        .library
        .recents
        .iter()
        .find(|r| r.path == path)
        .map(|r| r.pinned)
        .unwrap_or(false);
    state.library.recents.retain(|r| r.path != path);
    state.library.recents.insert(
        0,
        RecentFile {
            path: path.to_string(),
            name: info.name.clone(),
            kind: file_kind_badge(&info.name).into(),
            last_opened: chrono::Utc::now().timestamp_millis(),
            size_bytes: info.file_size,
            page_count: info.pages.len() as u32,
            last_page: 0,
            pinned: existing_pin,
        },
    );
    state.library.recents.sort_by_key(|r| (!r.pinned, -r.last_opened));
    state.library.recents.truncate(40);
    let _ = state.paths.save_library(&state.library);
}

fn copy_to_clipboard(text: &str) -> bool {
    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text.to_string()))
        .is_ok()
}

fn handle_worker_event(
    ui_weak: &Weak<MainWindow>,
    state: &Rc<RefCell<AppState>>,
    engine: &Arc<EngineBridge>,
    worker: &Arc<WorkerPool>,
    req_counter: &Arc<AtomicU64>,
    ev: WorkerEvent,
) {
    let Some(ui) = ui_weak.upgrade() else {
        return;
    };
    let mut st = state.borrow_mut();

    match ev {
        WorkerEvent::DialogPickedFile(path) => {
            if let Ok(abs) = std::fs::canonicalize(&path).or_else(|_| Ok::<PathBuf, ()>(path)) {
                let p = abs.to_string_lossy().into_owned();
                worker.send(WorkerJob::OpenFile { path: p, password: None });
            }
        }
        WorkerEvent::DialogPickedFolder(path) => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let p = path.to_string_lossy().into_owned();
            if !st.library.workspaces.iter().any(|w| w.path == p) {
                st.library.workspaces.push(PinnedWorkspace::new(name.clone(), p));
                let _ = st.paths.save_library(&st.library);
                sync_workspaces(&ui, &st);
                show_toast(&ui, &mut st, format!("Pinned workspace: {name}"), false);
            }
        }
        WorkerEvent::OpenNeedsPassword { path, wrong } => {
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            st.pending_password_path = Some(path);
            ui.set_password_file_name(name.into());
            ui.set_password_wrong(wrong);
            ui.set_password_input("".into());
            ui.set_password_modal_open(true);
        }
        WorkerEvent::OpenFailed { path: _, error } => {
            show_toast(&ui, &mut st, format!("Could not open file: {error}"), true);
        }
        WorkerEvent::FileOpened {
            info,
            outline,
            comments,
            sheets,
            export_formats: _,
        } => {
            // Apply reading night mode if enabled for PDFs
            if info.kind == DocumentKind::Pdf && st.settings.reading_night_mode {
                let _ = engine.set_reading_mode(info.id, "white-on-black");
            }
            let path = info.path.clone().unwrap_or_default();
            if !path.is_empty() {
                record_recent(&mut st, &info, &path);
                worker.send(WorkerJob::RenderThumbnail {
                    path: path.clone(),
                    max_side: 320,
                });
            }
            st.active_doc_path = Some(path);
            st.current_page = 0;
            st.zoom_pct = st.settings.default_zoom_pct;
            st.zoom_f = st.zoom_pct as f32;
            st.zoom_render_pending = false;
            st.zoom_render_timer.stop();
            st.scroll_active = false;
            st.scroll_timer.stop();
            st.scroll_target_x = 0.0;
            st.scroll_target_y = 0.0;
            st.scroll_last_x = 0.0;
            st.scroll_last_y = 0.0;
            st.active_sheet = 0;
            st.sheets = sheets.clone();
            st.active_doc = Some(info.clone());

            sync_doc_meta(&ui, &info);
            sync_outline_and_comments(&ui, &outline, &comments);
            sync_dashboard(&ui, &st);
            ui.set_search_hits(ModelRc::new(VecModel::from(Vec::<SearchHitRow>::new())));
            ui.set_search_query("".into());
            ui.set_active_tab(1);
            ui.set_has_page_image(false);
            ui.set_doc_content_x(0.0);
            ui.set_doc_content_y(0.0);

            let sheet_tabs: Vec<SheetTabRow> = sheets
                .iter()
                .enumerate()
                .map(|(i, s)| SheetTabRow {
                    index: i as i32,
                    name: s.name.clone().into(),
                })
                .collect();
            ui.set_sheet_tabs(ModelRc::new(VecModel::from(sheet_tabs)));
            ui.set_active_sheet(0);

            request_current_page_render(&ui, &st, worker, req_counter);
        }
        WorkerEvent::PageRendered {
            doc_id,
            page: _,
            request_id,
            image,
            page_text,
            slide_notes,
        } => {
            let latest = req_counter.load(Ordering::Relaxed);
            if request_id < latest && ui.get_has_page_image() {
                return;
            }
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) {
                return;
            }
            if !st.zoom_render_pending {
                let display_w = (image.width as f32 / 1.5).max(160.0);
                let display_h = (image.height as f32 / 1.5).max(160.0);
                ui.set_page_display_w(display_w);
                ui.set_page_display_h(display_h);
            }
            ui.set_page_image(to_slint_image(image));
            ui.set_has_page_image(true);
            ui.set_rendering(false);
            ui.set_page_text(page_text.clone().into());
            ui.set_slide_notes(slide_notes.into());
            st.last_page_text = page_text;
        }
        WorkerEvent::PageRenderFailed { error, .. } => {
            ui.set_rendering(false);
            show_toast(&ui, &mut st, format!("Render failed: {error}"), true);
        }
        WorkerEvent::ThumbnailReady { path, image } => {
            st.thumbs.insert(path, to_slint_image(image));
            sync_dashboard(&ui, &st);
        }
        WorkerEvent::SheetLoaded {
            doc_id,
            sheet,
            info: _,
            axes,
            cells,
        } => {
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) {
                return;
            }
            let nrows = axes.row_heights.len().max(1);
            let ncols = axes.col_widths.len().max(1);
            let mut cell_map: HashMap<(u32, u32), &artefact::CellView> = HashMap::new();
            for c in &cells {
                cell_map.insert((c.row, c.col), c);
            }
            let cols: Vec<GridColHeader> = (0..ncols)
                .map(|c| GridColHeader {
                    index: c as i32,
                    label: col_label(c as u32).into(),
                })
                .collect();
            let rows: Vec<GridRowData> = (0..nrows)
                .map(|r| {
                    let row_cells: Vec<GridCellData> = (0..ncols)
                        .map(|c| {
                            let cv = cell_map.get(&(r as u32, c as u32));
                            GridCellData {
                                row: r as i32,
                                col: c as i32,
                                text: cv.map(|v| v.text.clone()).unwrap_or_default().into(),
                                bold: cv.map(|v| v.bold).unwrap_or(false),
                            }
                        })
                        .collect();
                    GridRowData {
                        row_index: r as i32,
                        label: (r + 1).to_string().into(),
                        cells: ModelRc::new(VecModel::from(row_cells)),
                    }
                })
                .collect();
            ui.set_grid_cols(ModelRc::new(VecModel::from(cols)));
            ui.set_grid_rows(ModelRc::new(VecModel::from(rows)));
            ui.set_active_sheet(sheet as i32);
            ui.set_selected_cell_ref(format!("{}{}", col_label(st.selected_col), st.selected_row + 1).into());
            if let Ok(val) = engine.sheet_input(doc_id, sheet, st.selected_row, st.selected_col) {
                ui.set_formula_text(val.into());
            }
        }
        WorkerEvent::SearchFinished { doc_id, query: _, hits } => {
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) {
                return;
            }
            let rows: Vec<SearchHitRow> = hits
                .into_iter()
                .map(|h| {
                    let r = h.rects;
                    SearchHitRow {
                        page: h.range.page as i32,
                        context: h.context.into(),
                        x0: r.first().copied().unwrap_or(0.0),
                        y0: r.get(1).copied().unwrap_or(0.0),
                        x1: r.get(2).copied().unwrap_or(0.0),
                        y1: r.get(3).copied().unwrap_or(0.0),
                    }
                })
                .collect();
            ui.set_search_hits(ModelRc::new(VecModel::from(rows)));
        }
        WorkerEvent::DocRefreshed {
            info,
            outline,
            comments,
        } => {
            if st.active_doc.as_ref().map(|d| d.id) == Some(info.id) {
                sync_doc_meta(&ui, &info);
                sync_outline_and_comments(&ui, &outline, &comments);
                st.active_doc = Some(info);
            }
        }
        WorkerEvent::Saved {
            doc_id,
            path,
            message,
        } => {
            show_toast(&ui, &mut st, message, false);
            if let Ok(info) = engine.document(doc_id) {
                sync_doc_meta(&ui, &info);
                st.active_doc = Some(info);
                st.active_doc_path = Some(path);
            }
        }
        WorkerEvent::Exported { message, .. } => {
            show_toast(&ui, &mut st, message, false);
        }
        WorkerEvent::Error { message } => {
            show_toast(&ui, &mut st, message, true);
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    artefact::init_logging();

    let paths = AppPaths::resolve();
    let settings = paths.load_settings();
    let library = paths.load_library();
    let engine = Arc::new(EngineBridge::new());
    let req_counter = Arc::new(AtomicU64::new(0));

    let ui = MainWindow::new()?;
    let ui_weak = ui.as_weak();

    // Initialize UI properties from persisted XDG settings
    let dark = resolve_dark(settings.theme);
    ui.set_dark_mode(dark);
    ui.set_theme_choice(settings.theme.as_index());
    ui.set_clean_appearance(settings.clean_appearance);
    ui.set_toolbar_labels(settings.toolbar_labels);
    ui.set_system_font(settings.system_font);
    ui.set_reading_night_mode(settings.reading_night_mode);
    ui.set_default_zoom_pct(settings.default_zoom_pct);
    ui.set_author_name(settings.author_name.clone().into());
    ui.set_sidebar_collapsed(settings.sidebar_collapsed);
    ui.set_engine_version(engine.version().into());
    ui.set_tool_count(engine.tools().len() as i32);
    ui.set_config_path(paths.config_dir.display().to_string().into());
    ui.set_data_path(paths.data_dir.display().to_string().into());

    let state = Rc::new(RefCell::new(AppState {
        paths,
        settings,
        library,
        thumbs: HashMap::new(),
        active_doc: None,
        active_doc_path: None,
        pending_password_path: None,
        current_page: 0,
        zoom_pct: 100,
        zoom_f: 100.0,
        zoom_render_pending: false,
        zoom_render_timer: Timer::default(),
        scroll_target_x: 0.0,
        scroll_target_y: 0.0,
        scroll_last_x: 0.0,
        scroll_last_y: 0.0,
        scroll_min_x: 0.0,
        scroll_min_y: 0.0,
        last_viewport_w: 900.0,
        last_viewport_h: 700.0,
        scroll_active: false,
        scroll_timer: Timer::default(),
        active_sheet: 0,
        sheets: Vec::new(),
        selected_row: 0,
        selected_col: 0,
        active_note_id: None,
        desk_filter: 0,
        desk_search: String::new(),
        last_page_text: String::new(),
        toast_timer: Timer::default(),
    }));

    // Select first note by default if present
    {
        let mut st = state.borrow_mut();
        st.active_note_id = st.library.notes.first().map(|n| n.id.clone());
        st.zoom_pct = st.settings.default_zoom_pct;
        st.zoom_f = st.zoom_pct as f32;
        sync_workspaces(&ui, &st);
        sync_dashboard(&ui, &st);
        sync_notes_list(&ui, &st);
        sync_active_note(&ui, &st, &engine);
    }

    // Worker pool communicating back to Slint UI thread via invoke_from_event_loop + thread_local! UI_CTX
    let worker = Arc::new(WorkerPool::spawn(engine.clone(), move |ev| {
        let _ = slint::invoke_from_event_loop(move || {
            UI_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    handle_worker_event(
                        &ctx.ui_weak,
                        &ctx.state,
                        &ctx.engine,
                        &ctx.worker,
                        &ctx.req_counter,
                        ev,
                    );
                }
            });
        });
    }));
    UI_CTX.with(|slot| {
        *slot.borrow_mut() = Some(UiContext {
            ui_weak: ui_weak.clone(),
            state: state.clone(),
            engine: engine.clone(),
            worker: worker.clone(),
            req_counter: req_counter.clone(),
        });
    });

    // Queue thumbnails for existing recent files
    for r in state.borrow().library.recents.iter().take(12) {
        if std::path::Path::new(&r.path).is_file() {
            worker.send(WorkerJob::RenderThumbnail {
                path: r.path.clone(),
                max_side: 320,
            });
        }
    }

    // CLI file argument: `artefact-linux path/to/file.pdf`
    if let Some(arg) = std::env::args().nth(1) {
        let p = PathBuf::from(&arg);
        if p.is_file() {
            if let Ok(abs) = std::fs::canonicalize(&p) {
                worker.send(WorkerJob::OpenFile {
                    path: abs.to_string_lossy().into_owned(),
                    password: None,
                });
            }
        }
    }

    // ---- Shell & Dialog Callbacks ----
    {
        let w = worker.clone();
        ui.on_open_file_dialog(move || w.send(WorkerJob::PickOpenDocument));
    }
    {
        let w = worker.clone();
        ui.on_open_file_path(move |p| {
            w.send(WorkerJob::OpenFile {
                path: p.to_string(),
                password: None,
            });
        });
    }
    {
        let w = worker.clone();
        ui.on_pin_workspace_dialog(move || w.send(WorkerJob::PickFolder));
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_sidebar(move || {
            let mut s = st.borrow_mut();
            s.settings.sidebar_collapsed = !s.settings.sidebar_collapsed;
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_sidebar_collapsed(s.settings.sidebar_collapsed);
            }
        });
    }
    {
        let ui_w = ui_weak.clone();
        ui.on_toggle_fullscreen(move || {
            if let Some(u) = ui_w.upgrade() {
                let next = !u.get_is_fullscreen();
                u.window().set_fullscreen(next);
                u.set_is_fullscreen(next);
            }
        });
    }
    {
        let ui_w = ui_weak.clone();
        ui.on_exit_fullscreen(move || {
            if let Some(u) = ui_w.upgrade() {
                u.window().set_fullscreen(false);
                u.set_is_fullscreen(false);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_theme(move || {
            let mut s = st.borrow_mut();
            let now_dark = !resolve_dark(s.settings.theme);
            s.settings.theme = if now_dark { ThemeChoice::Dark } else { ThemeChoice::Light };
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_dark_mode(now_dark);
                u.set_theme_choice(s.settings.theme.as_index());
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_theme_changed(move |idx| {
            let mut s = st.borrow_mut();
            s.settings.theme = ThemeChoice::from_index(idx);
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_dark_mode(resolve_dark(s.settings.theme));
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_clean_toggled(move |v| {
            let mut s = st.borrow_mut();
            s.settings.clean_appearance = v;
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_clean_appearance(v);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_labels_toggled(move |v| {
            let mut s = st.borrow_mut();
            s.settings.toolbar_labels = v;
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_toolbar_labels(v);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_font_toggled(move |v| {
            let mut s = st.borrow_mut();
            s.settings.system_font = v;
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_system_font(v);
            }
        });
    }
    {
        let st = state.clone();
        ui.on_night_toggled(move |v| {
            let mut s = st.borrow_mut();
            s.settings.reading_night_mode = v;
            let _ = s.paths.save_settings(&s.settings);
        });
    }
    {
        let st = state.clone();
        ui.on_zoom_default_changed(move |z| {
            let mut s = st.borrow_mut();
            s.settings.default_zoom_pct = z;
            let _ = s.paths.save_settings(&s.settings);
        });
    }
    {
        let st = state.clone();
        ui.on_author_changed(move |a| {
            let mut s = st.borrow_mut();
            s.settings.author_name = a.to_string();
            let _ = s.paths.save_settings(&s.settings);
        });
    }

    // ---- Password Modal ----
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_submit_password(move |pw| {
            if let Some(path) = st.borrow_mut().pending_password_path.take() {
                if let Some(u) = ui_w.upgrade() {
                    u.set_password_modal_open(false);
                }
                w.send(WorkerJob::OpenFile {
                    path,
                    password: Some(pw.to_string()),
                });
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_cancel_password(move || {
            st.borrow_mut().pending_password_path = None;
            if let Some(u) = ui_w.upgrade() {
                u.set_password_modal_open(false);
            }
        });
    }

    // ---- Dashboard Callbacks ----
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_filter_changed(move |idx| {
            let mut s = st.borrow_mut();
            s.desk_filter = idx;
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_desk_search_changed(move |q| {
            let mut s = st.borrow_mut();
            s.desk_search = q.to_string();
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_pin_recent(move |p| {
            let mut s = st.borrow_mut();
            if let Some(r) = s.library.recents.iter_mut().find(|r| r.path == p.as_str()) {
                r.pinned = !r.pinned;
            }
            s.library.recents.sort_by_key(|r| (!r.pinned, -r.last_opened));
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_remove_recent(move |p| {
            let mut s = st.borrow_mut();
            s.library.recents.retain(|r| r.path != p.as_str());
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }

    // ---- Notes & Checklists Callbacks ----
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_new_note(move || {
            let mut s = st.borrow_mut();
            let note = Note::new_text("Untitled Note", "");
            let id = note.id.clone();
            s.library.notes.insert(0, note);
            s.active_note_id = Some(id);
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
                sync_notes_list(&u, &s);
                sync_active_note(&u, &s, &eng);
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_new_checklist(move || {
            let mut s = st.borrow_mut();
            let note = Note::new_list("Untitled List", vec![CheckItem::new("First task")]);
            let id = note.id.clone();
            s.library.notes.insert(0, note);
            s.active_note_id = Some(id);
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
                sync_notes_list(&u, &s);
                sync_active_note(&u, &s, &eng);
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_open_note(move |id| {
            let mut s = st.borrow_mut();
            s.active_note_id = Some(id.to_string());
            if let Some(u) = ui_w.upgrade() {
                sync_active_note(&u, &s, &eng);
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_title_changed(move |t| {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.title = t.to_string();
                    n.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_body_changed(move |b| {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.body = b.to_string();
                    n.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    let blocks = build_md_preview(&eng, b.as_str());
                    u.set_md_blocks(ModelRc::new(VecModel::from(blocks)));
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_toggle_pin(move || {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.pinned = !n.pinned;
                    n.touch();
                }
                s.library.notes.sort_by_key(|n| (!n.pinned, -n.updated));
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                    sync_active_note(&u, &s, &eng);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_delete(move || {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.take() {
                s.library.notes.retain(|n| n.id != id);
                s.active_note_id = s.library.notes.first().map(|n| n.id.clone());
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                    sync_active_note(&u, &s, &eng);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_add_check(move |text| {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.items.push(CheckItem::new(text.to_string()));
                    n.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                    sync_active_note(&u, &s, &eng);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_toggle_check(move |cid| {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    if let Some(item) = n.items.iter_mut().find(|i| i.id == cid.as_str()) {
                        item.toggle();
                    }
                    n.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                    sync_active_note(&u, &s, &eng);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_delete_check(move |cid| {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.items.retain(|i| i.id != cid.as_str());
                    n.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                    sync_active_note(&u, &s, &eng);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_archive_done(move || {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.archive_completed();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_list(&u, &s);
                    sync_active_note(&u, &s, &eng);
                }
            }
        });
    }

    // ---- Viewer Navigation & Zoom ----
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_prev_page(move || {
            let mut s = st.borrow_mut();
            if s.current_page > 0 {
                s.current_page -= 1;
                if let Some(u) = ui_w.upgrade() {
                    request_current_page_render(&u, &s, &w, &rc);
                }
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_next_page(move || {
            let mut s = st.borrow_mut();
            let max = s.active_doc.as_ref().map(|d| d.pages.len()).unwrap_or(0) as u32;
            if s.current_page + 1 < max {
                s.current_page += 1;
                if let Some(u) = ui_w.upgrade() {
                    request_current_page_render(&u, &s, &w, &rc);
                }
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_goto_page(move |p| {
            let mut s = st.borrow_mut();
            let max = s.active_doc.as_ref().map(|d| d.pages.len()).unwrap_or(0) as u32;
            if p >= 0 && (p as u32) < max {
                s.current_page = p as u32;
                if let Some(u) = ui_w.upgrade() {
                    request_current_page_render(&u, &s, &w, &rc);
                }
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_in(move || {
            let mut s = st.borrow_mut();
            s.zoom_pct = (s.zoom_pct + 20).min(300);
            s.zoom_f = s.zoom_pct as f32;
            s.zoom_render_pending = false;
            s.zoom_render_timer.stop();
            if let Some(u) = ui_w.upgrade() {
                request_current_page_render(&u, &s, &w, &rc);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_out(move || {
            let mut s = st.borrow_mut();
            s.zoom_pct = (s.zoom_pct - 20).max(40);
            s.zoom_f = s.zoom_pct as f32;
            s.zoom_render_pending = false;
            s.zoom_render_timer.stop();
            if let Some(u) = ui_w.upgrade() {
                request_current_page_render(&u, &s, &w, &rc);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_reset(move || {
            let mut s = st.borrow_mut();
            s.zoom_pct = s.settings.default_zoom_pct;
            s.zoom_f = s.zoom_pct as f32;
            s.zoom_render_pending = false;
            s.zoom_render_timer.stop();
            if let Some(u) = ui_w.upgrade() {
                request_current_page_render(&u, &s, &w, &rc);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_at(move |delta_y, mouse_cx, mouse_cy, viewport_w, viewport_h| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.active_doc.is_none() || !u.get_has_page_image() || delta_y.abs() < f32::EPSILON {
                return;
            }
            if s.active_doc.as_ref().map(|d| d.kind) == Some(DocumentKind::Sheets) {
                return;
            }

            let old_zoom_f = s.zoom_f;
            let clamped_dy = delta_y.clamp(-120.0, 120.0);
            let factor = (clamped_dy / 300.0).exp();
            let new_zoom_f = (old_zoom_f * factor).clamp(40.0, 300.0);
            if (new_zoom_f - old_zoom_f).abs() < 0.01 {
                return;
            }
            let ratio = new_zoom_f / old_zoom_f;
            let new_zoom_pct = new_zoom_f.round() as i32;
            s.zoom_f = new_zoom_f;
            s.zoom_pct = new_zoom_pct;

            let old_pw = u.get_page_display_w().max(1.0);
            let old_ph = u.get_page_display_h().max(1.0);
            let new_pw = (old_pw * ratio).max(160.0);
            let new_ph = (old_ph * ratio).max(160.0);

            let old_cw = viewport_w.max(old_pw + 80.0);
            let old_px = (old_cw - old_pw) / 2.0;
            let old_py = 28.0;

            let old_vx = u.get_doc_content_x();
            let old_vy = u.get_doc_content_y();
            let screen_x = mouse_cx + old_vx;
            let screen_y = mouse_cy + old_vy;

            let u_norm = (mouse_cx - old_px) / old_pw;
            let v_norm = (mouse_cy - old_py) / old_ph;

            let new_cw = viewport_w.max(new_pw + 80.0);
            let new_ch = viewport_h.max(new_ph + 120.0);
            let new_px = (new_cw - new_pw) / 2.0;
            let new_py = 28.0;

            let new_cx = new_px + u_norm * new_pw;
            let new_cy = new_py + v_norm * new_ph;

            let min_vx = (viewport_w - new_cw).min(0.0);
            let min_vy = (viewport_h - new_ch).min(0.0);
            let new_vx = (screen_x - new_cx).clamp(min_vx, 0.0);
            let new_vy = (screen_y - new_cy).clamp(min_vy, 0.0);

            u.set_zoom_pct(new_zoom_pct);
            u.set_page_display_w(new_pw);
            u.set_page_display_h(new_ph);
            u.set_doc_content_x(new_vx);
            u.set_doc_content_y(new_vy);
            s.scroll_active = false;
            s.scroll_timer.stop();
            s.scroll_target_x = new_vx;
            s.scroll_target_y = new_vy;
            s.scroll_last_x = new_vx;
            s.scroll_last_y = new_vy;
            s.scroll_min_x = min_vx;
            s.scroll_min_y = min_vy;
            s.last_viewport_w = viewport_w;
            s.last_viewport_h = viewport_h;

            // Debounce crisp raster re-render after rapid wheel ticks settle
            s.zoom_render_pending = true;
            let st_t = st.clone();
            let w_t = w.clone();
            let rc_t = rc.clone();
            let ui_t = ui_w.clone();
            s.zoom_render_timer.start(
                TimerMode::SingleShot,
                Duration::from_millis(80),
                move || {
                    let mut st_b = st_t.borrow_mut();
                    st_b.zoom_render_pending = false;
                    if let Some(u_b) = ui_t.upgrade() {
                        request_current_page_render(&u_b, &st_b, &w_t, &rc_t);
                    }
                },
            );
        });
    }

    // Smooth accumulated scrolling for mouse wheel, trackpad, and reading keys
    let kick_smooth_scroll = {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        Rc::new(move |dx: f32, dy: f32, vw: f32, vh: f32, cw: f32, ch: f32| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let cur_x = u.get_doc_content_x();
            let cur_y = u.get_doc_content_y();
            let min_x = (vw - cw).min(0.0);
            let min_y = (vh - ch).min(0.0);
            s.scroll_min_x = min_x;
            s.scroll_min_y = min_y;
            s.last_viewport_w = vw;
            s.last_viewport_h = vh;

            // If user dragged the Flickable directly since our last tick, re-sync target
            if !s.scroll_active
                || (cur_x - s.scroll_last_x).abs() > 2.0
                || (cur_y - s.scroll_last_y).abs() > 2.0
            {
                s.scroll_target_x = cur_x;
                s.scroll_target_y = cur_y;
                s.scroll_last_x = cur_x;
                s.scroll_last_y = cur_y;
            }

            s.scroll_target_x = (s.scroll_target_x + dx).clamp(min_x, 0.0);
            s.scroll_target_y = (s.scroll_target_y + dy).clamp(min_y, 0.0);

            if (s.scroll_target_x - cur_x).abs() < 0.5 && (s.scroll_target_y - cur_y).abs() < 0.5 {
                u.set_doc_content_x(s.scroll_target_x);
                u.set_doc_content_y(s.scroll_target_y);
                s.scroll_last_x = s.scroll_target_x;
                s.scroll_last_y = s.scroll_target_y;
                s.scroll_active = false;
                s.scroll_timer.stop();
                return;
            }

            if !s.scroll_active {
                s.scroll_active = true;
                let st_t = st.clone();
                let ui_t = ui_w.clone();
                s.scroll_timer.start(
                    TimerMode::Repeated,
                    Duration::from_millis(16),
                    move || {
                        let Some(u_b) = ui_t.upgrade() else { return };
                        let mut st_b = st_t.borrow_mut();
                        if !st_b.scroll_active {
                            st_b.scroll_timer.stop();
                            return;
                        }
                        let cx = u_b.get_doc_content_x();
                        let cy = u_b.get_doc_content_y();
                        if (cx - st_b.scroll_last_x).abs() > 2.5
                            || (cy - st_b.scroll_last_y).abs() > 2.5
                        {
                            st_b.scroll_active = false;
                            st_b.scroll_timer.stop();
                            return;
                        }
                        let rem_x = st_b.scroll_target_x - cx;
                        let rem_y = st_b.scroll_target_y - cy;
                        if rem_x.abs() < 0.5 && rem_y.abs() < 0.5 {
                            let tx = st_b.scroll_target_x;
                            let ty = st_b.scroll_target_y;
                            u_b.set_doc_content_x(tx);
                            u_b.set_doc_content_y(ty);
                            st_b.scroll_last_x = tx;
                            st_b.scroll_last_y = ty;
                            st_b.scroll_active = false;
                            st_b.scroll_timer.stop();
                        } else {
                            let alpha = 0.28_f32;
                            let nx = (cx + rem_x * alpha).clamp(st_b.scroll_min_x, 0.0);
                            let ny = (cy + rem_y * alpha).clamp(st_b.scroll_min_y, 0.0);
                            u_b.set_doc_content_x(nx);
                            u_b.set_doc_content_y(ny);
                            st_b.scroll_last_x = nx;
                            st_b.scroll_last_y = ny;
                        }
                    },
                );
            }
        })
    };
    {
        let kick = kick_smooth_scroll.clone();
        ui.on_viewer_smooth_scroll(move |dx, dy, vw, vh, cw, ch| {
            kick(dx, dy, vw, vh, cw, ch);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        let kick = kick_smooth_scroll.clone();
        ui.on_viewer_key_scroll(move |dy| {
            let Some(u) = ui_w.upgrade() else { return };
            let (vw, vh, pw, ph) = {
                let s = st.borrow();
                (
                    s.last_viewport_w,
                    s.last_viewport_h,
                    u.get_page_display_w(),
                    u.get_page_display_h(),
                )
            };
            let cw = vw.max(pw + 80.0);
            let ch = vh.max(ph + 120.0);
            kick(0.0, dy, vw, vh, cw, ch);
        });
    }

    // ---- PDF Page Operations & Undo/Redo ----
    let trigger_refresh = {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        move || {
            let s = st.borrow();
            if let Some(doc) = s.active_doc.as_ref() {
                let req_id = rc.fetch_add(1, Ordering::Relaxed) + 1;
                w.send(WorkerJob::RefreshDocState {
                    doc_id: doc.id,
                    page: s.current_page,
                    scale: (s.zoom_pct as f32 / 100.0) * 1.5,
                    request_id: req_id,
                });
            }
        }
    };

    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_rotate_cw(move || {
            let (doc_id, p) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.current_page + 1)
            };
            match eng.rotate_page(doc_id, p, 90) {
                Ok(_) => rf(),
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_rotate_ccw(move || {
            let (doc_id, p) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.current_page + 1)
            };
            match eng.rotate_page(doc_id, p, -90) {
                Ok(_) => rf(),
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_duplicate_page(move || {
            let (doc_id, p) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.current_page + 1)
            };
            match eng.duplicate_page(doc_id, p) {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Page duplicated", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_delete_page(move || {
            let (doc_id, p) = {
                let mut s = st.borrow_mut();
                let Some((doc_id, page_count)) =
                    s.active_doc.as_ref().map(|d| (d.id, d.pages.len() as u32))
                else {
                    return;
                };
                let p = s.current_page + 1;
                if s.current_page > 0 && s.current_page + 1 >= page_count {
                    s.current_page -= 1;
                }
                (doc_id, p)
            };
            match eng.delete_page(doc_id, p) {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Page deleted", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        ui.on_viewer_undo(move || {
            let Some((id, kind)) = st.borrow().active_doc.as_ref().map(|d| (d.id, d.kind)) else {
                return;
            };
            if eng.undo(id, kind).is_ok() {
                rf();
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        ui.on_viewer_redo(move || {
            let Some((id, kind)) = st.borrow().active_doc.as_ref().map(|d| (d.id, d.kind)) else {
                return;
            };
            if eng.redo(id, kind).is_ok() {
                rf();
            }
        });
    }

    // ---- Save & Export ----
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_save(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let path = s.active_doc_path.clone().unwrap_or_default();
            if path.is_empty() {
                w.send(WorkerJob::PickSaveDocument {
                    title: "Save Document".into(),
                    suggested_name: d.name.clone(),
                    doc_id: d.id,
                    kind: d.kind,
                    export_format: None,
                });
            } else {
                w.send(WorkerJob::RunSave {
                    doc_id: d.id,
                    kind: d.kind,
                    path,
                    save_as: false,
                });
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_save_as(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            w.send(WorkerJob::PickSaveDocument {
                title: "Save Copy As".into(),
                suggested_name: d.name.clone(),
                doc_id: d.id,
                kind: d.kind,
                export_format: None,
            });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_export_highlights(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            w.send(WorkerJob::PickSaveDocument {
                title: "Export Highlights as Markdown".into(),
                suggested_name: format!("{}-highlights.md", d.name),
                doc_id: d.id,
                kind: d.kind,
                export_format: Some("md".into()),
            });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_export_text(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            w.send(WorkerJob::PickSaveDocument {
                title: "Export Extracted Text".into(),
                suggested_name: format!("{}.txt", d.name),
                doc_id: d.id,
                kind: d.kind,
                export_format: Some("txt".into()),
            });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_export_pdf(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let stem = std::path::Path::new(&d.name)
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| d.name.clone());
            w.send(WorkerJob::PickSaveDocument {
                title: "Export as PDF".into(),
                suggested_name: format!("{stem}.pdf"),
                doc_id: d.id,
                kind: d.kind,
                export_format: Some("pdf".into()),
            });
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_copy_text(move || {
            let mut s = st.borrow_mut();
            let ok = copy_to_clipboard(&s.last_page_text);
            if let Some(u) = ui_w.upgrade() {
                show_toast(
                    &u,
                    &mut s,
                    if ok { "Copied page text" } else { "Clipboard unavailable" },
                    !ok,
                );
            }
        });
    }

    // ---- Search, Comments & Highlights ----
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_search(move |q| {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            if q.trim().is_empty() {
                if let Some(u) = ui_w.upgrade() {
                    u.set_search_hits(ModelRc::new(VecModel::from(Vec::<SearchHitRow>::new())));
                }
                return;
            }
            w.send(WorkerJob::Search {
                doc_id: d.id,
                page_count: d.pages.len() as u32,
                query: q.to_string(),
                case_sensitive: false,
            });
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_highlight_hit(move |page, x0, y0, x1, y1| {
            let doc_id = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                d.id
            };
            match eng.add_highlight_on_search(doc_id, page as u32 + 1, [x0, y0, x1, y1], "yellow") {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Highlight added", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_add_comment(move |text| {
            let (doc_id, page, author) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.current_page + 1, s.settings.author_name.clone())
            };
            match eng.add_comment(doc_id, page, text.as_str(), &author, "orange", 48.0, 48.0) {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Comment added", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        ui.on_viewer_delete_comment(move |page, index| {
            let Some(doc_id) = st.borrow().active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            if eng.delete_comment(doc_id, page as u32 + 1, index as u32).is_ok() {
                rf();
            }
        });
    }

    // ---- Word Editing ----
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_word_insert(move |text| {
            let Some(doc_id) = st.borrow().active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            match eng.word_command(doc_id, "text.insert", serde_json::json!({ "text": text.as_str() })) {
                Ok(_) => rf(),
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        ui.on_viewer_word_bold(move || {
            let Some(doc_id) = st.borrow().active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            if eng.word_command(doc_id, "format.bold", serde_json::json!({})).is_ok() {
                rf();
            }
        });
    }

    // ---- Excel Spreadsheet Grid ----
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_select_sheet(move |idx| {
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            s.active_sheet = idx.max(0) as u32;
            s.selected_row = 0;
            s.selected_col = 0;
            w.send(WorkerJob::LoadSheet {
                doc_id,
                sheet: s.active_sheet,
                rows: 60,
                cols: 20,
            });
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_select_cell(move |r, c| {
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            s.selected_row = r.max(0) as u32;
            s.selected_col = c.max(0) as u32;
            if let Some(u) = ui_w.upgrade() {
                u.set_selected_row(r);
                u.set_selected_col(c);
                u.set_selected_cell_ref(format!("{}{}", col_label(s.selected_col), s.selected_row + 1).into());
                let val = eng
                    .sheet_input(doc_id, s.active_sheet, s.selected_row, s.selected_col)
                    .unwrap_or_default();
                u.set_formula_text(val.into());
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_commit_cell(move |val| {
            let (doc_id, sheet, r, c) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.active_sheet, s.selected_row, s.selected_col)
            };
            match eng.sheet_set_cell(doc_id, sheet, r, c, val.as_str()) {
                Ok(()) => {
                    w.send(WorkerJob::LoadSheet {
                        doc_id,
                        sheet,
                        rows: 60,
                        cols: 20,
                    });
                    if let Ok(info) = eng.document(doc_id) {
                        if let Some(u) = ui_w.upgrade() {
                            sync_doc_meta(&u, &info);
                        }
                        st.borrow_mut().active_doc = Some(info);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }

    // Drag-and-drop file opening via winit (works on X11 / XWayland; winit 0.30.13
    // does not yet emit HoveredFile/DroppedFile on native Wayland).
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.window().on_winit_window_event(move |_win, event| match event {
            WindowEvent::HoveredFile(path) => {
                if let Some(u) = ui_w.upgrade() {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    u.set_drag_overlay_text(name.into());
                    u.set_drag_overlay_visible(true);
                }
                EventResult::Propagate
            }
            WindowEvent::HoveredFileCancelled => {
                if let Some(u) = ui_w.upgrade() {
                    u.set_drag_overlay_visible(false);
                }
                EventResult::Propagate
            }
            WindowEvent::DroppedFile(path) => {
                if let Some(u) = ui_w.upgrade() {
                    u.set_drag_overlay_visible(false);
                    if path.is_file() {
                        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                        w.send(WorkerJob::OpenFile {
                            path: abs.to_string_lossy().into_owned(),
                            password: None,
                        });
                    } else {
                        show_toast(&u, &mut st.borrow_mut(), "Please drop a file, not a folder", true);
                    }
                }
                EventResult::PreventDefault
            }
            _ => EventResult::Propagate,
        });
    }

    ui.run()?;
    worker.send(WorkerJob::Shutdown);
    engine.release_memory();
    Ok(())
}
