# Privacy Policy

> **Disclaimer:** **Paperfall** is an **unofficial**, independent Linux desktop port of [Artefact](https://github.com/ArtefactApp/Artefact). It is not affiliated with, maintained by, or endorsed by the official Artefact project or its authors.

**Effective date:** December 27, 2026

## Paperfall (Linux desktop)

Paperfall is a document and notes app that runs entirely offline on your machine.

### What Paperfall collects

Nothing. Paperfall has no account system, no advertising, no analytics, and no telemetry or crash upload service. If an unexpected panic occurs, diagnostics and a backtrace are written only to your local machine at `~/.local/share/paperfall/crash.log`.

### Network access

Paperfall opens, edits, and saves every document (PDF, Word, Excel, PowerPoint, Markdown, plain text), note, checklist, and sticky note locally using the bundled Rust document engines. Documents never leave your machine.

### Files and permissions

Paperfall reads only the files and folders you open or pin through native XDG desktop portals or drag-and-drop. Settings and library data are stored locally under `~/.config/paperfall/settings.json`, `~/.local/share/paperfall/library.json`, and `~/.cache/paperfall/`. On first run, if those folders do not exist yet and legacy `~/.config/artefact` or `~/.local/share/artefact` folders do, Paperfall copies `settings.json` and `library.json` over without deleting the old folders.

### Children

Paperfall collects no personal data from anyone, including children.

---

## Upstream Artefact (Android)

**Effective date:** November 7, 2026

**Developer:** Chethan ("we", "us", "our") — contact: chethankrishna2022@gmail.com

Artefact (previously ClearPDF) is a document, notes and photo app that works entirely on your phone.

### What Artefact collects

Nothing. Artefact has no account system, no advertising, no analytics and no crash reporting. We do not run a server that receives your files, your notes, your recordings, your photos or anything about how you use the app.

### Network access

Artefact does not request Android's `INTERNET` permission, so it cannot reach the network. Every document (PDF, Word, Excel, PowerPoint), note, list, voice memo and photo is opened, edited and saved on your device by the app's own engine. Text recognition (OCR) runs on your device with models bundled in the app.

### Files and permissions

Artefact reads only the files you open or the folders you choose to list, and keeps working copies in its own private storage so it can save your changes. The microphone is used only while you record a voice memo, and the camera only while you scan or take a photo. Files you share or print are handed to the app you choose through Android.

### Children

Artefact collects no personal data from anyone, including children.

### Changes

If a future version changes any of this, we will update this page and its effective date, and say so in the release notes.

### Contact

Questions or a privacy concern: chethankrishna2022@gmail.com. For a security vulnerability, use the private reporting path in [SECURITY.md](SECURITY.md) instead of a public issue.
