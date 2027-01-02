//! Command palette (Ctrl/Cmd+K).
//!
//! Ported from `src/components/CommandPalette.tsx`: fuzzy command scoring plus
//! BM25 over page titles, tags and block text. The palette is a pure overlay —
//! it returns the chosen `Command` and the shell performs it, so the overlay
//! never touches the vault.

use egui::{
    pos2, vec2, Align, Color32, FontId, Frame, Id, Key as EguiKey, Layout, Margin, Order, Rect,
    RichText, Sense, Stroke, TextEdit, Ui,
};

use crate::i18n::{t, Key, Locale};
use crate::icons::{self, Icon};
use crate::mime::{block_data_text, Capsule};
use crate::search::{self, PaletteCommand};
use crate::theme;
use crate::{hud, truncate_chars};

use super::View;

#[derive(Default)]
pub struct PaletteState {
    pub open: bool,
    pub query: String,
    pub cursor: usize,
    pub just_opened: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    NewPage,
    SavePage,
    Undo,
    Redo,
    ExportPage,
    ExportMarkdown,
    ExportVault,
    ExportSite,
    ImportEml,
    ImportObsidian,
    ImportDocument,
    ToggleLocale,
    ToggleTheme,
    Appearance,
    Onboarding,
    SetView(View),
    OpenPage(usize),
    DeletePage,
    ConnectMcp,
    Integrations,
    SpeakPage,
    CoThink,
    CoThinkMode(crate::cothinker::CoThinkMode),
    OpenImapSync,
    SyncImapNow,
    SyncFolderNow,
    ReloadVault,
    DuplicatePage,
    CopyPageLink,
    Faq,
    ExportEncrypted,
    ImportEncrypted,
    ToggleZenMode,
    ToggleSidebar,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    ToggleWideCanvas,
    IconNova,
    IconDocument,
    IconCapsule,
    IconCustom,
    IndexProject,
    VerifyVault,
    // ---- v2.12.0 QoL wave -------------------------------------------------
    CopyPageMarkdown,
    CopyPageBody,
    ToggleWrapBody,
    PasteAsBlocks,
    /// #81: create a linked task page from the open email / page.
    CreateTaskFromMail,
    NewMeetingNote,
    NewTodoList,
    NewJournalPage,
    NewHobonichiDay,
    NewHobonichiWeek,
    NewHobonichiMonth,
    NewHobonichiYear,
    OpenToday,
    OpenYesterday,
    OpenTomorrow,
    CopyVaultPath,
    RevealVaultFolder,
    TogglePin,
    ShowShortcuts,
    SortPages(crate::ui_state::PageSort),
    Inbox,
    OnThisDay,
    NewEveningReview,
    NewFutureLetter,
    CheckFutureLetters,
    NewPersonPage,
    MoodMonth,
    SaveSearch,
    CycleSavedSearch,
    ToggleLargeFont,
    ReadingMode,
    ExportWeekEml,
    OcrImageFile,
    VoiceNoteToday,
    LockPage,
    UnlockPage,
    EncryptAllPages,
    SavePlanningView,
    // ---- wave 6: C8 vault move/copy/bundle, B9 git commit, B5 user templates ----
    MovePageToVault,
    CopyPageToVault,
    ExportPageBundle,
    ImportPageBundle,
    SaveAsTemplate,
    NewUserTemplate(usize),
    CommitVault,
    /// #84: one-click commit + fetch + merge + push to the git remote.
    SyncVault,
}

/// Static palette commands plus one dynamic entry per user template from the
/// vault (`Templates` folder pages). The dynamic ids carry the template index
/// so ranking maps the chosen row back to the exact `Command::NewUserTemplate`.
pub fn commands_with_templates(
    locale: Locale,
    templates: &[crate::templates::Template],
) -> Vec<(Command, PaletteCommand)> {
    let mut all = commands(locale);
    let kw = |en: &[&str], ru: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = en.iter().map(|s| s.to_string()).collect();
        if locale == Locale::Ru {
            v.extend(ru.iter().map(|s| s.to_string()));
        }
        v
    };
    for (index, template) in templates.iter().enumerate() {
        all.push((
            Command::NewUserTemplate(index),
            PaletteCommand {
                id: format!("new_user_template_{index}"),
                title: format!("{} · {}", t(locale, Key::CommandNewUserTemplate), template.name),
                hint: if template.description.is_empty() {
                    t(locale, Key::CommandNewUserTemplateHint).into()
                } else {
                    template.description.clone()
                },
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(
                    &["template", "new", "page"],
                    &["шаблон", "новая", "страница"],
                ),
                shortcut: None,
            },
        ));
    }
    all
}

impl Command {
    /// Stable identifier used for the palette-recents memory (persisted in
    /// ui_state.json as plain strings).
    pub fn key(&self) -> &'static str {
        match self {
            Command::NewPage => "new_page",
            Command::SavePage => "save_page",
            Command::Undo => "undo",
            Command::Redo => "redo",
            Command::ExportPage => "export_page",
            Command::ExportMarkdown => "export_markdown",
            Command::ExportVault => "export_vault",
            Command::ExportSite => "export_site",
            Command::ImportEml => "import_eml",
            Command::ImportObsidian => "import_obsidian",
            Command::ImportDocument => "import_document",
            Command::ToggleLocale => "locale",
            Command::ToggleTheme => "theme",
            Command::Appearance => "appearance",
            Command::Onboarding => "onboarding",
            Command::SetView(_) => "set_view",
            Command::OpenPage(_) => "open_page",
            Command::DeletePage => "delete_page",
            Command::ConnectMcp => "connect_mcp",
            Command::Integrations => "integrations",
            Command::SpeakPage => "speak_page",
            Command::CoThink => "cothink",
            Command::CoThinkMode(_) => "cothink_mode",
            Command::OpenImapSync => "open_imap_sync",
            Command::SyncImapNow => "sync_imap_now",
            Command::SyncFolderNow => "sync_folder_now",
            Command::ReloadVault => "reload_vault",
            Command::DuplicatePage => "duplicate_page",
            Command::CopyPageLink => "copy_page_link",
            Command::Faq => "faq",
            Command::ExportEncrypted => "export_encrypted",
            Command::ImportEncrypted => "import_encrypted",
            Command::ToggleZenMode => "zen_mode",
            Command::ToggleSidebar => "toggle_sidebar",
            Command::ZoomIn => "zoom_in",
            Command::ZoomOut => "zoom_out",
            Command::ResetZoom => "reset_zoom",
            Command::ToggleWideCanvas => "wide_canvas",
            Command::IconNova => "icon_nova",
            Command::IconDocument => "icon_document",
            Command::IconCapsule => "icon_capsule",
            Command::IconCustom => "icon_custom",
            Command::IndexProject => "index_project",
            Command::VerifyVault => "verify_vault",
            Command::CopyPageMarkdown => "copy_markdown",
            Command::CopyPageBody => "copy_body",
            Command::ToggleWrapBody => "wrap_body",
            Command::PasteAsBlocks => "paste_as_blocks",
            Command::CreateTaskFromMail => "create_task_from_mail",
            Command::NewMeetingNote => "tpl_meeting",
            Command::NewTodoList => "tpl_todo",
            Command::NewJournalPage => "tpl_journal",
            Command::NewHobonichiDay => "tpl_hobonichi_day",
            Command::NewHobonichiWeek => "tpl_hobonichi_week",
            Command::NewHobonichiMonth => "tpl_hobonichi_month",
            Command::NewHobonichiYear => "tpl_hobonichi_year",
            Command::OpenToday => "open_today",
            Command::OpenYesterday => "open_yesterday",
            Command::OpenTomorrow => "open_tomorrow",
            Command::CopyVaultPath => "copy_vault_path",
            Command::RevealVaultFolder => "reveal_vault",
            Command::TogglePin => "toggle_pin",
            Command::ShowShortcuts => "shortcuts",
            Command::SortPages(_) => "sort_pages",
            Command::Inbox => "inbox",
            Command::OnThisDay => "on_this_day",
            Command::NewEveningReview => "tpl_evening",
            Command::NewFutureLetter => "tpl_future_letter",
            Command::CheckFutureLetters => "future_letters",
            Command::NewPersonPage => "tpl_person",
            Command::MoodMonth => "mood_month",
            Command::SaveSearch => "save_search",
            Command::CycleSavedSearch => "saved_searches",
            Command::ToggleLargeFont => "large_font",
            Command::ReadingMode => "reading_mode",
            Command::ExportWeekEml => "export_week",
            Command::OcrImageFile => "ocr_image",
            Command::VoiceNoteToday => "voice_note_today",
            Command::LockPage => "lock_page",
            Command::UnlockPage => "unlock_page",
            Command::EncryptAllPages => "encrypt_all_pages",
            Command::SavePlanningView => "save_planning_view",
            Command::MovePageToVault => "move_page_to_vault",
            Command::CopyPageToVault => "copy_page_to_vault",
            Command::ExportPageBundle => "export_page_bundle",
            Command::ImportPageBundle => "import_page_bundle",
            Command::SaveAsTemplate => "save_as_template",
            Command::NewUserTemplate(_) => "new_user_template",
            Command::CommitVault => "commit_vault",
            Command::SyncVault => "sync_vault",
        }
    }
}

pub fn commands(locale: Locale) -> Vec<(Command, PaletteCommand)> {
    let nav = |view: View| -> Vec<String> {
        vec![
            "go".into(),
            "view".into(),
            "navigation".into(),
            view.title(locale).to_lowercase(),
        ]
    };
    // Search keywords: English always, Russian aliases only in the RU locale
    // (the EN locale must stay 100% Latin — strict purism).
    let kw = |en: &[&str], ru: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = en.iter().map(|s| s.to_string()).collect();
        if locale == Locale::Ru {
            v.extend(ru.iter().map(|s| s.to_string()));
        }
        v
    };
    vec![
        (
            Command::NewPage,
            PaletteCommand {
                id: "new_page".into(),
                title: t(locale, Key::CommandNewPage).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["new".into(), "page".into(), "create".into()],
                shortcut: Some("Ctrl N".into()),
            },
        ),
        (
            Command::SavePage,
            PaletteCommand {
                id: "save_page".into(),
                title: t(locale, Key::SaveNow).into(),
                hint: t(locale, Key::MimeHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["save".into(), "write".into()],
                shortcut: Some("Ctrl S".into()),
            },
        ),
        (
            Command::Undo,
            PaletteCommand {
                id: "undo".into(),
                title: t(locale, Key::CommandUndo).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["undo".into(), "back".into()],
                shortcut: Some("Ctrl Z".into()),
            },
        ),
        (
            Command::Redo,
            PaletteCommand {
                id: "redo".into(),
                title: t(locale, Key::CommandRedo).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["redo".into(), "forward".into()],
                shortcut: Some("Ctrl Shift Z".into()),
            },
        ),
        (
            Command::ImportEml,
            PaletteCommand {
                id: "import".into(),
                title: t(locale, Key::CommandImport).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["import".into(), "email".into(), "eml".into()],
                shortcut: None,
            },
        ),
        (
            Command::ImportObsidian,
            PaletteCommand {
                id: "import_obsidian".into(),
                title: t(locale, Key::CommandImportObsidian).into(),
                hint: "vault".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec![
                    "import".into(),
                    "obsidian".into(),
                    "markdown".into(),
                    "md".into(),
                    "vault".into(),
                ],
                shortcut: None,
            },
        ),
        (
            Command::ImportDocument,
            PaletteCommand {
                id: "import_document".into(),
                title: t(locale, Key::CommandImportDocument).into(),
                hint: t(locale, Key::CommandImportDocHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec![
                    "import".into(),
                    "document".into(),
                    "pdf".into(),
                    "drawio".into(),
                    "docx".into(),
                    "pptx".into(),
                    "odt".into(),
                    "xlsx".into(),
                    "excel".into(),
                    "word".into(),
                    "csv".into(),
                    "latex".into(),
                    "html".into(),
                    "htm".into(),
                    "web".into(),
                ],
                shortcut: None,
            },
        ),
        (
            Command::ExportPage,
            PaletteCommand {
                id: "export_page".into(),
                title: t(locale, Key::CommandExportPage).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["export".into(), "eml".into(), "download".into()],
                shortcut: None,
            },
        ),
        (
            Command::ExportMarkdown,
            PaletteCommand {
                id: "export_markdown".into(),
                title: t(locale, Key::CommandExportMarkdown).into(),
                hint: "md".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec![
                    "export".into(),
                    "markdown".into(),
                    "md".into(),
                    "paste".into(),
                ],
                shortcut: None,
            },
        ),
        (
            Command::ExportVault,
            PaletteCommand {
                id: "export_vault".into(),
                title: t(locale, Key::CommandExportVault).into(),
                hint: t(locale, Key::ZeroDb).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["export".into(), "vault".into(), "folder".into()],
                shortcut: None,
            },
        ),
        (
            Command::ExportSite,
            PaletteCommand {
                id: "export_site".into(),
                title: t(locale, Key::CommandExportSite).into(),
                hint: t(locale, Key::CommandExportSiteHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["export", "site", "wiki", "html", "web"],
                    &["экспорт", "сайт", "вики", "публикация"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::DeletePage,
            PaletteCommand {
                id: "delete_page".into(),
                title: t(locale, Key::DeletePage).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["delete".into(), "remove".into(), "page".into()],
                shortcut: None,
            },
        ),
        (
            Command::Onboarding,
            PaletteCommand {
                id: "onboarding".into(),
                title: t(locale, Key::CommandOnboarding).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: match locale {
                    Locale::Ru => vec![
                        "онбординг".into(),
                        "тур".into(),
                        "обучение".into(),
                        "помощь".into(),
                        "начало".into(),
                    ],
                    Locale::En => vec![
                        "onboarding".into(),
                        "tour".into(),
                        "tutorial".into(),
                        "guide".into(),
                        "getting started".into(),
                    ],
                },
                shortcut: None,
            },
        ),
        (
            Command::Appearance,
            PaletteCommand {
                id: "appearance".into(),
                title: t(locale, Key::CommandAppearance).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: match locale {
                    Locale::Ru => vec![
                        "оформление".into(),
                        "вид".into(),
                        "акцент".into(),
                        "шрифт".into(),
                        "масштаб".into(),
                    ],
                    Locale::En => vec![
                        "appearance".into(),
                        "accent".into(),
                        "font".into(),
                        "scale".into(),
                        "look".into(),
                    ],
                },
                shortcut: None,
            },
        ),
        (
            Command::ToggleTheme,
            PaletteCommand {
                id: "theme".into(),
                title: t(locale, Key::CommandTheme).into(),
                hint: if theme::mode() == theme::Mode::Light {
                    t(locale, Key::ThemeDark).into()
                } else {
                    t(locale, Key::ThemeLight).into()
                },
                group: t(locale, Key::PaletteActions).into(),
                keywords: match locale {
                    Locale::Ru => vec![
                        "тема".into(),
                        "светлая".into(),
                        "тёмная".into(),
                        "theme".into(),
                        "light".into(),
                        "dark".into(),
                    ],
                    Locale::En => vec![
                        "theme".into(),
                        "light".into(),
                        "dark".into(),
                        "colour".into(),
                    ],
                },
                shortcut: None,
            },
        ),
        (
            Command::ToggleLocale,
            PaletteCommand {
                id: "locale".into(),
                title: t(locale, Key::CommandLocale).into(),
                hint: format!("{} → {}", locale.label(), locale.other().label()),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec!["language".into(), "locale".into(), "ru".into(), "en".into()],
                shortcut: None,
            },
        ),
        (
            Command::ConnectMcp,
            PaletteCommand {
                id: "connect_mcp".into(),
                title: t(locale, Key::ConnectMcp).into(),
                hint: "Model Context Protocol (Claude, Antigravity, Cursor)".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: vec![
                    "mcp".into(),
                    "ai".into(),
                    "agent".into(),
                    "claude".into(),
                    "antigravity".into(),
                    "cursor".into(),
                    "llm".into(),
                ],
                shortcut: None,
            },
        ),
        (
            Command::Integrations,
            PaletteCommand {
                id: "integrations".into(),
                title: t(locale, Key::IntegrationsOpen).into(),
                hint: t(locale, Key::IntegrationsSubtitle).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &[
                        "integrations",
                        "components",
                        "ocr",
                        "stt",
                        "tts",
                        "whisper",
                        "pdf",
                    ],
                    &["интеграции", "компоненты", "распознавание", "озвучка"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SpeakPage,
            PaletteCommand {
                id: "speak_page".into(),
                title: t(locale, Key::SpeakPage).into(),
                hint: t(locale, Key::CompGroupTts).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["tts", "voice", "speak", "read", "audio"],
                    &["озвучить", "озвучка", "голос", "прочитать", "речь"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SyncImapNow,
            PaletteCommand {
                id: "sync_imap_now".into(),
                title: t(locale, Key::ImapSyncNow).into(),
                hint: "IMAP".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["sync", "imap", "email", "mail"],
                    &["почта", "синхронизация"],
                ),
                shortcut: Some("Ctrl Shift S".into()),
            },
        ),
        (
            Command::SyncFolderNow,
            PaletteCommand {
                id: "sync_folder_now".into(),
                title: t(locale, Key::SyncFolderMenu).into(),
                hint: "Folder".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["sync", "folder", "mirror", "backup"],
                    &["синхронизация", "папка", "зеркало", "резерв"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ReloadVault,
            PaletteCommand {
                id: "reload_vault".into(),
                title: t(locale, Key::ReloadVault).into(),
                hint: "F5".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["reload", "refresh", "rescan", "disk"],
                    &["перечитать", "обновить", "пересканировать"],
                ),
                shortcut: Some("F5".into()),
            },
        ),
        (
            Command::DuplicatePage,
            PaletteCommand {
                id: "duplicate_page".into(),
                title: t(locale, Key::DuplicatePage).into(),
                hint: "Ctrl D".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["duplicate", "copy", "clone"],
                    &["дублировать", "копия", "клон"],
                ),
                shortcut: Some("Ctrl D".into()),
            },
        ),
        (
            Command::CopyPageLink,
            PaletteCommand {
                id: "copy_page_link".into(),
                title: t(locale, Key::CopyPageLink).into(),
                hint: "Link".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["copy", "link", "url", "share"],
                    &["копировать", "ссылка", "поделиться"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::Faq,
            PaletteCommand {
                id: "faq".into(),
                title: t(locale, Key::Faq).into(),
                hint: t(locale, Key::FaqSubtitle).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["faq", "eml"], &["помощь", "вопросы"]),
                shortcut: None,
            },
        ),
        (
            Command::ExportEncrypted,
            PaletteCommand {
                id: "export_encrypted".into(),
                title: t(locale, Key::EncryptCapsuleCmd).into(),
                hint: t(locale, Key::EncryptHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &[
                        "encrypt", "gpg", "openpgp", "asc", "password", "security", "note",
                        "page",
                    ],
                    &[
                        "шифровать",
                        "зашифровать",
                        "шифрование",
                        "пароль",
                        "заметка",
                        "страница",
                    ],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ImportEncrypted,
            PaletteCommand {
                id: "import_encrypted".into(),
                title: t(locale, Key::DecryptEmlCmd).into(),
                hint: t(locale, Key::EncryptHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &[
                        "decrypt", "encrypt", "gpg", "openpgp", "asc", "password", "note",
                        "page",
                    ],
                    &[
                        "расшифровать",
                        "шифровать",
                        "пароль",
                        "заметка",
                        "страница",
                    ],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ToggleZenMode,
            PaletteCommand {
                id: "zen_mode".into(),
                title: t(locale, Key::CommandZenMode).into(),
                hint: "F11 / Esc".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["zen", "focus", "fullscreen"], &["дзэн", "фокус"]),
                shortcut: Some("F11".into()),
            },
        ),
        (
            Command::ToggleSidebar,
            PaletteCommand {
                id: "toggle_sidebar".into(),
                title: t(locale, Key::CommandToggleSidebar).into(),
                hint: "Ctrl \\".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["sidebar", "toggle"], &["панель", "боковая"]),
                shortcut: Some("Ctrl \\".into()),
            },
        ),
        (
            Command::ZoomIn,
            PaletteCommand {
                id: "zoom_in".into(),
                title: t(locale, Key::CommandZoomIn).into(),
                hint: "+10%".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["zoom", "in", "scale"], &["масштаб", "увеличить"]),
                shortcut: Some("Ctrl +".into()),
            },
        ),
        (
            Command::ZoomOut,
            PaletteCommand {
                id: "zoom_out".into(),
                title: t(locale, Key::CommandZoomOut).into(),
                hint: "-10%".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["zoom", "out", "scale"], &["масштаб", "уменьшить"]),
                shortcut: Some("Ctrl -".into()),
            },
        ),
        (
            Command::ResetZoom,
            PaletteCommand {
                id: "reset_zoom".into(),
                title: t(locale, Key::CommandResetZoom).into(),
                hint: "110%".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["zoom", "reset", "default"], &["масштаб", "сброс"]),
                shortcut: Some("Ctrl 0".into()),
            },
        ),
        (
            Command::ToggleWideCanvas,
            PaletteCommand {
                id: "wide_canvas".into(),
                title: t(locale, Key::CommandWideCanvas).into(),
                hint: "Wide / Standard".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["canvas", "wide", "width"], &["холст", "широкий"]),
                shortcut: Some("Ctrl Shift W".into()),
            },
        ),
        (
            Command::IconNova,
            PaletteCommand {
                id: "icon_nova".into(),
                title: t(locale, Key::CommandIconNova).into(),
                hint: "Nova".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["icon", "brand", "nova"], &["иконка", "логотип", "нова"]),
                shortcut: None,
            },
        ),
        (
            Command::IconDocument,
            PaletteCommand {
                id: "icon_document".into(),
                title: t(locale, Key::CommandIconDocument).into(),
                hint: "Document".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["icon", "brand", "document"],
                    &["иконка", "логотип", "документ"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::IconCapsule,
            PaletteCommand {
                id: "icon_capsule".into(),
                title: t(locale, Key::CommandIconCapsule).into(),
                hint: "Capsule".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["icon", "brand", "capsule"],
                    &["иконка", "логотип", "капсула"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::IconCustom,
            PaletteCommand {
                id: "icon_custom".into(),
                title: t(locale, Key::CommandIconCustom).into(),
                hint: "PNG".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["icon", "custom", "pick", "png"],
                    &["иконка", "своя", "выбрать"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::IndexProject,
            PaletteCommand {
                id: "index_project".into(),
                title: t(locale, Key::IndexProject).into(),
                hint: if locale == Locale::Ru {
                    "Парсинг кодовой базы и создание капсул проекта".into()
                } else {
                    "Parse codebase and build project knowledge capsules".into()
                },
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["project", "index", "codebase", "parse", "ast", "ingest"],
                    &["проект", "индекс", "парсер", "код", "структура"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::VerifyVault,
            PaletteCommand {
                id: "verify_vault".into(),
                title: t(locale, Key::CommandVerifyVault).into(),
                hint: t(locale, Key::CommandVerifyHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &[
                        "verify", "integrity", "check", "vault", "eml", "links", "project",
                    ],
                    &[
                        "проверить",
                        "целостность",
                        "хранилище",
                        "ссылки",
                        "проект",
                        "проверка",
                    ],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CopyPageMarkdown,
            PaletteCommand {
                id: "copy_markdown".into(),
                title: t(locale, Key::CommandCopyMarkdown).into(),
                hint: "Markdown".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["markdown", "copy", "clipboard", "md"],
                    &["маркдаун", "копировать", "буфер"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CopyPageBody,
            PaletteCommand {
                id: "copy_body".into(),
                title: t(locale, Key::CommandCopyBody).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["copy", "text", "body", "clipboard"],
                    &["копировать", "текст", "буфер"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ToggleWrapBody,
            PaletteCommand {
                id: "wrap_body".into(),
                title: t(locale, Key::CommandWrapBody).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["wrap", "line", "width", "text"],
                    &["перенос", "строки", "ширина"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::PasteAsBlocks,
            PaletteCommand {
                id: "paste_as_blocks".into(),
                title: t(locale, Key::CommandPasteAsBlocks).into(),
                hint: t(locale, Key::CommandPasteAsBlocksHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["paste", "blocks", "markdown", "csv", "table", "clipboard"],
                    &["вставить", "блоки", "маркдаун", "таблица", "буфер"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CreateTaskFromMail,
            PaletteCommand {
                id: "create_task_from_mail".into(),
                title: t(locale, Key::CommandCreateTaskFromMail).into(),
                hint: t(locale, Key::CommandCreateTaskFromMailHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["task", "todo", "email", "mail", "create"],
                    &["задача", "письмо", "почта", "создать"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::NewMeetingNote,
            PaletteCommand {
                id: "tpl_meeting".into(),
                title: t(locale, Key::TemplateMeeting).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(
                    &["meeting", "template", "notes", "agenda"],
                    &["встреча", "шаблон", "заметка", "повестка"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::NewTodoList,
            PaletteCommand {
                id: "tpl_todo".into(),
                title: t(locale, Key::TemplateTodo).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(
                    &["todo", "template", "tasks", "checklist"],
                    &["задачи", "шаблон", "чеклист", "список"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::NewJournalPage,
            PaletteCommand {
                id: "tpl_journal".into(),
                title: t(locale, Key::TemplateJournal).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(
                    &["journal", "diary", "template", "daily"],
                    &["дневник", "шаблон", "запись"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::NewHobonichiDay,
            PaletteCommand {
                id: "tpl_hobonichi_day".into(),
                title: t(locale, Key::TemplateHobonichiDay).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["hobonichi", "day", "diary", "planner"], &["хобоничи", "шаблон", "дневник", "планировщик"]),
                shortcut: None,
            },
        ),
        (
            Command::NewHobonichiWeek,
            PaletteCommand {
                id: "tpl_hobonichi_week".into(),
                title: t(locale, Key::TemplateHobonichiWeek).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["hobonichi", "week", "review", "planner"], &["хобоничи", "шаблон", "дневник", "планировщик"]),
                shortcut: None,
            },
        ),
        (
            Command::NewHobonichiMonth,
            PaletteCommand {
                id: "tpl_hobonichi_month".into(),
                title: t(locale, Key::TemplateHobonichiMonth).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["hobonichi", "month", "habits", "tracker"], &["хобоничи", "шаблон", "дневник", "планировщик"]),
                shortcut: None,
            },
        ),
        (
            Command::NewHobonichiYear,
            PaletteCommand {
                id: "tpl_hobonichi_year".into(),
                title: t(locale, Key::TemplateHobonichiYear).into(),
                hint: t(locale, Key::CommandNewPageHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["hobonichi", "year", "grid", "planner"], &["хобоничи", "шаблон", "дневник", "планировщик"]),
                shortcut: None,
            },
        ),

        (
            Command::OpenToday,
            PaletteCommand {
                id: "open_today".into(),
                title: t(locale, Key::CmdOpenToday).into(),
                hint: t(locale, Key::CmdDayHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["today", "diary", "day", "hobonichi"], &["сегодня", "дневник", "день", "хобоничи"]),
                shortcut: Some("Ctrl+Shift+T".into()),
            },
        ),
        (
            Command::OpenYesterday,
            PaletteCommand {
                id: "open_yesterday".into(),
                title: t(locale, Key::CmdOpenYesterday).into(),
                hint: t(locale, Key::CmdDayHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["yesterday", "diary", "day"], &["вчера", "дневник", "день"]),
                shortcut: None,
            },
        ),
        (
            Command::OpenTomorrow,
            PaletteCommand {
                id: "open_tomorrow".into(),
                title: t(locale, Key::CmdOpenTomorrow).into(),
                hint: t(locale, Key::CmdDayHint).into(),
                group: t(locale, Key::PalettePages).into(),
                keywords: kw(&["tomorrow", "diary", "day", "plan"], &["завтра", "дневник", "день", "план"]),
                shortcut: None,
            },
        ),
        (Command::Inbox, PaletteCommand { id: "inbox".into(), title: t(locale, Key::CmdInbox).into(), hint: t(locale, Key::InboxHint).into(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["inbox","capture","quick","note"], &["инбокс","быстрая","запись","захват"]), shortcut: Some("Ctrl+Shift+I".into()) }),
        (Command::OnThisDay, PaletteCommand { id: "on_this_day".into(), title: t(locale, Key::CmdOnThisDay).into(), hint: String::new(), group: t(locale, Key::PalettePages).into(), keywords: kw(&["memory","past","years","diary"], &["память","прошлые","годы","дневник"]), shortcut: None }),
        (Command::NewEveningReview, PaletteCommand { id: "tpl_evening".into(), title: t(locale, Key::TemplateEvening).into(), hint: t(locale, Key::CommandNewPageHint).into(), group: t(locale, Key::PalettePages).into(), keywords: kw(&["evening","review","diary"], &["вечерний","обзор","дневник"]), shortcut: None }),
        (Command::NewFutureLetter, PaletteCommand { id: "tpl_future_letter".into(), title: t(locale, Key::TemplateFutureLetter).into(), hint: t(locale, Key::CommandNewPageHint).into(), group: t(locale, Key::PalettePages).into(), keywords: kw(&["future","letter","year"], &["письмо","себе","год"]), shortcut: None }),
        (Command::CheckFutureLetters, PaletteCommand { id: "future_letters".into(), title: t(locale, Key::CmdFutureLetters).into(), hint: String::new(), group: t(locale, Key::PalettePages).into(), keywords: kw(&["future","letter","due"], &["письма","наступило"]), shortcut: None }),
        (Command::NewPersonPage, PaletteCommand { id: "tpl_person".into(), title: t(locale, Key::TemplatePerson).into(), hint: t(locale, Key::CommandNewPageHint).into(), group: t(locale, Key::PalettePages).into(), keywords: kw(&["person","birthday","dates"], &["человек","день","рождения","даты"]), shortcut: None }),
        (Command::MoodMonth, PaletteCommand { id: "mood_month".into(), title: t(locale, Key::CmdMoodMonth).into(), hint: String::new(), group: t(locale, Key::PalettePages).into(), keywords: kw(&["mood","month","strip"], &["настроение","месяц","полоска"]), shortcut: None }),
        (Command::SaveSearch, PaletteCommand { id: "save_search".into(), title: t(locale, Key::CmdSaveSearch).into(), hint: String::new(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["save","search"], &["сохранить","поиск"]), shortcut: None }),
        (Command::CycleSavedSearch, PaletteCommand { id: "saved_searches".into(), title: t(locale, Key::CmdCycleSearch).into(), hint: String::new(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["saved","search"], &["сохранённые","поиски"]), shortcut: None }),
        (Command::ToggleLargeFont, PaletteCommand { id: "large_font".into(), title: t(locale, Key::CmdLargeFont).into(), hint: String::new(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["large","font","accessibility"], &["крупный","шрифт"]), shortcut: None }),
        (Command::ReadingMode, PaletteCommand { id: "reading_mode".into(), title: t(locale, Key::CmdReading).into(), hint: String::new(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["reading","zen","large"], &["чтение","крупный"]), shortcut: Some("Ctrl+Shift+R".into()) }),
        (Command::ExportWeekEml, PaletteCommand { id: "export_week".into(), title: t(locale, Key::CmdExportWeek).into(), hint: String::new(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["export","week","email","eml"], &["экспорт","неделя","письмо"]), shortcut: None }),
        (Command::OcrImageFile, PaletteCommand { id: "ocr_image".into(), title: t(locale, Key::CmdOcrImage).into(), hint: t(locale, Key::CmdOcrHint).into(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["ocr","image","screenshot","scan","recognize","text"], &["ocr","картинка","скриншот","скан","распознать","текст"]), shortcut: Some("Ctrl+Shift+O".into()) }),
        (Command::VoiceNoteToday, PaletteCommand { id: "voice_note_today".into(), title: t(locale, Key::CmdVoiceNote).into(), hint: t(locale, Key::CmdVoiceHint).into(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["voice","record","mic","audio","dictate","whisper"], &["голос","запись","микрофон","аудио","диктовка"]), shortcut: Some("Ctrl+Shift+V".into()) }),
        (Command::LockPage, PaletteCommand { id: "lock_page".into(), title: t(locale, Key::CmdLockPage).into(), hint: t(locale, Key::CmdLockHint).into(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["lock","encrypt","password","pgp","secret","private","note","page"], &["запереть","зашифровать","шифровать","шифрование","пароль","секрет","приватно","заметка","страница"]), shortcut: None }),
        (Command::UnlockPage, PaletteCommand { id: "unlock_page".into(), title: t(locale, Key::CmdUnlockPage).into(), hint: t(locale, Key::EncryptHint).into(), group: t(locale, Key::PaletteActions).into(), keywords: kw(&["unlock","decrypt","encrypt","password","pgp","asc","note","page"], &["отпереть","расшифровать","шифровать","пароль","заметка","страница"]), shortcut: None }),
        (
            Command::EncryptAllPages,
            PaletteCommand {
                id: "encrypt_all_pages".into(),
                title: t(locale, Key::CmdEncryptAllPages).into(),
                hint: t(locale, Key::CmdEncryptAllHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["encrypt", "vault", "all", "pages", "password", "pgp"],
                    &["зашифровать", "всё", "хранилище", "страницы", "пароль"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SavePlanningView,
            PaletteCommand {
                id: "save_planning_view".into(),
                title: t(locale, Key::CommandSavePlanningView).into(),
                hint: t(locale, Key::CommandSavePlanningViewHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["save", "planning", "view", "filters", "mode"],
                    &["сохранить", "планирование", "представление", "фильтры"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CopyVaultPath,
            PaletteCommand {
                id: "copy_vault_path".into(),
                title: t(locale, Key::CommandCopyVaultPath).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["path", "copy", "folder", "location"],
                    &["путь", "копировать", "папка"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::RevealVaultFolder,
            PaletteCommand {
                id: "reveal_vault".into(),
                title: t(locale, Key::CommandRevealVault).into(),
                hint: "Finder / Explorer / Files".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["reveal", "open", "folder", "explorer", "finder", "files"],
                    &["открыть", "папка", "проводник", "файлы"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::TogglePin,
            PaletteCommand {
                id: "toggle_pin".into(),
                title: t(locale, Key::CommandTogglePin).into(),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["pin", "unpin", "top", "favorite"],
                    &["закрепить", "открепить", "избранное"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ShowShortcuts,
            PaletteCommand {
                id: "shortcuts".into(),
                title: t(locale, Key::CommandShowShortcuts).into(),
                hint: "Shift + /".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["shortcuts", "keys", "hotkeys", "help", "cheatsheet"],
                    &["клавиши", "шпаргалка", "горячие", "помощь"],
                ),
                shortcut: Some("Shift /".into()),
            },
        ),
        (
            Command::SortPages(crate::ui_state::PageSort::Manual),
            PaletteCommand {
                id: "sort_manual".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::PageSort),
                    t(locale, Key::PageSortManual)
                ),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["sort", "order", "vault"], &["сортировка", "порядок"]),
                shortcut: None,
            },
        ),
        (
            Command::SortPages(crate::ui_state::PageSort::TitleAsc),
            PaletteCommand {
                id: "sort_title_asc".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::PageSort),
                    t(locale, Key::PageSortTitleAsc)
                ),
                hint: "A→Z".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["sort", "title", "alphabetical"],
                    &["сортировка", "заголовок", "алфавит"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SortPages(crate::ui_state::PageSort::TitleDesc),
            PaletteCommand {
                id: "sort_title_desc".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::PageSort),
                    t(locale, Key::PageSortTitleDesc)
                ),
                hint: "Z→A".into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["sort", "title", "reverse"],
                    &["сортировка", "заголовок", "обратная"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::MovePageToVault,
            PaletteCommand {
                id: "move_page_to_vault".into(),
                title: t(locale, Key::CommandMovePageToVault).into(),
                hint: t(locale, Key::CommandMovePageToVaultHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["move", "vault", "page", "subtree", "transfer"],
                    &["переместить", "хранилище", "страница", "поддерево"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CopyPageToVault,
            PaletteCommand {
                id: "copy_page_to_vault".into(),
                title: t(locale, Key::CommandCopyPageToVault).into(),
                hint: t(locale, Key::CommandCopyPageToVaultHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["copy", "vault", "page", "subtree", "transfer"],
                    &["копировать", "хранилище", "страница", "поддерево"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ExportPageBundle,
            PaletteCommand {
                id: "export_page_bundle".into(),
                title: t(locale, Key::CommandExportPageBundle).into(),
                hint: t(locale, Key::CommandExportPageBundleHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["export", "bundle", "zip", "page", "subtree"],
                    &["экспорт", "набор", "архив", "zip", "страница"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::ImportPageBundle,
            PaletteCommand {
                id: "import_page_bundle".into(),
                title: t(locale, Key::CommandImportPageBundle).into(),
                hint: t(locale, Key::CommandImportPageBundleHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["import", "bundle", "zip", "page", "subtree"],
                    &["импорт", "набор", "архив", "zip", "страница"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SaveAsTemplate,
            PaletteCommand {
                id: "save_as_template".into(),
                title: t(locale, Key::CommandSaveAsTemplate).into(),
                hint: t(locale, Key::CommandSaveAsTemplateHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["template", "save", "page", "reuse"],
                    &["шаблон", "сохранить", "страница"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CommitVault,
            PaletteCommand {
                id: "commit_vault".into(),
                title: t(locale, Key::CommandCommitVault).into(),
                hint: t(locale, Key::CommandCommitVaultHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["git", "commit", "vault", "history", "snapshot"],
                    &["git", "коммит", "хранилище", "история"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SyncVault,
            PaletteCommand {
                id: "sync_vault".into(),
                title: t(locale, Key::CommandSyncVault).into(),
                hint: t(locale, Key::CommandSyncVaultHint).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &[
                        "git", "sync", "pull", "push", "fetch", "merge", "github", "remote",
                        "vault",
                    ],
                    &[
                        "git",
                        "синхронизация",
                        "синхронизировать",
                        "хранилище",
                        "github",
                        "удалённый",
                    ],
                ),
                shortcut: Some("Ctrl Shift G".into()),
            },
        ),
        (
            Command::SortPages(crate::ui_state::PageSort::Newest),
            PaletteCommand {
                id: "sort_newest".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::PageSort),
                    t(locale, Key::PageSortNewest)
                ),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["sort", "new", "recent", "date"],
                    &["сортировка", "новые", "дата"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::SortPages(crate::ui_state::PageSort::Oldest),
            PaletteCommand {
                id: "sort_oldest".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::PageSort),
                    t(locale, Key::PageSortOldest)
                ),
                hint: String::new(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["sort", "old", "date"], &["сортировка", "старые", "дата"]),
                shortcut: None,
            },
        ),
        (
            Command::OpenImapSync,
            PaletteCommand {
                id: "open_imap_sync".into(),
                title: t(locale, Key::ImapSyncTitle).into(),
                hint: t(locale, Key::ImapSyncDesc).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["imap", "email", "mail", "sync", "settings"],
                    &["почта", "настройки"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CoThink,
            PaletteCommand {
                id: "cothink".into(),
                title: t(locale, Key::CoThinkTitle).into(),
                hint: t(locale, Key::CoThinkSubtitle).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["cothink", "ai", "analysis", "offline"],
                    &["мыслитель", "анализ"],
                ),
                shortcut: Some("Ctrl Shift A".into()),
            },
        ),
        (
            Command::CoThinkMode(crate::cothinker::CoThinkMode::Critique),
            PaletteCommand {
                id: "cothink_critique".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::CoThinkTitle),
                    t(locale, Key::Critique)
                ),
                hint: t(locale, Key::CritiqueDesc).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["critique", "criticism"], &["критика", "риски"]),
                shortcut: None,
            },
        ),
        (
            Command::CoThinkMode(crate::cothinker::CoThinkMode::Synthesis),
            PaletteCommand {
                id: "cothink_synthesis".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::CoThinkTitle),
                    t(locale, Key::Synthesis)
                ),
                hint: t(locale, Key::SynthesisDesc).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["synthesis"], &["синтез", "шаги", "выводы"]),
                shortcut: None,
            },
        ),
        (
            Command::CoThinkMode(crate::cothinker::CoThinkMode::CounterArg),
            PaletteCommand {
                id: "cothink_counterarg".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::CoThinkTitle),
                    t(locale, Key::CounterArg)
                ),
                hint: t(locale, Key::CounterArgDesc).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(
                    &["counter", "counterarg", "reply"],
                    &["контраргумент", "ответ", "тред"],
                ),
                shortcut: None,
            },
        ),
        (
            Command::CoThinkMode(crate::cothinker::CoThinkMode::DataInsight),
            PaletteCommand {
                id: "cothink_data".into(),
                title: format!(
                    "{}: {}",
                    t(locale, Key::CoThinkTitle),
                    t(locale, Key::DataInsight)
                ),
                hint: t(locale, Key::DataInsightDesc).into(),
                group: t(locale, Key::PaletteActions).into(),
                keywords: kw(&["data", "csv", "ols", "trend"], &["данные", "тренд"]),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Page),
            PaletteCommand {
                id: "view_page".into(),
                title: View::Page.title(locale).into(),
                hint: t(locale, Key::NavPage).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Page),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Planning),
            PaletteCommand {
                id: "view_planning".into(),
                title: View::Planning.title(locale).into(),
                hint: t(locale, Key::PlanningTitle).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Planning),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Graph),
            PaletteCommand {
                id: "view_graph".into(),
                title: View::Graph.title(locale).into(),
                hint: t(locale, Key::GraphTitle).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Graph),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Threads),
            PaletteCommand {
                id: "view_threads".into(),
                title: View::Threads.title(locale).into(),
                hint: t(locale, Key::ThreadsTitle).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Threads),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Mime),
            PaletteCommand {
                id: "view_mime".into(),
                title: View::Mime.title(locale).into(),
                hint: t(locale, Key::MimeTitle).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Mime),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Mail),
            PaletteCommand {
                id: "view_mail".into(),
                title: View::Mail.title(locale).into(),
                hint: t(locale, Key::ExternalPreview).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Mail),
                shortcut: None,
            },
        ),
        (
            Command::SetView(View::Project),
            PaletteCommand {
                id: "view_project".into(),
                title: View::Project.title(locale).into(),
                hint: t(locale, Key::ProjectTitle).into(),
                group: t(locale, Key::PaletteNavigation).into(),
                keywords: nav(View::Project),
                shortcut: None,
            },
        ),
    ]
}

enum Row {
    Command(Command),
    Page(usize),
}

/// Draw the overlay. Returns a command when the user confirms one.
///
/// `recent_keys` are the ids of recently executed commands (from
/// `UiState::palette_recents`): matching commands get a ranking boost so the
/// palette surfaces the user's usual actions without re-typing.
pub fn draw(
    ctx: &egui::Context,
    capsules: &[Capsule],
    locale: Locale,
    state: &mut PaletteState,
    recent_keys: &[String],
    templates: &[crate::templates::Template],
) -> Option<Command> {
    if !state.open {
        return None;
    }

    let screen = ctx.content_rect();
    let width = 560.0_f32.min(screen.width() - 40.0);
    let top = screen.top() + (screen.height() * 0.16).min(140.0);
    let origin = pos2(screen.center().x - width / 2.0, top);

    let mut chosen: Option<Command> = None;
    let mut close = false;

    // Scrim: subtle darkening behind palette so document text remains readable
    // without completely blacking out the app.
    egui::Area::new(Id::new("palette-scrim"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(45));
            if response.clicked() {
                close = true;
            }
        });

    egui::Area::new(Id::new("palette"))
        .order(Order::Foreground)
        .fixed_pos(origin)
        .show(ctx, |ui| {
            ui.set_width(width);
            Frame::new()
                .fill(theme::panel())
                .corner_radius(theme::RADIUS)
                .stroke(Stroke::new(1.0, theme::line_strong()))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 18],
                    blur: 44,
                    spread: 0,
                    color: Color32::from_black_alpha(160),
                })
                .inner_margin(Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(width);
                    // Query row.
                    let (row_rect, _) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
                    ui.painter().hline(
                        row_rect.x_range(),
                        row_rect.bottom() - 0.5,
                        theme::hairline(),
                    );
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(
                            pos2(row_rect.left() + 18.0, row_rect.center().y),
                            vec2(14.0, 14.0),
                        ),
                        Icon::Search,
                        theme::faint(),
                    );
                    let mut input = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(row_rect.shrink2(vec2(38.0, 8.0)))
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    let response = input.add_sized(
                        vec2(width - 90.0, 28.0),
                        TextEdit::singleline(&mut state.query)
                            .frame(Frame::NONE)
                            .margin(Margin::same(0))
                            .font(FontId::new(14.0, egui::FontFamily::Proportional))
                            .hint_text(t(locale, Key::PalettePlaceholder))
                            .desired_width(f32::INFINITY),
                    );
                    if state.just_opened {
                        response.request_focus();
                        state.just_opened = false;
                    }
                    input.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let _ = hud(ui, "ESC", theme::faint());
                    });

                    // Rank commands and pages.
                    let all_commands = commands_with_templates(locale, templates);
                    let command_list: Vec<PaletteCommand> =
                        all_commands.iter().map(|(_, c)| c.clone()).collect();
                    let ranked = search::rank_commands(&state.query, &command_list);
                    let mut command_rows: Vec<(i32, Command)> = ranked
                        .into_iter()
                        .map(|(cmd, score)| {
                            let command = all_commands
                                .iter()
                                .find(|(_, c)| c.id == cmd.id)
                                .map(|(command, _)| command.clone())
                                .unwrap_or(Command::NewPage);
                            (score, command)
                        })
                        .collect();
                    // Recently executed commands float up (boost, then stable
                    // re-sort: ties keep the declaration order).
                    if command_rows
                        .iter()
                        .any(|(_, command)| recent_keys.iter().any(|key| key == command.key()))
                    {
                        for (score, command) in command_rows.iter_mut() {
                            if recent_keys.iter().any(|key| key == command.key()) {
                                *score += 50;
                            }
                        }
                        command_rows.sort_by(|a, b| b.0.cmp(&a.0));
                    }

                    let index = build_index(capsules);
                    let hits = index.rank(&state.query);
                    let page_rows: Vec<(usize, f32)> = hits
                        .iter()
                        .filter_map(|hit| {
                            capsules
                                .iter()
                                .position(|capsule| capsule.message_id == hit.id)
                                .map(|position| (position, hit.score))
                        })
                        .collect();

                    let mut rows: Vec<Row> = Vec::new();
                    let query_empty = state.query.trim().is_empty();
                    if !query_empty {
                        for (_, command) in command_rows.iter().take(4) {
                            rows.push(Row::Command(command.clone()));
                        }
                    } else {
                        // Empty query: offer the actions first, pages after.
                        for (_, command) in command_rows.iter().take(6) {
                            rows.push(Row::Command(command.clone()));
                        }
                    }
                    for (position, _) in page_rows.iter().take(9 - rows.len().min(9)) {
                        rows.push(Row::Page(*position));
                    }

                    if rows.is_empty() {
                        ui.add_space(18.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(t(locale, Key::PaletteEmpty))
                                    .size(12.0)
                                    .color(theme::faint()),
                            );
                        });
                        ui.add_space(18.0);
                        return;
                    }

                    state.cursor = state.cursor.min(rows.len().saturating_sub(1));

                    // Keyboard.
                    let (down, up, enter, esc) = ctx.input(|i| {
                        (
                            i.key_pressed(EguiKey::ArrowDown),
                            i.key_pressed(EguiKey::ArrowUp),
                            i.key_pressed(EguiKey::Enter),
                            i.key_pressed(EguiKey::Escape),
                        )
                    });
                    if down {
                        state.cursor = (state.cursor + 1) % rows.len();
                    }
                    if up {
                        state.cursor = (state.cursor + rows.len() - 1) % rows.len();
                    }
                    if esc {
                        close = true;
                    }
                    if enter {
                        chosen = match &rows[state.cursor] {
                            Row::Command(command) => Some(command.clone()),
                            Row::Page(index) => Some(Command::OpenPage(*index)),
                        };
                    }

                    let mut last_group: Option<String> = None;
                    for (position, row) in rows.iter().enumerate() {
                        let group = match row {
                            Row::Command(command) => all_commands
                                .iter()
                                .find(|(c, _)| c == command)
                                .map(|(_, meta)| meta.group.clone()),
                            Row::Page(_) => Some(t(locale, Key::PalettePages).to_string()),
                        };
                        if group != last_group {
                            if let Some(group) = &group {
                                let mut header = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(Rect::from_min_size(
                                            pos2(ui.cursor().min.x + 14.0, ui.cursor().min.y + 4.0),
                                            vec2(width - 28.0, 20.0),
                                        ))
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                let _ = hud(&mut header, group, theme::faint());
                                ui.add_space(20.0);
                            }
                            last_group = group;
                        }
                        let active = position == state.cursor;
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
                        if active {
                            ui.painter().rect_filled(
                                rect.shrink2(vec2(6.0, 0.0)),
                                theme::RADIUS,
                                theme::wash_hover(),
                            );
                        } else if response.hovered() {
                            ui.painter().rect_filled(
                                rect.shrink2(vec2(6.0, 0.0)),
                                theme::RADIUS,
                                theme::wash(),
                            );
                            state.cursor = position;
                        }
                        match row {
                            Row::Command(command) => {
                                let meta = all_commands
                                    .iter()
                                    .find(|(c, _)| c == command)
                                    .map(|(_, meta)| meta);
                                let (title, hint, shortcut) = meta
                                    .map(|meta| {
                                        (
                                            meta.title.clone(),
                                            meta.hint.clone(),
                                            meta.shortcut.clone(),
                                        )
                                    })
                                    .unwrap_or_default();
                                command_row(ui, rect, &title, &hint, shortcut.as_deref(), active);
                            }
                            Row::Page(index) => {
                                let capsule = &capsules[*index];
                                page_row(ui, rect, capsule, &state.query, active);
                            }
                        }
                        if response.clicked() {
                            chosen = match row {
                                Row::Command(command) => Some(command.clone()),
                                Row::Page(index) => Some(Command::OpenPage(*index)),
                            };
                        }
                    }
                    ui.add_space(4.0);
                });
        });

    if chosen.is_some() || close {
        state.open = false;
        state.query.clear();
        state.cursor = 0;
    }
    chosen
}

fn command_row(
    ui: &mut Ui,
    rect: Rect,
    title: &str,
    hint: &str,
    shortcut: Option<&str>,
    active: bool,
) {
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut row;
    ui.spacing_mut().item_spacing.x = 8.0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(title).size(12.5).color(if active {
            theme::ink()
        } else {
            theme::muted()
        }));
        if !hint.is_empty() {
            let _ = hud(ui, &truncate_chars(hint, 64), theme::faint());
        }
    });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if let Some(shortcut) = shortcut {
            let (rect, _) = ui.allocate_exact_size(
                vec2(shortcut.chars().count() as f32 * 6.0 + 12.0, 16.0),
                Sense::hover(),
            );
            ui.painter().rect(
                rect,
                theme::RADIUS,
                theme::sunken(),
                theme::hairline(),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                shortcut,
                FontId::new(9.0, theme::mono()),
                theme::faint(),
            );
        }
    });
}

fn page_row(ui: &mut Ui, rect: Rect, capsule: &Capsule, query: &str, active: bool) {
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut row;
    ui.spacing_mut().item_spacing.x = 8.0;
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(ui.cursor().min.x + 6.0, rect.center().y),
            vec2(12.0, 12.0),
        ),
        Icon::Doc,
        if active {
            theme::accent_ink()
        } else {
            theme::faint()
        },
    );
    ui.add_space(18.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add(
            egui::Label::new(
                RichText::new(if capsule.subject.is_empty() {
                    "Untitled".to_string()
                } else {
                    capsule.subject.clone()
                })
                .size(12.5)
                .color(if active { theme::ink() } else { theme::muted() }),
            )
            .truncate(),
        );
        let snippet = search::highlight_matches(&truncate_chars(&preview_text(capsule), 78), query);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (text, hit) in snippet {
                ui.label(RichText::new(text).size(10.0).color(if hit {
                    theme::accent_ink()
                } else {
                    theme::faint()
                }));
            }
        });
    });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if !capsule.native {
            let _ = hud(ui, t(Locale::En, Key::ReadOnly), theme::badge_beta());
        }
        let _ = hud(ui, &capsule.date, theme::faint());
    });
}

fn preview_text(capsule: &Capsule) -> String {
    let mut text = String::new();
    for block in capsule.blocks.iter().take(4) {
        let line = block_data_text(block);
        if !line.is_empty() {
            text.push_str(&line);
            text.push(' ');
        }
    }
    if text.trim().is_empty() {
        capsule
            .plain_body
            .clone()
            .or_else(|| capsule.html_body.clone())
            .unwrap_or_default()
    } else {
        text
    }
}

fn build_index(capsules: &[Capsule]) -> search::Bm25Index {
    let mut index = search::Bm25Index::default();
    for capsule in capsules {
        let blocks: String = capsule
            .blocks
            .iter()
            .map(block_data_text)
            .collect::<Vec<_>>()
            .join(" ");
        let attachments: String = capsule
            .attachments
            .iter()
            .map(|attachment| attachment.name.clone())
            .collect::<Vec<_>>()
            .join(" ");
        index.add(
            &capsule.message_id,
            search::capsule_tokens(&capsule.subject, &capsule.tags, &blocks, &attachments),
        );
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_cyrillic(text: &str) -> bool {
        text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
    }

    #[test]
    fn english_palette_is_cyrillic_free() {
        // Strict EN purism: titles, hints and search keywords must never
        // leak Russian when the locale is English.
        for (command, palette) in commands(Locale::En) {
            let _ = command;
            for text in [
                palette.title.as_str(),
                palette.hint.as_str(),
                palette.group.as_str(),
            ] {
                assert!(
                    !has_cyrillic(text),
                    "EN palette text contains Cyrillic: {text}"
                );
            }
            for keyword in &palette.keywords {
                assert!(
                    !has_cyrillic(keyword),
                    "EN palette keyword contains Cyrillic: {keyword}"
                );
            }
        }
    }

    #[test]
    fn russian_palette_keeps_its_aliases() {
        // RU keeps both English keywords and Cyrillic aliases.
        let cyr = commands(Locale::Ru)
            .iter()
            .flat_map(|(_, p)| p.keywords.iter().cloned())
            .any(|k| has_cyrillic(&k));
        assert!(cyr, "RU locale should still carry Cyrillic aliases");
    }

    #[test]
    fn paste_as_blocks_is_listed_with_localized_title() {
        // #80: the palette command exists in both locales under its own key.
        assert_eq!(Command::PasteAsBlocks.key(), "paste_as_blocks");
        for locale in [Locale::En, Locale::Ru] {
            let (_, entry) = commands(locale)
                .into_iter()
                .find(|(command, _)| *command == Command::PasteAsBlocks)
                .expect("PasteAsBlocks must be listed in the palette");
            assert_eq!(entry.id, "paste_as_blocks");
            assert_eq!(entry.title, t(locale, Key::CommandPasteAsBlocks));
            assert_eq!(entry.shortcut, None);
        }
        assert_eq!(
            t(Locale::Ru, Key::CommandPasteAsBlocks),
            "Вставить как блоки"
        );
        assert_eq!(t(Locale::En, Key::CommandPasteAsBlocks), "Paste as blocks");
    }

    #[test]
    fn create_task_from_mail_is_listed_with_localized_title() {
        // #81: palette command + localized title/hint in both locales.
        assert_eq!(Command::CreateTaskFromMail.key(), "create_task_from_mail");
        for locale in [Locale::En, Locale::Ru] {
            let (_, entry) = commands(locale)
                .into_iter()
                .find(|(command, _)| *command == Command::CreateTaskFromMail)
                .expect("CreateTaskFromMail must be listed in the palette");
            assert_eq!(entry.id, "create_task_from_mail");
            assert_eq!(entry.title, t(locale, Key::CommandCreateTaskFromMail));
            assert_eq!(entry.hint, t(locale, Key::CommandCreateTaskFromMailHint));
            assert_eq!(entry.shortcut, None);
            assert_eq!(entry.group, t(locale, Key::PaletteActions));
        }
        assert_eq!(
            t(Locale::Ru, Key::CommandCreateTaskFromMail),
            "Создать задачу из письма"
        );
        assert_eq!(
            t(Locale::En, Key::CommandCreateTaskFromMail),
            "Create task from email"
        );
        let en = commands(Locale::En)
            .into_iter()
            .find(|(command, _)| *command == Command::CreateTaskFromMail)
            .unwrap()
            .1;
        for keyword in ["task", "email", "todo"] {
            assert!(en.keywords.iter().any(|k| k == keyword), "EN keyword {keyword}");
        }
        let ru = commands(Locale::Ru)
            .into_iter()
            .find(|(command, _)| *command == Command::CreateTaskFromMail)
            .unwrap()
            .1;
        for keyword in ["задача", "письмо", "todo"] {
            assert!(ru.keywords.iter().any(|k| k == keyword), "RU keyword {keyword}");
        }
        assert_eq!(t(Locale::Ru, Key::CreateTaskFromEmailButton), "Создать задачу");
        assert_eq!(t(Locale::En, Key::CreateTaskFromEmailButton), "Create task");
    }

    #[test]
    fn export_site_is_listed_with_localized_title() {
        assert_eq!(Command::ExportSite.key(), "export_site");
        for locale in [Locale::En, Locale::Ru] {
            let (_, entry) = commands(locale)
                .into_iter()
                .find(|(command, _)| *command == Command::ExportSite)
                .expect("ExportSite must be listed in the palette");
            assert_eq!(entry.id, "export_site");
            assert_eq!(entry.title, t(locale, Key::CommandExportSite));
            assert_eq!(entry.hint, t(locale, Key::CommandExportSiteHint));
            assert_eq!(entry.group, t(locale, Key::PaletteActions));
            assert_eq!(entry.shortcut, None);
        }
        assert_eq!(
            t(Locale::Ru, Key::CommandExportSite),
            "Экспорт сайта-вики"
        );
        assert_eq!(t(Locale::En, Key::CommandExportSite), "Export wiki site");
        assert_eq!(
            t(Locale::Ru, Key::CommandExportSiteHint),
            "Статический HTML-сайт из vault"
        );
        assert_eq!(
            t(Locale::En, Key::CommandExportSiteHint),
            "Static HTML site from the vault"
        );
        let en = commands(Locale::En)
            .into_iter()
            .find(|(command, _)| *command == Command::ExportSite)
            .unwrap()
            .1;
        for keyword in ["export", "site", "wiki", "html", "web"] {
            assert!(en.keywords.iter().any(|k| k == keyword), "EN keyword {keyword}");
        }
        let ru = commands(Locale::Ru)
            .into_iter()
            .find(|(command, _)| *command == Command::ExportSite)
            .unwrap()
            .1;
        for keyword in ["export", "site", "wiki", "html", "web", "экспорт", "сайт", "вики", "публикация"] {
            assert!(ru.keywords.iter().any(|k| k == keyword), "RU keyword {keyword}");
        }
    }

    #[test]
    fn encrypt_commands_are_listed_and_searchable() {

        for locale in [Locale::En, Locale::Ru] {
            let all = commands(locale);
            for id in [
                "lock_page",
                "unlock_page",
                "encrypt_all_pages",
                "export_encrypted",
                "import_encrypted",
            ] {
                assert!(
                    all.iter().any(|(_, entry)| entry.id == id),
                    "{id} must be listed in {locale:?}"
                );
            }
            let (_, all_pages) = all
                .iter()
                .find(|(_, entry)| entry.id == "encrypt_all_pages")
                .unwrap();
            assert!(all_pages.keywords.iter().any(|k| k == "encrypt"));
            if locale == Locale::Ru {
                assert!(all_pages.keywords.iter().any(|k| k == "зашифровать"));
            }
            assert!(!all_pages.title.is_empty());
        }
        let en = commands(Locale::En)
            .into_iter()
            .find(|(_, entry)| entry.id == "encrypt_all_pages")
            .unwrap()
            .1;
        let ru = commands(Locale::Ru)
            .into_iter()
            .find(|(_, entry)| entry.id == "encrypt_all_pages")
            .unwrap()
            .1;
        assert!(!en.title.is_empty());
        assert!(!ru.title.is_empty());
        assert_ne!(en.title, ru.title);

        // The action must be discoverable by plain words like "encrypt",
        // "password", "note", "page", and their Russian equivalents.
        let ru_kw: Vec<String> = commands(Locale::Ru)
            .into_iter()
            .filter(|(_, entry)| {
                matches!(
                    entry.id.as_str(),
                    "lock_page" | "unlock_page" | "encrypt_all_pages" | "export_encrypted"
                        | "import_encrypted"
                )
            })
            .flat_map(|(_, entry)| entry.keywords)
            .collect();
        for kw in ["encrypt", "password", "note", "page", "зашифровать", "шифровать", "пароль", "заметка"] {
            assert!(ru_kw.iter().any(|k| k == kw), "RU keyword {kw} missing");
        }
    }

    #[test]
    fn git_sync_commands_are_listed_with_expected_metadata() {

        // #84: commit/sync entries exist in both locales with stable ids,
        // localized titles/hints, full sync keywords and the Ctrl Shift G chord.
        assert_eq!(Command::CommitVault.key(), "commit_vault");
        assert_eq!(Command::SyncVault.key(), "sync_vault");
        assert_eq!(
            t(Locale::En, Key::CommandCommitVault),
            "Git: Commit vault"
        );
        assert_eq!(
            t(Locale::Ru, Key::CommandCommitVault),
            "Git: закоммитить хранилище"
        );
        assert_eq!(t(Locale::En, Key::CommandSyncVault), "Git: Sync vault");
        assert_eq!(
            t(Locale::Ru, Key::CommandSyncVault),
            "Git: синхронизировать хранилище"
        );

        for locale in [Locale::En, Locale::Ru] {
            let list = commands(locale);
            let (_, commit) = list
                .iter()
                .find(|(command, _)| *command == Command::CommitVault)
                .expect("CommitVault must be listed in the palette");
            assert_eq!(commit.id, "commit_vault");
            assert_eq!(commit.title, t(locale, Key::CommandCommitVault));
            assert_eq!(commit.hint, t(locale, Key::CommandCommitVaultHint));
            assert_eq!(commit.group, t(locale, Key::PaletteActions));
            assert_eq!(commit.shortcut, None);
            for keyword in ["git", "commit", "vault"] {
                assert!(
                    commit.keywords.iter().any(|k| k == keyword),
                    "{locale:?} commit_vault keyword {keyword}"
                );
            }

            let (_, sync) = list
                .iter()
                .find(|(command, _)| *command == Command::SyncVault)
                .expect("SyncVault must be listed in the palette");
            assert_eq!(sync.id, "sync_vault");
            assert_eq!(sync.title, t(locale, Key::CommandSyncVault));
            assert_eq!(sync.hint, t(locale, Key::CommandSyncVaultHint));
            assert_eq!(sync.group, t(locale, Key::PaletteActions));
            assert_eq!(sync.shortcut.as_deref(), Some("Ctrl Shift G"));
            for keyword in [
                "git", "sync", "pull", "push", "fetch", "merge", "github", "remote", "vault",
            ] {
                assert!(
                    sync.keywords.iter().any(|k| k == keyword),
                    "{locale:?} sync_vault keyword {keyword}"
                );
            }
        }

        let ru = commands(Locale::Ru)
            .into_iter()
            .find(|(command, _)| *command == Command::SyncVault)
            .unwrap()
            .1;
        for keyword in [
            "git",
            "синхронизация",
            "синхронизировать",
            "хранилище",
            "github",
            "удалённый",
        ] {
            assert!(
                ru.keywords.iter().any(|k| k == keyword),
                "RU sync_vault keyword {keyword}"
            );
        }
        let ru_commit = commands(Locale::Ru)
            .into_iter()
            .find(|(command, _)| *command == Command::CommitVault)
            .unwrap()
            .1;
        for keyword in ["git", "коммит", "хранилище", "история"] {
            assert!(
                ru_commit.keywords.iter().any(|k| k == keyword),
                "RU commit_vault keyword {keyword}"
            );
        }
    }

    #[test]
    fn command_ids_are_unique_and_git_keys_do_not_collide() {

        // Every palette entry has a distinct id, and the two git sync commands
        // each own exactly one id and key with no other command reusing them.
        for locale in [Locale::En, Locale::Ru] {
            let list = commands(locale);
            let mut ids: Vec<&str> = list.iter().map(|(_, p)| p.id.as_str()).collect();
            let total = ids.len();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), total, "{locale:?} palette has duplicate ids");

            for (command, palette) in &list {
                let key = command.key();
                let is_git = matches!(command, Command::CommitVault | Command::SyncVault);
                if is_git {
                    assert!(
                        key == "commit_vault" || key == "sync_vault",
                        "unexpected key for git command: {key}"
                    );
                    assert_eq!(palette.id, key);
                    let id_count = list.iter().filter(|(_, p)| p.id == palette.id).count();
                    assert_eq!(id_count, 1, "{locale:?} duplicate git id {}", palette.id);
                    let key_count = list
                        .iter()
                        .filter(|(c, _)| matches!(c, Command::CommitVault | Command::SyncVault) && c.key() == key)
                        .count();
                    assert_eq!(key_count, 1, "{locale:?} duplicate git key {key}");
                } else {
                    assert_ne!(key, "commit_vault");
                    assert_ne!(key, "sync_vault");
                    assert_ne!(palette.id, "commit_vault");
                    assert_ne!(palette.id, "sync_vault");
                }
            }
        }
    }
}
