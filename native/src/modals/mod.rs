//! Modal dialogs and overlay views.

pub mod appearance;
pub mod confirm_delete;
pub mod cothink;
pub mod encrypt;
pub mod faq;
pub mod git_sync;
pub mod imap_sync;
pub mod integrations;
pub mod mcp_connect;
pub mod onboarding;
pub mod shortcuts;
pub mod site_export;
pub mod toasts;
pub mod verify;

pub use appearance::{draw_appearance, AppearanceAction};
pub use confirm_delete::{draw_confirm_delete, ConfirmDeleteAction};
pub use cothink::{draw_cothink_modal, CoThinkModalAction};
pub use encrypt::{draw_encrypt_modal, EncryptAction, EncryptMode, EncryptState};
pub use faq::draw_faq_modal;
pub use git_sync::{draw_git_sync_modal, GitSyncModalAction, GitSyncModalState};
pub use imap_sync::{draw_imap_modal, ImapModalAction};
pub use mcp_connect::{draw_mcp_modal, McpModalAction};
pub use onboarding::{draw_onboarding, mark_done, OnboardingAction, TryAction, STEP_COUNT};
pub use shortcuts::draw_shortcuts_modal;
pub use site_export::{draw_site_export_modal, SiteExportAction};
pub use toasts::draw_toast;
pub use verify::draw_verify_modal;
