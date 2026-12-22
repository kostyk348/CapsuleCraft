//! Storage integrity report modal (roadmap A4 / S6).
//!
//! Shows the outcome of `project_verify::verify_project_vault` on the active
//! vault: capsule counts, broken links/parents, warnings and errors, plus a
//! PASSED/FAILED badge. Styled after [`super::faq`].

use egui::{
    vec2, Align, Frame, Label, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui,
    UiBuilder,
};

use crate::i18n::{t, Key, Locale};
use crate::project_verify::VerificationReport;
use crate::theme;
use crate::primary_button;

fn stat_card(ui: &mut Ui, label: &str, value: &str) {
    Frame::new()
        .fill(theme::sunken())
        .corner_radius(theme::RADIUS)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(170.0);
            ui.label(RichText::new(label).size(10.5).color(theme::muted()));
            ui.add_space(2.0);
            ui.label(
                RichText::new(value)
                    .family(theme::mono_bold())
                    .size(14.0)
                    .color(theme::ink()),
            );
        });
}

fn section(ui: &mut Ui, title: &str, items: &[String], color: egui::Color32) {
    if items.is_empty() {
        return;
    }
    ui.add_space(10.0);
    ui.label(
        RichText::new(format!("{} ({})", title, items.len()))
            .family(theme::medium())
            .size(12.5)
            .color(color),
    );
    ui.add_space(3.0);
    for item in items {
        ui.add(
            Label::new(
                RichText::new(format!("• {item}"))
                    .size(11.5)
                    .color(theme::muted()),
            )
            .wrap(),
        );
        ui.add_space(2.0);
    }
}

pub fn draw_verify_modal(
    show: bool,
    result: Option<&Result<VerificationReport, String>>,
    locale: Locale,
    ctx: &egui::Context,
) -> bool {
    if !show {
        return false;
    }

    let mut close = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }

    egui::Area::new(egui::Id::new("verify-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(ctx.content_rect().min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(ctx.content_rect().size(), Sense::click());
            if resp.clicked() {
                close = true;
            }
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));

            let panel_w = (rect.width() - 24.0).clamp(280.0, 760.0);
            let panel_h = (rect.height() - 48.0).clamp(320.0, 680.0);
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
                    .max_rect(panel.shrink(24.0))
                    .layout(Layout::top_down(Align::Min)),
            );

            body.label(
                RichText::new(t(locale, Key::VerifyTitle))
                    .family(theme::medium())
                    .size(19.0)
                    .color(theme::ink()),
            );
            body.add_space(2.0);
            body.add(
                Label::new(
                    RichText::new(t(locale, Key::VerifySubtitle))
                        .size(12.0)
                        .color(theme::muted()),
                )
                .wrap(),
            );
            body.add_space(8.0);

            ScrollArea::vertical()
                .max_height((panel.height() - 170.0).max(120.0))
                .auto_shrink([false, false])
                .show(&mut body, |ui| match result {
                    None => {
                        ui.add(
                            Label::new(
                                RichText::new(t(locale, Key::VerifyEmpty))
                                    .size(12.5)
                                    .color(theme::muted()),
                            )
                            .wrap(),
                        );
                    }
                    Some(Err(err)) => {
                        ui.label(
                            RichText::new(t(locale, Key::VerifyErrorTitle))
                                .family(theme::medium())
                                .size(14.0)
                                .color(theme::bad()),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            Label::new(
                                RichText::new(err)
                                    .family(theme::mono())
                                    .size(11.5)
                                    .color(theme::ink()),
                            )
                            .wrap(),
                        );
                    }
                    Some(Ok(report)) => {
                        ui.label(
                            RichText::new(t(locale, Key::VerifyTarget))
                                .size(10.5)
                                .color(theme::muted()),
                        );
                        ui.add(
                            Label::new(
                                RichText::new(report.vault_dir.display().to_string())
                                    .family(theme::mono())
                                    .size(11.0)
                                    .color(theme::faint()),
                            )
                            .wrap(),
                        );
                        ui.add_space(8.0);

                        let passed = report.is_success();
                        let (status, hint, color) = if passed {
                            (
                                t(locale, Key::VerifyPassed),
                                t(locale, Key::VerifyPassedHint),
                                theme::ok(),
                            )
                        } else {
                            (
                                t(locale, Key::VerifyFailed),
                                t(locale, Key::VerifyFailedHint),
                                theme::bad(),
                            )
                        };
                        Frame::new()
                            .fill(theme::fade(color, 0.14))
                            .corner_radius(theme::RADIUS)
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(status)
                                            .family(theme::mono_bold())
                                            .size(14.0)
                                            .color(color),
                                    );
                                    ui.add(
                                        Label::new(
                                            RichText::new(hint)
                                                .size(11.5)
                                                .color(theme::muted()),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                        ui.add_space(10.0);

                        ui.horizontal_wrapped(|ui| {
                            stat_card(
                                ui,
                                t(locale, Key::VerifyCapsules),
                                &format!("{} / {}", report.total_capsules, report.valid_capsules),
                            );
                            stat_card(
                                ui,
                                t(locale, Key::VerifyLinks),
                                &format!("{} / {}", report.total_links, report.resolved_links),
                            );
                        });

                        section(
                            ui,
                            t(locale, Key::VerifyBrokenLinks),
                            &report.broken_links,
                            theme::bad(),
                        );
                        section(
                            ui,
                            t(locale, Key::VerifyBrokenParents),
                            &report.broken_parents,
                            theme::bad(),
                        );
                        section(
                            ui,
                            t(locale, Key::VerifyWarnings),
                            &report.warnings,
                            theme::badge_beta(),
                        );
                        section(
                            ui,
                            t(locale, Key::VerifyErrors),
                            &report.errors,
                            theme::bad(),
                        );

                        if report.warnings.is_empty() && report.errors.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(t(locale, Key::VerifyClean))
                                    .size(11.5)
                                    .color(theme::faint()),
                            );
                        }
                    }
                });

            body.add_space(6.0);
            if primary_button(&mut body, t(locale, Key::Close), 30.0).clicked() {
                close = true;
            }
        });

    close
}
