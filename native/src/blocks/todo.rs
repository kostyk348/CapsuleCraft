//! Todo / task checklist block renderer.

use std::collections::HashMap;

use egui::{vec2, FontFamily, FontId, Frame, Margin, RichText, TextEdit, Ui};
use serde_json::{json, Value};

use crate::i18n::{t, Key, Locale};
use crate::icons::Icon;
use crate::theme;
use crate::{
    checkbox, menu_header, menu_row, menu_separator, now_nanos, popover_frame, status_pill,
    text_button,
};

/// Deepest rendered indentation level for nested subtasks (top-level items
/// are depth 0). Deeper chains still render every item, pinned to this level.
pub const MAX_SUBTASK_DEPTH: usize = 8;
/// Horizontal indent per nesting level, in points.
const SUBTASK_INDENT: f32 = 16.0;

/// One rendered todo row: index into `data.items` plus its nesting depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TodoRow {
    pub index: usize,
    pub depth: usize,
}

fn parent_of(item: &Value) -> Option<&str> {
    item.get("parent")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|parent| !parent.is_empty())
}

fn id_to_index(items: &[Value]) -> HashMap<&str, usize> {
    let mut ids = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            if !id.is_empty() {
                ids.entry(id).or_insert(index);
            }
        }
    }
    ids
}

fn drain_stack(
    stack: &mut Vec<(usize, usize)>,
    children: &[Vec<usize>],
    visited: &mut [bool],
    rows: &mut Vec<TodoRow>,
) {
    while let Some((index, depth)) = stack.pop() {
        if visited[index] {
            continue;
        }
        visited[index] = true;
        rows.push(TodoRow {
            index,
            depth: depth.min(MAX_SUBTASK_DEPTH),
        });
        for &child in children[index].iter().rev() {
            stack.push((child, depth + 1));
        }
    }
}

/// Flatten `items` into render order: every child follows its parent at
/// depth+1. Orphans (unknown or empty parent id), self-parented rows and
/// parent cycles render as top-level rows; every input index appears exactly
/// once and depth is capped at [`MAX_SUBTASK_DEPTH`].
pub fn layout_items(items: &[Value]) -> Vec<TodoRow> {
    let len = items.len();
    let ids = id_to_index(items);
    let mut parent: Vec<Option<usize>> = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let target = *ids.get(parent_of(item)?)?;
            (target != index).then_some(target)
        })
        .collect();

    // Any row sitting on a parent cycle becomes a root so the traversal
    // below always terminates.
    let mut in_cycle = vec![false; len];
    for start in 0..len {
        let mut path: Vec<usize> = Vec::new();
        let mut cursor = Some(start);
        while let Some(node) = cursor {
            if let Some(pos) = path.iter().position(|&seen| seen == node) {
                for &member in &path[pos..] {
                    in_cycle[member] = true;
                }
                break;
            }
            path.push(node);
            cursor = parent[node];
        }
    }
    for (index, cyclic) in in_cycle.iter().enumerate() {
        if *cyclic {
            parent[index] = None;
        }
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); len];
    let mut roots = Vec::new();
    for index in 0..len {
        match parent[index] {
            Some(target) => children[target].push(index),
            None => roots.push(index),
        }
    }

    let mut rows = Vec::with_capacity(len);
    let mut visited = vec![false; len];
    let mut stack: Vec<(usize, usize)> = roots.iter().rev().map(|&root| (root, 0)).collect();
    drain_stack(&mut stack, &children, &mut visited, &mut rows);
    // Defensive: every row must render even if some path was unreachable.
    for index in 0..len {
        if !visited[index] {
            stack.push((index, 0));
            drain_stack(&mut stack, &children, &mut visited, &mut rows);
        }
    }
    rows
}

/// Indices of `root` and every descendant beneath it, in preorder. Cycle-safe:
/// each index is returned at most once.
pub fn subtree_indices(items: &[Value], root: usize) -> Vec<usize> {
    let len = items.len();
    if root >= len {
        return Vec::new();
    }
    let ids = id_to_index(items);
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); len];
    for (index, item) in items.iter().enumerate() {
        if index == root {
            continue;
        }
        if let Some(target) = parent_of(item).and_then(|parent| ids.get(parent).copied()) {
            if target != index {
                children[target].push(index);
            }
        }
    }
    let mut out = Vec::new();
    let mut visited = vec![false; len];
    let mut stack = vec![root];
    while let Some(index) = stack.pop() {
        if visited[index] {
            continue;
        }
        visited[index] = true;
        out.push(index);
        for &child in children[index].iter().rev() {
            stack.push(child);
        }
    }
    out
}

/// Remove `root` and all its descendants from `items`; returns how many rows
/// were removed.
pub fn remove_subtree(items: &mut Vec<Value>, root: usize) -> usize {
    let mut indices = subtree_indices(items, root);
    if indices.is_empty() {
        return 0;
    }
    indices.sort_unstable();
    indices.dedup();
    let removed = indices.len();
    for index in indices.into_iter().rev() {
        items.remove(index);
    }
    removed
}

/// Fresh subtask row matching the block schema: empty text, open status and
/// `parent` pointing at the task it was added under.
pub fn new_subtask_item(id: String, parent_id: &str) -> Value {
    json!({
        "id": id,
        "text": "",
        "done": false,
        "status": "todo",
        "priority": "normal",
        "parent": parent_id,
    })
}

pub fn draw_todo_block(ui: &mut Ui, block: &mut Value, locale: Locale) -> bool {
    let mut changed = false;
    let mut title = block
        .get("data")
        .and_then(|data| data.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let title_response = ui.add(
        TextEdit::singleline(&mut title)
            .font(FontId::new(15.0, theme::semibold()))
            .text_color(theme::ink())
            .frame(Frame::NONE)
            .margin(Margin::same(0))
            .desired_width(f32::INFINITY)
            .hint_text(t(locale, Key::BlockTodo)),
    );
    if title_response.changed() {
        block["data"]["title"] = json!(title);
        changed = true;
    }
    ui.add_space(7.0);

    let mut items = block
        .get("data")
        .and_then(|data| data.get("items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut items_changed = false;
    let rows = layout_items(&items);
    let mut pending_delete: Option<usize> = None;
    let mut pending_subtask_parent: Option<String> = None;

    if items.is_empty() {
        ui.label(
            RichText::new(t(locale, Key::NoTasks))
                .size(11.5)
                .color(theme::faint()),
        );
    }

    for row in &rows {
        let item_index = row.index;
        let Some(item) = items.get_mut(item_index) else {
            continue;
        };
        let mut done = item
            .get("status")
            .and_then(Value::as_str)
            .map(|status| status == "done")
            .or_else(|| item.get("done").and_then(Value::as_bool))
            .unwrap_or(false);
        let due = item
            .get("due")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut next_status: Option<String> = None;
        let mut delete = false;
        let mut add_subtask = false;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(1.0 + row.depth as f32 * SUBTASK_INDENT);
            if checkbox(ui, &mut done).changed() {
                item["done"] = json!(done);
                item["status"] = json!(if done { "done" } else { "todo" });
                items_changed = true;
            }

            let trailing = 56.0 + if due.is_empty() { 0.0 } else { 66.0 } + 8.0;
            let text_w = (ui.available_width() - trailing).max(80.0);
            let mut text = item
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let text_response = ui.add_sized(
                vec2(text_w, 22.0),
                TextEdit::singleline(&mut text)
                    .frame(Frame::NONE)
                    .margin(Margin::same(0))
                    .font(FontId::new(13.5, FontFamily::Proportional))
                    .text_color(if done { theme::muted() } else { theme::ink() }),
            );
            if text_response.changed() {
                item["text"] = json!(text);
                items_changed = true;
            }

            if !due.is_empty() {
                ui.label(
                    RichText::new(due)
                        .family(theme::mono())
                        .size(9.0)
                        .color(theme::faint()),
                );
            }

            let current = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or(if done { "done" } else { "todo" })
                .to_string();
            let status = status_pill(ui, &current);
            egui::Popup::menu(&status)
                .frame(popover_frame())
                .align(egui::RectAlign::BOTTOM_END)
                .show(|ui| {
                    ui.set_min_width(170.0);
                    menu_header(ui, t(locale, Key::TaskStatus));
                    for candidate in ["todo", "doing", "done"] {
                        if menu_row(
                            ui,
                            None,
                            t(
                                locale,
                                match candidate {
                                    "todo" => Key::StatusTodo,
                                    "doing" => Key::StatusDoing,
                                    _ => Key::StatusDone,
                                },
                            ),
                            None,
                            current == candidate,
                            true,
                            false,
                        )
                        .clicked()
                        {
                            next_status = Some(candidate.to_string());
                        }
                    }
                    menu_separator(ui);
                    if menu_row(
                        ui,
                        Some(Icon::Plus),
                        t(locale, Key::AddSubtask),
                        None,
                        false,
                        true,
                        false,
                    )
                    .clicked()
                    {
                        add_subtask = true;
                    }
                    menu_separator(ui);
                    if menu_row(
                        ui,
                        Some(Icon::Trash),
                        t(locale, Key::DeleteTask),
                        None,
                        false,
                        true,
                        true,
                    )
                    .clicked()
                    {
                        delete = true;
                    }
                });
        });

        if let Some(status) = next_status {
            item["status"] = json!(status);
            item["done"] = json!(status == "done");
            items_changed = true;
        }
        if add_subtask {
            let item_id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !item_id.is_empty() {
                pending_subtask_parent = Some(item_id);
            }
        }
        if delete {
            pending_delete = Some(item_index);
        }
    }

    if let Some(index) = pending_delete {
        if remove_subtree(&mut items, index) > 0 {
            items_changed = true;
        }
    }
    if let Some(parent_id) = pending_subtask_parent {
        items.push(new_subtask_item(
            format!("task_{}", now_nanos()),
            &parent_id,
        ));
        items_changed = true;
    }

    ui.add_space(6.0);
    if text_button(ui, Some(Icon::Plus), t(locale, Key::AddTaskShort), false).clicked() {
        items.push(json!({
            "id": format!("item_{}", now_nanos()),
            "text": "",
            "done": false,
            "status": "todo",
            "priority": "normal"
        }));
        items_changed = true;
    }

    if items_changed {
        block["data"]["items"] = Value::Array(items);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, parent: Option<&str>) -> Value {
        let mut value = json!({ "id": id, "text": id, "done": false, "status": "todo" });
        if let Some(parent) = parent {
            value["parent"] = json!(parent);
        }
        value
    }

    fn layout(items: &[Value]) -> Vec<(usize, usize)> {
        layout_items(items)
            .into_iter()
            .map(|row| (row.index, row.depth))
            .collect()
    }

    #[test]
    fn flat_lists_render_in_order_at_depth_zero() {
        let items = vec![item("a", None), item("b", None), item("c", None)];
        assert_eq!(layout(&items), vec![(0, 0), (1, 0), (2, 0)]);
    }

    #[test]
    fn children_follow_their_parent_with_indent() {
        // Deliberately out of order: grandchild, child, sibling, parent.
        let items = vec![
            item("c", Some("b")),
            item("b", Some("a")),
            item("d", Some("a")),
            item("a", None),
        ];
        assert_eq!(layout(&items), vec![(3, 0), (1, 1), (0, 2), (2, 1)]);
    }

    #[test]
    fn orphans_and_self_parents_render_at_top_level() {
        let items = vec![
            item("a", Some("missing")),
            item("b", Some("b")),
            item("c", Some("")),
            item("d", None),
        ];
        assert_eq!(layout(&items), vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
    }

    #[test]
    fn parent_cycles_render_as_top_level_without_looping() {
        let items = vec![
            item("a", Some("b")),
            item("b", Some("a")),
            item("c", Some("a")),
        ];
        // The cycle pair both become roots; c still nests under a.
        assert_eq!(layout(&items), vec![(0, 0), (2, 1), (1, 0)]);

        let ring = vec![
            item("a", Some("c")),
            item("b", Some("a")),
            item("c", Some("b")),
        ];
        let rows = layout(&ring);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|(_, depth)| *depth == 0));
        let mut indices: Vec<usize> = rows.iter().map(|(index, _)| *index).collect();
        indices.sort_unstable();
        assert_eq!(indices, vec![0, 1, 2]);
    }

    #[test]
    fn nesting_depth_is_capped_at_max() {
        let ids: Vec<String> = (0..12).map(|i| format!("n{}", i)).collect();
        let items: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| item(id, if i == 0 { None } else { Some(&ids[i - 1]) }))
            .collect();
        let rows = layout(&items);
        assert_eq!(rows.len(), 12);
        let depths: Vec<usize> = rows.iter().map(|(_, depth)| *depth).collect();
        assert_eq!(depths, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 8, 8]);
        assert_eq!(MAX_SUBTASK_DEPTH, 8);
    }

    #[test]
    fn removing_a_parent_removes_all_descendants() {
        let mut items = vec![
            item("a", None),
            item("b", Some("a")),
            item("c", Some("b")),
            item("d", Some("a")),
            item("e", None),
        ];
        assert_eq!(subtree_indices(&items, 0), vec![0, 1, 2, 3]);
        assert_eq!(remove_subtree(&mut items, 0), 4);
        let remaining: Vec<&str> = items
            .iter()
            .map(|value| value["id"].as_str().unwrap())
            .collect();
        assert_eq!(remaining, vec!["e"]);
        assert_eq!(remove_subtree(&mut items, 9), 0);
    }

    #[test]
    fn subtree_walk_survives_cycles() {
        let mut items = vec![
            item("a", Some("b")),
            item("b", Some("a")),
            item("c", Some("a")),
            item("d", None),
        ];
        let mut found = subtree_indices(&items, 0);
        found.sort_unstable();
        assert_eq!(found, vec![0, 1, 2]);
        assert_eq!(remove_subtree(&mut items, 0), 3);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "d");
    }

    #[test]
    fn new_subtask_row_has_expected_shape() {
        let row = new_subtask_item("task_42".into(), "a");
        assert_eq!(row["id"], "task_42");
        assert_eq!(row["text"], "");
        assert_eq!(row["done"], false);
        assert_eq!(row["status"], "todo");
        assert_eq!(row["parent"], "a");
        assert_eq!(row["priority"], "normal");
        let items = vec![item("a", None), row];
        assert_eq!(layout(&items), vec![(0, 0), (1, 1)]);
    }

    #[test]
    fn add_subtask_label_is_translated() {
        assert_eq!(t(Locale::Ru, Key::AddSubtask), "Добавить подзадачу");
        assert_eq!(t(Locale::En, Key::AddSubtask), "Add subtask");
    }
}
