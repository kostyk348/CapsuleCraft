//! #84: git sync modal — remote URL setup + offline status.

use egui::{vec2, Align, Label, Layout, Rect, RichText, Sense, Stroke, TextEdit, UiBuilder};
use std::path::Path;

use crate::git_sync::{self, SyncStatus};
use crate::i18n::{t, Key, Locale};
use crate::icons::Icon;
use crate::theme;
use crate::{primary_button, secondary_button};

/// Fixed outer size kept in one place so the panel and its body agree.
const PANEL_SIZE: egui::Vec2 = vec2(540.0, 380.0);

#[derive(Debug, Clone, Default)]
pub struct GitSyncModalState {
    pub remote_input: String,
    pub error: Option<String>,
    pub status_text: String,
    pub initialized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSyncModalAction {
    None,
    Close,
    SaveRemote,
    SyncNow,
}

/// Unix seconds → local `YYYY-MM-DD HH:MM`, `None` when the timestamp is absent
/// or out of range.
fn format_last_sync(ts: Option<u64>) -> Option<String> {
    let secs = i64::try_from(ts?).ok()?;
    let utc = chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)?;
    Some(
        utc.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
    )
}

fn detail_line(ui: &mut egui::Ui, text: String) {
    ui.add(
        Label::new(RichText::new(text).size(11.5).color(theme::muted()))
            .wrap(),
    );
}

pub fn draw_git_sync_modal(
    show: bool,
    state: &mut GitSyncModalState,
    status: &SyncStatus,
    vault_dir: &Path,
    locale: Locale,
    ctx: &egui::Context,
) -> GitSyncModalAction {
    if !show {
        return GitSyncModalAction::None;
    }
    if !state.initialized {
        state.remote_input = status.remote_url.clone();
        state.initialized = true;
    }

    let mut action = GitSyncModalAction::None;
    // Escape closes only when the URL field is not focused, so it can still
    // cancel text editing without dismissing the dialog.
    if ctx.input(|i| i.key_pressed(egui::Key::Escape))
        && ctx.memory(|m| m.focused().is_none())
    {
        action = GitSyncModalAction::Close;
    }

    egui::Area::new(egui::Id::new("git-sync-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(ctx.content_rect().min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(ctx.content_rect().size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));

            let panel = Rect::from_center_size(rect.center(), PANEL_SIZE);
            // Only a click on the backdrop closes; clicks on panel chrome do not.
            if resp.clicked() {
                let outside = ctx
                    .input(|i| i.pointer.interact_pos())
                    .map(|p| !panel.contains(p))
                    .unwrap_or(true);
                if outside {
                    action = GitSyncModalAction::Close;
                }
            }
            ui.painter().rect(
                panel,
                theme::RADIUS,
                theme::panel(),
                Stroke::new(1.0, theme::line_strong()),
                egui::StrokeKind::Inside,
            );

            let mut body = ui.new_child(
                UiBuilder::new()
                    .max_rect(panel.shrink(22.0))
                    .layout(Layout::top_down(Align::Min)),
            );

            body.horizontal(|ui| {
                ui.label(
                    RichText::new(t(locale, Key::GitSyncTitle))
                        .family(theme::medium())
                        .size(15.0)
                        .color(theme::ink()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, Some(Icon::Close), "", 26.0).clicked() {
                        action = GitSyncModalAction::Close;
                    }
                });
            });
            body.add_space(4.0);
            body.add(
                Label::new(
                    RichText::new(t(locale, Key::GitSyncDesc))
                        .size(12.0)
                        .color(theme::muted()),
                )
                .wrap(),
            );
            body.add_space(12.0);

            body.label(
                RichText::new(t(locale, Key::GitSyncRemoteLabel))
                    .size(11.0)
                    .color(theme::muted()),
            );
            body.add(
                TextEdit::singleline(&mut state.remote_input)
                    .hint_text(t(locale, Key::GitSyncRemoteHint))
                    .desired_width(f32::INFINITY),
            );
            body.add_space(10.0);

            detail_line(
                &mut body,
                format!(
                    "{}: {}",
                    t(locale, Key::GitSyncStatusLabel),
                    status.indicator()
                ),
            );
            if !status.is_repo {
                detail_line(&mut body, t(locale, Key::GitSyncNoRepo).to_string());
            } else {
                let branch = if status.branch.is_empty() {
                    "HEAD".to_string()
                } else {
                    status.branch.clone()
                };
                detail_line(
                    &mut body,
                    format!("{}: {}", t(locale, Key::GitSyncBranch), branch),
                );
                detail_line(
                    &mut body,
                    format!(
                        "{}: {} · {}: {}",
                        t(locale, Key::GitSyncAhead),
                        status.ahead,
                        t(locale, Key::GitSyncBehind),
                        status.behind
                    ),
                );
                detail_line(
                    &mut body,
                    if status.dirty {
                        t(locale, Key::GitSyncDirty).to_string()
                    } else {
                        t(locale, Key::GitSyncClean).to_string()
                    },
                );
                let remote = if status.has_remote && !status.remote_url.is_empty() {
                    status.remote_url.clone()
                } else {
                    t(locale, Key::GitSyncNoRemote).to_string()
                };
                detail_line(
                    &mut body,
                    format!("{}: {}", t(locale, Key::GitSyncRemoteUrl), remote),
                );
            }
            let last_sync = format_last_sync(status.last_sync)
                .unwrap_or_else(|| t(locale, Key::GitSyncNever).to_string());
            detail_line(
                &mut body,
                format!("{}: {}", t(locale, Key::GitSyncLastSync), last_sync),
            );

            body.add_space(8.0);
            if let Some(err) = &state.error {
                body.add(
                    Label::new(RichText::new(err).size(11.5).color(theme::bad())).wrap(),
                );
            } else if let Some(err) = &status.error {
                body.add(
                    Label::new(RichText::new(err).size(11.5).color(theme::bad())).wrap(),
                );
            } else if !state.status_text.is_empty() {
                body.add(
                    Label::new(
                        RichText::new(&state.status_text)
                            .size(11.5)
                            .color(theme::muted()),
                    )
                    .wrap(),
                );
            }

            body.add_space(14.0);
            body.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, t(locale, Key::GitSyncSyncNow), 28.0).clicked() {
                    action = GitSyncModalAction::SyncNow;
                }
                ui.add_space(8.0);
                if secondary_button(ui, None, t(locale, Key::GitSyncSaveRemote), 28.0).clicked()
                {
                    match git_sync::set_remote(vault_dir, state.remote_input.trim()) {
                        Ok(url) => {
                            state.remote_input = url;
                            state.error = None;
                            state.status_text =
                                t(locale, Key::GitSyncRemoteSaved).to_string();
                            action = GitSyncModalAction::SaveRemote;
                        }
                        Err(err) => {
                            state.error = Some(format!(
                                "{}: {err}",
                                t(locale, Key::GitSyncRemoteInvalid)
                            ));
                        }
                    }
                }
                ui.add_space(8.0);
                if secondary_button(ui, None, t(locale, Key::GitSyncClose), 28.0).clicked() {
                    action = GitSyncModalAction::Close;
                }
            });
        });

    action
}
