//! Hierarchy tree rendering and search results for the sidebar.

use std::collections::HashSet;

use egui::{pos2, vec2, Align2, Color32, FontFamily, FontId, Rect, Sense, Stroke, Ui};

use crate::i18n::{t, Key, Locale};
use crate::icons::{self, Icon};
use crate::mime::Capsule;
use crate::search;
use crate::theme;
use crate::truncate_chars;
use crate::vault::PageTree;
use crate::{menu_header, menu_row, menu_separator, popover_frame, ShellAction};

use super::dnd::draw_drag_preview;

/// What the sidebar page-tree context menu was asked to do (C6). The shell
/// resolves the row to the current multi-selection (when the row belongs to
/// it) or to the row itself, then runs the corresponding page action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageContextAction {
    Rename,
    Duplicate,
    TogglePin,
    CopyLink,
    Export,
    Encrypt,
    Delete,
}

/// Multi-selection of sidebar page-tree rows (C6). Message-IDs are stored so
/// the selection survives index shuffles; `prune` drops deleted pages after a
/// reload.
#[derive(Default, Clone, Debug)]
pub struct MultiSelect {
    ids: Vec<String>,
    anchor: Option<String>,
}

impl MultiSelect {
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|existing| existing == id)
    }

    pub fn clear(&mut self) {
        self.ids.clear();
        self.anchor = None;
    }

    /// Ctrl-click: add/remove one page and make it the shift-range anchor.
    pub fn toggle(&mut self, id: &str) {
        if let Some(position) = self.ids.iter().position(|existing| existing == id) {
            self.ids.remove(position);
        } else {
            self.ids.push(id.to_string());
        }
        self.anchor = Some(id.to_string());
    }

    /// Shift-click: select the inclusive range from the anchor to `target_id`
    /// in `order` (the visible tree order). No anchor or a vanished anchor
    /// degrades to a plain toggle.
    pub fn shift_extend(&mut self, target_id: &str, order: &[String]) {
        if let Some(anchor) = self.anchor.clone() {
            if order.iter().any(|id| id == &anchor) {
                self.ids = shift_range(&anchor, target_id, order);
                return;
            }
        }
        // No usable anchor (first shift-click, or the anchor page vanished):
        // start a fresh selection at the target.
        self.ids.clear();
        self.ids.push(target_id.to_string());
        self.anchor = Some(target_id.to_string());
    }

    /// Drop ids whose pages no longer exist (delete/reload/switch vault).
    pub fn prune(&mut self, capsules: &[Capsule]) {
        self.ids
            .retain(|id| capsules.iter().any(|capsule| &capsule.message_id == id));
        if let Some(anchor) = &self.anchor {
            if !capsules.iter().any(|capsule| &capsule.message_id == anchor) {
                self.anchor = None;
            }
        }
    }
}

/// Inclusive range of ids between `anchor` and `target` in display order.
/// Falls back to just `target` when either end is not in the order.
pub fn shift_range(anchor: &str, target: &str, order: &[String]) -> Vec<String> {
    let Some(a) = order.iter().position(|id| id == anchor) else {
        return vec![target.to_string()];
    };
    let Some(b) = order.iter().position(|id| id == target) else {
        return vec![target.to_string()];
    };
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    order[lo..=hi].to_vec()
}

/// Message-IDs of the rows the tree is currently showing, in render order
/// (respecting collapsed folders). Used for shift-click ranges.
pub fn visible_page_order(
    tree: &PageTree,
    capsules: &[Capsule],
    collapsed: &HashSet<String>,
) -> Vec<String> {
    fn walk(
        tree: &PageTree,
        capsules: &[Capsule],
        collapsed: &HashSet<String>,
        parent: Option<usize>,
        out: &mut Vec<String>,
        depth: usize,
    ) {
        // Bounded recursion: a malformed tree cannot spin forever.
        if depth > 256 {
            return;
        }
        for &index in tree.children_of(parent) {
            let Some(capsule) = capsules.get(index) else {
                continue;
            };
            out.push(capsule.message_id.clone());
            if !collapsed.contains(&capsule.message_id) {
                walk(tree, capsules, collapsed, Some(index), out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    walk(tree, capsules, collapsed, None, &mut out, 0);
    out
}

#[allow(clippy::too_many_arguments)]
pub fn draw_page_nodes(
    ui: &mut Ui,
    capsules: &[Capsule],
    tree: &PageTree,
    parent: Option<usize>,
    depth: usize,
    selected: Option<usize>,
    collapsed: &mut HashSet<String>,
    dragged_page: &mut Option<usize>,
    drop_target: &mut Option<Option<String>>,
    multi: &mut MultiSelect,
    visible_order: &[String],
    pinned_ids: &[String],
    keyboard_menu: bool,
    action: &mut ShellAction,
    locale: Locale,
) -> Option<usize> {
    let mut clicked = None;
    for &index in tree.children_of(parent) {
        let capsule = &capsules[index];
        let has_children = !tree.children_of(Some(index)).is_empty();
        let key = capsule.message_id.clone();
        let is_collapsed = collapsed.contains(&key);
        let depth = depth.min(4);
        let indent = depth as f32 * 12.0;

        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        // A stable, explicit id: the drop-target probe and headless tests
        // address the row by it. egui suppresses `hovered()` on every widget
        // while a drag is in flight, so the row must be probed with
        // `contains_pointer()` instead.
        let response = ui.interact(
            rect,
            egui::Id::unique(("page-row", key.clone())),
            Sense::click_and_drag(),
        );

        if response.drag_started() && capsule.native {
            *dragged_page = Some(index);
        }


        let is_selected = selected == Some(index);
        let is_multi = multi.contains(&key);
        let is_dragged = *dragged_page == Some(index);

        let mut is_valid_drop_target = false;
        let mut is_cycle_target = false;
        if let Some(dragged) = *dragged_page {
            if dragged != index && response.contains_pointer() {
                if tree.is_descendant_of(index, dragged) {
                    is_cycle_target = true;
                } else {
                    is_valid_drop_target = true;
                    *drop_target = Some(Some(capsule.message_id.clone()));
                }
            }
        }

        if is_dragged {
            ui.painter().rect_stroke(
                rect,
                theme::RADIUS,
                Stroke::new(1.0, theme::fade(theme::line(), 0.4)),
                egui::StrokeKind::Inside,
            );
        } else if is_valid_drop_target {
            ui.painter().rect_stroke(
                rect,
                theme::RADIUS,
                Stroke::new(1.5, theme::accent()),
                egui::StrokeKind::Inside,
            );
            ui.painter()
                .rect_filled(rect, theme::RADIUS, theme::fade(theme::accent(), 0.15));
        } else if is_cycle_target {
            ui.painter().rect_stroke(
                rect,
                theme::RADIUS,
                Stroke::new(1.5, theme::bad()),
                egui::StrokeKind::Inside,
            );
            ui.painter()
                .rect_filled(rect, theme::RADIUS, theme::fade(theme::bad(), 0.15));
        } else if is_selected || is_multi {
            ui.painter()
                .rect_filled(rect, theme::RADIUS, theme::wash_selected());
            if is_selected {
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        pos2(rect.left() - 7.0, rect.top() + 7.0),
                        vec2(2.0, 16.0),
                    ),
                    0.0,
                    Color32::WHITE,
                );
            } else {
                ui.painter().rect_stroke(
                    rect,
                    theme::RADIUS,
                    Stroke::new(1.0, theme::accent()),
                    egui::StrokeKind::Inside,
                );
            }
            let should_scroll = ui.ctx().data(|data| {
                data.get_temp::<bool>(egui::Id::unique("sidebar-should-scroll"))
                    .unwrap_or(false)
            });
            if should_scroll {
                response.scroll_to_me(Some(egui::Align::Center));
            }
        } else if response.hovered() {
            ui.painter().rect_filled(rect, theme::RADIUS, theme::wash());
        }

        let chevron_rect = Rect::from_center_size(
            pos2(rect.left() + indent + 8.0, rect.center().y),
            vec2(14.0, 14.0),
        );
        let mut toggle = false;
        if has_children {
            let chev = ui
                .interact(
                    chevron_rect,
                    ui.scope_id().with(("page-chevron", index)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            icons::paint(
                ui.painter(),
                Rect::from_center_size(chevron_rect.center(), vec2(10.0, 10.0)),
                if is_collapsed {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronDown
                },
                theme::faint(),
            );
            toggle = chev.clicked();
        }

        let ink = if is_selected || is_multi || response.hovered() || is_valid_drop_target {
            Color32::WHITE
        } else if is_dragged {
            theme::faint()
        } else {
            theme::sidebar_ink()
        };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                pos2(rect.left() + indent + 25.0, rect.center().y),
                vec2(13.0, 13.0),
            ),
            Icon::Doc,
            ink,
        );

        let title_x = rect.left() + indent + 40.0;
        let title = if capsule.subject.trim().is_empty() {
            t(locale, Key::Untitled).to_string()
        } else {
            capsule.subject.clone()
        };
        let font = FontId::new(
            12.5,
            if is_selected || is_multi {
                theme::medium()
            } else {
                FontFamily::Proportional
            },
        );
        let clip = Rect::from_min_max(
            pos2(title_x, rect.top()),
            pos2(rect.right() - 18.0, rect.bottom()),
        );
        ui.painter().with_clip_rect(clip).text(
            pos2(title_x, rect.center().y),
            Align2::LEFT_CENTER,
            &title,
            font,
            ink,
        );

        if !capsule.native {
            icons::paint(
                ui.painter(),
                Rect::from_center_size(
                    pos2(rect.right() - 12.0, rect.center().y),
                    vec2(11.0, 11.0),
                ),
                Icon::Lock,
                theme::badge_beta(),
            );
        }

        // C6: right-click (or the Menu / Shift+F10 key on the selected row)
        // opens the same context menu. The open state lives in egui's popup
        // memory so a keyboard-opened menu stays anchored where it appeared.
        let mods = ui.input(|i| i.modifiers);
        let ctrl_click = mods.command || mods.ctrl;
        let shift_click = mods.shift;
        let secondary = response.secondary_clicked();
        if secondary && !is_multi {
            multi.clear();
        }
        let menu_trigger = secondary || (keyboard_menu && is_selected);
        let open_cmd = if menu_trigger {
            Some(egui::SetOpenCommand::Bool(true))
        } else if response.clicked() {
            Some(egui::SetOpenCommand::Bool(false))
        } else {
            None
        };
        let anchor_id = egui::Id::new(("page-menu-anchor", key.clone()));
        if menu_trigger {
            let pos = if secondary {
                ui.input(|i| i.pointer.interact_pos())
                    .unwrap_or_else(|| pos2(rect.left() + 12.0, rect.bottom()))
            } else {
                pos2(rect.left() + 12.0, rect.bottom())
            };
            ui.ctx().data_mut(|d| d.insert_temp(anchor_id, pos));
        }
        let anchor_pos = ui
            .ctx()
            .data(|d| d.get_temp::<egui::Pos2>(anchor_id))
            .unwrap_or_else(|| pos2(rect.left() + 12.0, rect.bottom()));
        let all_pinned = if is_multi && !multi.is_empty() {
            multi
                .ids()
                .iter()
                .all(|id| pinned_ids.iter().any(|pinned| pinned == id))
        } else {
            pinned_ids.iter().any(|pinned| pinned == &key)
        };
        let mut menu_action = None;
        egui::Popup::menu(&response)
            .frame(popover_frame())
            .open_memory(open_cmd)
            .anchor(egui::PopupAnchor::Position(anchor_pos))
            .show(|ui| {
                ui.set_min_width(220.0);
                menu_header(ui, &truncate_chars(&title, 30));
                if menu_row(
                    ui,
                    Some(Icon::Pen),
                    t(locale, Key::ContextRename),
                    None,
                    false,
                    true,
                    false,
                )
                .clicked()
                {
                    menu_action = Some(PageContextAction::Rename);
                }
                if menu_row(
                    ui,
                    Some(Icon::Copy),
                    t(locale, Key::ContextDuplicate),
                    None,
                    false,
                    true,
                    false,
                )
                .clicked()
                {
                    menu_action = Some(PageContextAction::Duplicate);
                }
                let (pin_icon, pin_label) = if all_pinned {
                    (Icon::ArrowDown, t(locale, Key::ContextUnpin))
                } else {
                    (Icon::ArrowUp, t(locale, Key::ContextPin))
                };
                if menu_row(ui, Some(pin_icon), pin_label, None, false, true, false).clicked() {
                    menu_action = Some(PageContextAction::TogglePin);
                }
                if menu_row(
                    ui,
                    Some(Icon::Copy),
                    t(locale, Key::ContextCopyLink),
                    None,
                    false,
                    true,
                    false,
                )
                .clicked()
                {
                    menu_action = Some(PageContextAction::CopyLink);
                }
                if menu_row(
                    ui,
                    Some(Icon::Download),
                    t(locale, Key::ContextExport),
                    None,
                    false,
                    true,
                    false,
                )
                .clicked()
                {
                    menu_action = Some(PageContextAction::Export);
                }
                if menu_row(
                    ui,
                    Some(Icon::Lock),
                    t(locale, Key::CmdLockPage),
                    None,
                    false,
                    true,
                    false,
                )
                .clicked()
                {
                    menu_action = Some(PageContextAction::Encrypt);
                }
                menu_separator(ui);
                if menu_row(
                    ui,
                    Some(Icon::Trash),
                    t(locale, Key::Delete),
                    None,
                    false,
                    true,
                    true,
                )
                .clicked()
                {
                    menu_action = Some(PageContextAction::Delete);
                }
            });
        if let Some(chosen) = menu_action {
            action.context_action = Some((chosen, index));
            action.row_click = true;
        }

        if toggle {
            if is_collapsed {
                collapsed.remove(&key);
            } else {
                collapsed.insert(key.clone());
            }
        } else if response.clicked() && dragged_page.is_none() {
            action.row_click = true;
            if shift_click {
                multi.shift_extend(&key, visible_order);
            } else if ctrl_click {
                multi.toggle(&key);
            } else {
                multi.clear();
                clicked = Some(index);
            }
        }

        if is_dragged {
            draw_drag_preview(ui, capsule);
        }

        let response = if is_cycle_target {
            response.on_hover_text(t(locale, Key::CannotDropInsideSelf))
        } else if is_valid_drop_target {
            response.on_hover_text(format!(
                "{} «{}»",
                t(locale, Key::MakeChildOf),
                capsule.subject
            ))
        } else if !capsule.native {
            response.on_hover_text(format!("{} (read-only)", capsule.subject))
        } else {
            response.on_hover_text(&capsule.subject)
        };
        let _ = response;

        if has_children && !is_collapsed {
            if let Some(child) = draw_page_nodes(
                ui,
                capsules,
                tree,
                Some(index),
                depth + 1,
                selected,
                collapsed,
                dragged_page,
                drop_target,
                multi,
                visible_order,
                pinned_ids,
                keyboard_menu,
                action,
                locale,
            ) {
                clicked = Some(child);
            }
        }
    }
    clicked
}

pub fn draw_search_row(
    ui: &mut Ui,
    capsules: &[Capsule],
    tree: &PageTree,
    index: usize,
    selected: Option<usize>,
    score: f32,
    snippet: Option<&str>,
    query: &str,
    locale: Locale,
) -> bool {
    let capsule = &capsules[index];
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
    let is_selected = selected == Some(index);
    if is_selected {
        ui.painter()
            .rect_filled(rect, theme::RADIUS, theme::wash_selected());
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(rect.left() - 7.0, rect.top() + 10.0), vec2(2.0, 18.0)),
            0.0,
            Color32::WHITE,
        );
        let should_scroll = ui.ctx().data(|data| {
            data.get_temp::<bool>(egui::Id::unique("sidebar-should-scroll"))
                .unwrap_or(false)
        });
        if should_scroll {
            response.scroll_to_me(Some(egui::Align::Center));
        }
    } else if response.hovered() {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::wash());
    }
    let ink = if is_selected || response.hovered() {
        Color32::WHITE
    } else {
        theme::sidebar_ink()
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(rect.left() + 15.0, rect.top() + 16.0),
            vec2(13.0, 13.0),
        ),
        Icon::Doc,
        ink,
    );
    let title = if capsule.subject.trim().is_empty() {
        t(locale, Key::Untitled).to_string()
    } else {
        capsule.subject.clone()
    };
    let title_clip = Rect::from_min_max(
        pos2(rect.left() + 30.0, rect.top()),
        pos2(rect.right() - 34.0, rect.top() + 24.0),
    );
    ui.painter().with_clip_rect(title_clip).text(
        pos2(rect.left() + 30.0, rect.top() + 15.0),
        Align2::LEFT_CENTER,
        &title,
        FontId::new(12.5, theme::medium()),
        ink,
    );
    let second = match snippet {
        Some(snippet) => truncate_chars(snippet, 40),
        None => tree
            .parent_of(index)
            .and_then(|parent| capsules.get(parent))
            .map(|parent| format!("in {}", truncate_chars(&parent.subject, 26)))
            .unwrap_or_else(|| "Root page".to_string()),
    };
    let clip = Rect::from_min_max(
        pos2(rect.left() + 30.0, rect.top() + 22.0),
        pos2(rect.right() - 4.0, rect.bottom()),
    );
    let painter = ui.painter().with_clip_rect(clip);
    let mut x = rect.left() + 30.0;
    let baseline = rect.top() + 30.0;
    for (segment, is_match) in search::highlight_matches(&second, query) {
        if segment.is_empty() {
            continue;
        }
        let color = if is_match {
            if is_selected || response.hovered() {
                Color32::WHITE
            } else {
                theme::ink()
            }
        } else {
            theme::faint()
        };
        let galley = painter.layout_no_wrap(segment, FontId::new(9.5, theme::mono()), color);
        let width = galley.size().x;
        if x > clip.right() {
            break;
        }
        painter.galley(pos2(x, baseline - galley.size().y / 2.0), galley, color);
        x += width;
    }
    ui.painter().text(
        pos2(rect.right() - 10.0, rect.top() + 15.0),
        Align2::RIGHT_CENTER,
        format!("{score:.1}"),
        FontId::new(9.0, theme::mono()),
        theme::faint(),
    );
    if !capsule.native {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                pos2(rect.right() - 12.0, rect.top() + 30.0),
                vec2(11.0, 11.0),
            ),
            Icon::Lock,
            theme::badge_beta(),
        );
    }
    let response = if capsule.native {
        response.on_hover_text(&capsule.subject)
    } else {
        response.on_hover_text(format!("{} (read-only)", capsule.subject))
    };
    response.clicked()
}

/// Walk up ancestors of `target` and remove each parent from `collapsed` so all folders are open.
pub fn expand_ancestors(
    target: usize,
    tree: &PageTree,
    capsules: &[Capsule],
    collapsed: &mut HashSet<String>,
) {
    let mut current = target;
    while let Some(parent) = tree.parent_of(current) {
        if let Some(parent_capsule) = capsules.get(parent) {
            collapsed.remove(&parent_capsule.message_id);
        }
        current = parent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_ancestors_removes_all_parents_from_collapsed() {
        let mut a = Capsule::blank("a@test".into(), "a.eml".into(), "A".into());
        let mut b = Capsule::blank("b@test".into(), "b.eml".into(), "B".into());
        let mut c = Capsule::blank("c@test".into(), "c.eml".into(), "C".into());
        b.parent_id = Some("a@test".into());
        c.parent_id = Some("b@test".into());
        let capsules = vec![a, b, c];
        let tree = PageTree::build(&capsules);

        let mut collapsed = HashSet::new();
        collapsed.insert("a@test".into());
        collapsed.insert("b@test".into());
        collapsed.insert("other@test".into());

        // Target is c (index 2)
        expand_ancestors(2, &tree, &capsules, &mut collapsed);

        assert!(!collapsed.contains("a@test"), "parent A must be expanded");
        assert!(!collapsed.contains("b@test"), "parent B must be expanded");
        assert!(
            collapsed.contains("other@test"),
            "unrelated folder remains collapsed"
        );
    }

    #[test]
    fn multi_select_ctrl_toggle_shift_range_and_prune() {
        let order: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let mut multi = MultiSelect::default();

        // Ctrl-click adds and removes; the last toggled id is the anchor.
        multi.toggle("b");
        multi.toggle("d");
        assert_eq!(multi.ids(), ["b".to_string(), "d".to_string()]);
        multi.toggle("b");
        assert_eq!(multi.ids(), ["d".to_string()]);
        multi.clear();
        assert!(multi.is_empty());

        // Shift-click selects the inclusive range in visible order.
        multi.toggle("b");
        multi.shift_extend("d", &order);
        assert_eq!(
            multi.ids(),
            ["b".to_string(), "c".to_string(), "d".to_string()]
        );
        multi.shift_extend("a", &order);
        assert_eq!(
            multi.ids(),
            ["a".to_string(), "b".to_string()],
            "range works backwards from the anchor too"
        );

        // No anchor (or vanished anchor): shift-click degrades to toggle.
        let mut fresh = MultiSelect::default();
        fresh.shift_extend("c", &order);
        assert_eq!(fresh.ids(), ["c".to_string()]);
        let mut stale = MultiSelect::default();
        stale.toggle("missing");
        stale.shift_extend("b", &order);
        assert_eq!(stale.ids(), ["b".to_string()]);
    }

    #[test]
    fn multi_select_prune_drops_deleted_pages_and_stale_anchor() {
        let mut a = Capsule::blank("a@test".into(), "a.eml".into(), "A".into());
        a.message_id = "a".into();
        let mut b = Capsule::blank("b@test".into(), "b.eml".into(), "B".into());
        b.message_id = "b".into();
        let mut c = Capsule::blank("c@test".into(), "c.eml".into(), "C".into());
        c.message_id = "c".into();

        let mut multi = MultiSelect::default();
        multi.toggle("a");
        multi.toggle("b");
        multi.toggle("c");
        // "b" is deleted; selection shrinks to a and c.
        multi.prune(&[a.clone(), c.clone()]);
        assert_eq!(multi.ids(), ["a".to_string(), "c".to_string()]);
        assert!(!multi.contains("b"));

        // Anchor was "c" (still present), so a shift-click still extends.
        let order: Vec<String> = ["a", "c"].iter().map(|s| s.to_string()).collect();
        multi.shift_extend("a", &order);
        assert_eq!(multi.ids(), ["a".to_string(), "c".to_string()]);

        // All pages gone: empty selection and anchor cleared (shift toggles).
        multi.prune(&[]);
        assert!(multi.is_empty());
        multi.shift_extend("a", &order);
        assert_eq!(multi.ids(), ["a".to_string()]);

        // Visible order skips collapsed children.
        let mut capsule_a = a;
        let mut capsule_b = b;
        capsule_b.message_id = "b".into();
        capsule_b.parent_id = Some(capsule_a.message_id.clone());
        let capsules = vec![capsule_a, capsule_b, c];
        let tree = PageTree::build(&capsules);
        let mut collapsed = HashSet::new();
        assert_eq!(
            visible_page_order(&tree, &capsules, &collapsed),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        collapsed.insert("a".to_string());
        assert_eq!(
            visible_page_order(&tree, &capsules, &collapsed),
            vec!["a".to_string(), "c".to_string()]
        );
    }
}
