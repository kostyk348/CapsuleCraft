//! Static wiki/site export modal: site title, Paper/Slate theme and an output
//! folder, backed by [`crate::site_export`]. The modal only collects the
//! options; the shell performs the export and owns the toast/error state.

use egui::{
    vec2, Align, Frame, Label, Layout, Margin, Rect, RichText, Sense, Stroke, TextEdit, UiBuilder,
};

use crate::i18n::{t, Key, Locale};
use crate::site_export::SiteTheme;
use crate::theme;
use crate::{primary_button, secondary_button};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteExportAction {
    None,
    /// Export the site with the current fields (the shell validates).
    Export,
    /// Dismiss the modal without exporting.
    Cancel,
}

fn theme_chip(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let fill = if selected {
        theme::wash_selected()
    } else {
        theme::sunken()
    };
    let stroke = if selected {
        Stroke::new(1.5, theme::accent())
    } else {
        Stroke::new(1.0, theme::hairline().color)
    };
    let ink = if selected {
        theme::accent_ink()
    } else {
        theme::ink()
    };
    Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(theme::RADIUS)
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.label(
                RichText::new(label)
                    .family(theme::medium())
                    .size(12.0)
                    .color(ink),
            );
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Draw the site export modal. Returns [`SiteExportAction::Export`] when the
/// user confirms (the shell then validates/exportes), [`SiteExportAction::Cancel`]
/// on Esc, backdrop click or Cancel, otherwise `None`.
pub fn draw_site_export_modal(
    show: bool,
    title: &mut String,
    site_theme: &mut SiteTheme,
    dir: &mut String,
    error: &mut Option<String>,
    locale: Locale,
    ctx: &egui::Context,
) -> SiteExportAction {
    if !show {
        return SiteExportAction::None;
    }

    let mut action = SiteExportAction::None;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = SiteExportAction::Cancel;
    }

    egui::Area::new(egui::Id::new("site-export-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(ctx.content_rect().min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(ctx.content_rect().size(), Sense::click());
            if resp.clicked() {
                action = SiteExportAction::Cancel;
            }
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));

            let panel_w = (rect.width() - 24.0).clamp(280.0, 520.0);
            let panel_h = 340.0_f32.min((rect.height() - 24.0).max(280.0));
            let panel = Rect::from_center_size(rect.center(), vec2(panel_w, panel_h));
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
                RichText::new(t(locale, Key::SiteExportWindowTitle))
                    .family(theme::medium())
                    .size(15.0)
                    .color(theme::ink()),
            );
            body.add_space(14.0);

            // ---- Site title ---------------------------------------------
            body.label(
                RichText::new(t(locale, Key::SiteExportTitle))
                    .size(11.0)
                    .color(theme::muted()),
            );
            body.add_space(4.0);
            let title_resp = body.add(
                TextEdit::singleline(title)
                    .id(egui::Id::new("site_export_title"))
                    .hint_text("CapsuleCraft Wiki")
                    .font(egui::FontId::new(12.5, theme::mono()))
                    .desired_width(f32::INFINITY),
            );
            if title_resp.changed() {
                *error = None;
            }
            if title_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if dir.trim().is_empty() {
                    *error = Some(t(locale, Key::SiteExportFolderRequired).to_string());
                } else {
                    action = SiteExportAction::Export;
                }
            }
            body.add_space(12.0);

            // ---- Theme ---------------------------------------------------
            body.label(
                RichText::new(t(locale, Key::SiteExportThemeLabel))
                    .size(11.0)
                    .color(theme::muted()),
            );
            body.add_space(4.0);
            body.horizontal(|ui| {
                if theme_chip(ui, t(locale, Key::SiteExportThemePaper), *site_theme == SiteTheme::Paper)
                    .clicked()
                {
                    *site_theme = SiteTheme::Paper;
                    *error = None;
                }
                ui.add_space(6.0);
                if theme_chip(ui, t(locale, Key::SiteExportThemeSlate), *site_theme == SiteTheme::Slate)
                    .clicked()
                {
                    *site_theme = SiteTheme::Slate;
                    *error = None;
                }
            });
            body.add_space(12.0);

            // ---- Output folder ------------------------------------------
            body.label(
                RichText::new(t(locale, Key::SiteExportFolderLabel))
                    .size(11.0)
                    .color(theme::muted()),
            );
            body.add_space(4.0);
            body.horizontal(|ui| {
                let edit_w = (ui.available_width() - 104.0).max(120.0);
                let dir_resp = ui.add(
                    TextEdit::singleline(dir)
                        .id(egui::Id::new("site_export_dir"))
                        .font(egui::FontId::new(11.5, theme::mono()))
                        .desired_width(edit_w),
                );
                if dir_resp.changed() {
                    *error = None;
                }
                if dir_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if dir.trim().is_empty() {
                        *error = Some(t(locale, Key::SiteExportFolderRequired).to_string());
                    } else {
                        action = SiteExportAction::Export;
                    }
                }
                if secondary_button(ui, None, t(locale, Key::SiteExportBrowse), 26.0).clicked() {
                    let start = if dir.trim().is_empty() {
                        std::path::PathBuf::from(".")
                    } else {
                        std::path::PathBuf::from(dir.trim())
                    };
                    if let Some(folder) = crate::util::dialog::FileDialog::new()
                        .set_title(t(locale, Key::SiteExportFolderLabel))
                        .set_directory(&start)
                        .pick_folder()
                    {
                        *dir = folder.to_string_lossy().to_string();
                        *error = None;
                    }
                }
            });

            if let Some(message) = error.as_deref() {
                body.add_space(8.0);
                body.add(
                    Label::new(RichText::new(message).size(11.5).color(theme::bad())).wrap(),
                );
            }

            body.add_space(16.0);
            body.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, t(locale, Key::SiteExportRun), 28.0).clicked() {
                    action = SiteExportAction::Export;
                }
                ui.add_space(8.0);
                if secondary_button(ui, None, t(locale, Key::Cancel), 28.0).clicked() {
                    action = SiteExportAction::Cancel;
                }
            });
        });

    action
}
