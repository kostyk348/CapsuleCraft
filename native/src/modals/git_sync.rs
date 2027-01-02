//! #84: git sync modal — remote URL setup + offline status.

use egui::{vec2, Align, Label, Layout, Rect, RichText, Sense, Stroke, TextEdit, UiBuilder};
use std::path::Path;

use crate::git_sync::{self, SyncStatus};
use crate::i18n::{t, Key, Locale};
use crate::theme;
use crate::{primary_button, secondary_button};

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
        if state.remote_input.is_empty() {
            state.remote_input = status.remote_url.clone();
        }
        state.initialized = true;
    }

    let mut action = GitSyncModalAction::None;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && ctx.memory(|m| m.focused().is_none()) {
        action = GitSyncModalAction::Close;
    }

    egui::Area::new(egui::Id::new("git-sync-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(ctx.content_rect().min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(ctx.content_rect().size(), Sense::click());
            if resp.clicked() {
                action = GitSyncModalAction::Close;
            }
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));

            let panel = Rect::from_center_size(rect.center(), vec2(520.0, 320.0));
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

            body.label(
                RichText::new(t(locale, Key::GitSyncTitle))
                    .family(theme::medium())
                    .size(15.0)
                    .color(theme::ink()),
            );
            body.add_space(4.0);
            body.add(
                Label::new(
                    RichText::new(t(locale, Key::GitSyncDesc))
                        .size(12.0)
                        .color(theme::muted()),
                )
                .wrap(),
            );
            body.add_space(14.0);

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

            body.label(
                RichText::new(format!(
                    "{}: {}",
                    t(locale, Key::GitSyncStatusLabel),
                    status.indicator()
                ))
                .size(11.5)
                .color(theme::muted()),
            );
            if let Some(err) = &state.error {
                body.label(RichText::new(err).size(11.5).color(theme::bad()));
            } else if !state.status_text.is_empty() {
                body.label(
                    RichText::new(&state.status_text)
                        .size(11.5)
                        .color(theme::muted()),
                );
            }
            body.add_space(14.0);

            body.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if secondary_button(ui, None, t(locale, Key::GitSyncClose), 28.0).clicked() {
                    action = GitSyncModalAction::Close;
                }
                if secondary_button(ui, None, t(locale, Key::GitSyncSaveRemote), 28.0).clicked() {
                    match git_sync::set_remote(vault_dir, state.remote_input.trim()) {
                        Ok(url) => {
                            state.remote_input = url.clone();
                            state.error = None;
                            state.status_text = t(locale, Key::GitSyncRemoteSaved).to_string();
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
                if primary_button(ui, t(locale, Key::GitSyncSyncNow), 28.0).clicked() {
                    action = GitSyncModalAction::SyncNow;
                }
            });
        });

    action
}
