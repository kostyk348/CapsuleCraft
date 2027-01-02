//! Everyday capture routing: what a dropped/picked file means, voice-note
//! block shape, and locked-page file naming. Pure logic, unit-tested;
//! the shell performs the actual OCR / recording / encryption.

use std::path::Path;

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropKind {
    /// A capsule: copy into the vault untouched.
    Eml,
    /// An encrypted capsule: ask for the passphrase, decrypt into the vault.
    Encrypted,
    /// A picture/screenshot: OCR it into the open page.
    Image,
    /// A document CapsuleCraft can expand into blocks: PDF, .drawio, DOCX,
    /// XLSX/XLS/ODS, CSV, Markdown — inserted into the open page by the
    /// "Import document…" flow instead of being silently skipped.
    Document,
    Other,
}

pub fn classify_drop(path: &Path) -> DropKind {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if is_locked_name(&name) {
        return DropKind::Encrypted;
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("eml") => DropKind::Eml,
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") => DropKind::Image,
        Some(
            "pdf" | "drawio" | "docx" | "pptx" | "odt" | "xlsx" | "xls" | "xlsb" | "ods"
            | "csv" | "md" | "markdown" | "html" | "htm",
        ) => DropKind::Document,
        _ => DropKind::Other,
    }
}

/// True when `name` looks like an encrypted page: a `.eml.asc` or `.asc`
/// suffix (case-insensitive).
pub fn is_locked_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".eml.asc") || lower.ends_with(".asc")
}

/// `page.eml` -> `page.eml.asc` (the locked form that stays in the vault).
pub fn locked_name(file_name: &str) -> String {
    if file_name.to_ascii_lowercase().ends_with(".eml.asc") {
        file_name.to_string()
    } else {
        format!("{file_name}.asc")
    }
}

/// `page.eml.asc` -> `page.eml`; a bare `page.asc` -> `page.eml`.
pub fn unlocked_name(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".eml.asc") {
        file_name[..file_name.len() - 4].to_string()
    } else if lower.ends_with(".asc") {
        format!("{}.eml", &file_name[..file_name.len() - 4])
    } else {
        file_name.to_string()
    }
}

/// A fresh voice-note block for today's page. `autoTranscribe` tells the
/// shell to run local whisper right after the take lands as an attachment;
/// without a downloaded STT model the audio simply stays audio (the shell
/// says so, it never invents a transcript).
pub fn voice_block(id: &str, author: &str) -> Value {
    json!({
        "id": id,
        "type": "audio_note",
        "data": {
            "duration": "0:00",
            "transcript": "",
            "waveform": [4, 9, 14, 7, 17, 11, 5, 13, 8, 16, 6, 12],
            "author": author,
            "autoTranscribe": true
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn drop_routing() {
        assert_eq!(classify_drop(&PathBuf::from("a.eml")), DropKind::Eml);
        assert_eq!(classify_drop(&PathBuf::from("a.EML")), DropKind::Eml);
        assert_eq!(
            classify_drop(&PathBuf::from("secret.eml.asc")),
            DropKind::Encrypted
        );
        assert_eq!(classify_drop(&PathBuf::from("shot.PNG")), DropKind::Image);
        assert_eq!(classify_drop(&PathBuf::from("photo.jpeg")), DropKind::Image);
        // Issue #77: documents dropped on the window route to the import flow.
        for name in [
            "report.pdf",
            "arch.drawio",
            "spec.docx",
            "deck.pptx",
            "minutes.odt",
            "budget.xlsx",
            "legacy.xls",
            "sheet.ods",
            "rows.csv",
            "notes.md",
            "page.html",
            "index.htm",
        ] {
            assert_eq!(
                classify_drop(&PathBuf::from(name)),
                DropKind::Document,
                "{name} should route to the document importer"
            );
        }
        assert_eq!(classify_drop(&PathBuf::from("notes.txt")), DropKind::Other);
    }

    #[test]
    fn lock_names_roundtrip() {
        assert_eq!(locked_name("day.eml"), "day.eml.asc");
        assert_eq!(locked_name("day.eml.asc"), "day.eml.asc");
        assert_eq!(unlocked_name("day.eml.asc"), "day.eml");
        assert_eq!(unlocked_name("day.asc"), "day.eml");
        assert_eq!(unlocked_name("day.eml"), "day.eml");
    }

    #[test]
    fn is_locked_name_detects_asc_suffixes() {
        assert!(is_locked_name("day.eml.asc"));
        assert!(is_locked_name("DAY.EML.ASC"));
        assert!(is_locked_name("day.asc"));
        assert!(is_locked_name("day.ASC"));
        assert!(!is_locked_name("day.eml"));
        assert!(!is_locked_name("day.txt"));
    }

    #[test]
    fn voice_block_asks_for_auto_transcribe() {
        let block = voice_block("audio_1", "native");
        assert_eq!(block["type"], "audio_note");
        assert_eq!(block["data"]["autoTranscribe"], true);
        assert_eq!(block["data"]["transcript"], "");
    }
}
