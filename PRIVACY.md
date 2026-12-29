# Privacy Policy

**Effective date:** December 29, 2026

## Paperfall (Linux & Windows)

Paperfall is a document and notes app that runs entirely offline on your machine.

### What Paperfall collects

Nothing. Paperfall has no account system, no advertising, no analytics, and no telemetry or crash upload service. If an unexpected panic occurs, diagnostics and a backtrace are written only to your local data directory (`~/.local/share/paperfall/crash.log` on Linux, `%LOCALAPPDATA%\paperfall\crash.log` on Windows).

### Network access

Paperfall opens, edits, and saves every document (PDF, Word, Excel, PowerPoint, Markdown, plain text), note, checklist, and sticky note locally using the bundled Rust document engines. Documents never leave your machine.

### Files and permissions

Paperfall reads only the files and folders you open or pin through native file dialogs (XDG desktop portals on Linux, native Win32 dialogs on Windows) or drag-and-drop. Settings and library data are stored locally under `~/.config/paperfall`, `~/.local/share/paperfall`, and `~/.cache/paperfall` on Linux, or `%APPDATA%\paperfall` and `%LOCALAPPDATA%\paperfall` on Windows.

### Children

Paperfall collects no personal data from anyone, including children.

---

For upstream attribution and license details, see [README.md](README.md#credits--license) and [ATTRIBUTION.md](ATTRIBUTION.md).
