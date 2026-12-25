# Аудит открытых issues CapsuleCraft — 2026-12-24

Состояние на `main` = `9a76584` (после v2.15.0 и перелицензирования в MITPA-1.3).
Открыто 5 issues:
[#81](https://github.com/kostyk348/CapsuleCraft/issues/81),
[#80](https://github.com/kostyk348/CapsuleCraft/issues/80),
[#79](https://github.com/kostyk348/CapsuleCraft/issues/79),
[#74](https://github.com/kostyk348/CapsuleCraft/issues/74),
[#73](https://github.com/kostyk348/CapsuleCraft/issues/73).

## Сводка

| # | Тип | Вердикт аудита | Что делаем | Волна |
|---|---|---|---|---|
| **#79** | bug (v2.14) | **Уже исправлено в v2.15.0** коммитом `50a3d73`: `EditorAction::absorb` переносит `delete_block`, `main.rs` ставит `confirm_block`, подтверждение вызывает `delete_block_now` → `capsule.blocks.remove(i)` | Проверить регрессией, ответить/закрыть issue | проверка (без агента) |
| **#73** | docs/enhancement | Готово к исполнению. Блокер DoD: на машине нет `cosign` и `pwsh` (есть Windows PowerShell 5.1); `cosign.exe` можно скачать в scratch | `scripts/verify-release.ps1` + раздел в `docs/SIGNING.md`, реальный прогон против v2.15.0 | **7A** |
| **#74** | docs/enhancement (good first issue) | Готово к исполнению. В приложении уже есть CLI `--export-markdown <папка> --vault <vault>`; issue просит именно **пример** автономного скрипта с README и sample-vault | `examples/export-to-markdown/` (Python stdlib, README, sample vault) + прогон | **7A** |
| **#80** | enhancement, крупная | Реализуемо по частям. Уже есть: `math`-блок (latex-rust), `drawio`, `code_repl`, `data_grid_view`, импорт XLS/XLSX/ODS/XLSB/CSV/MD файлами (`importers/office.rs`). Нет: paste из буфера/LLM-вывода в блоки, inline `$…$` в абзацах, Mermaid, HTML-страниц | Ядро: `importers/paste.rs` (Markdown/LLM/CSV/TSV/таблицы) → блоки | **7A** |
|  |  |  | Проводка paste в UI (палитра/hotkey через `ViewportCommand::RequestPaste` + `Event::Paste`) | **7B** |
|  |  |  | Inline math, Mermaid, HTML→blocks, ссылки — дизайн-мемо и отдельные фазы | research **7A**, потом 7C |
| **#81** | enhancement, крупная | Формулировка «email» неоднозначна; трактуем как `.eml`-страницу/письмо в Mail view. Уже есть: задачи в todo-блоках, `due`/`start`/`end`/`repeat`/`remindDaysBefore`/`snoozeUntil`/`blockedBy`, Planning (Agenda/Kanban/Gantt/календарь), напоминания, ICS; страница задачи — обычный `.eml` с блоками. Нет: подзадач (`parent`), привязки задачи к письму (`source`), команды «создать задачу из письма» | Ядро: `parent`+`source` в `TodoItem`, вложенный рендер подзадач в todo-блоке, i18n, тесты | **7A** |
|  |  |  | Проводка: команда палитры/Mail view «Создать задачу из письма» (новая страница задачи + ссылка на письмо, due-дата, заметки), отображение source | **7B** |

PR #20 (`feat(launcher): add PicoRunner web launch manifest`) — **не issue**, внешний draft PR. Аудит: репозиторий с v2.9.0 — только нативный шелл, `package.json`/Vite/`src-tauri` отсутствуют; PR ссылается на снятый веб-движок. Рекомендация: закрыть как устаревший, не вливать.

## #79 — Blocks cannot be deleted

- **Репро по описанию:** v2.14.0, Windows x64: добавить блок → удалить → блок остаётся.
- **Причина в v2.14.0:** `EditorAction::absorb` не переносил поле `delete_block` (и `toast`), поэтому после отрисовки `draw_document` `main.rs` видел `None` и подтверждение удаления не открывалось.
- **Текущее состояние `main`:** исправлено в `50a3d73` (волна 2, вошло в v2.15.0):
  - `views/document_view.rs:99` — `self.delete_block = other.delete_block.or(self.delete_block);`
  - `views/document_view.rs:511` — кнопка удаления выставляет `action.delete_block = Some(index)`
  - `main.rs:5455-5456` — `confirm_block = Some(block_index)`
  - `main.rs:5528-5538` — модалка `draw_confirm_delete`; подтверждение → `confirm_delete_now` → `delete_block_now` → `capsule.blocks.remove(block_index)` + `BlockDeleted` toast
  - тест `absorb_keeps_delete_block_and_toast` (`views/document_view.rs:1710`)
- **Что осталось:** проверить на актуальном `main` (`cargo test` фильтр delete/absorb), ответить в issue (fixed in v2.15.0, просьба перепроверить); при желании добавить headless-тест на полный путь `confirm_delete_now`, если такого нет.

## #73 — `scripts/verify-release.sh` needs a PowerShell twin

- **Факты:** `scripts/verify-release.sh` скачивает `SHA256SUMS.txt` + `.bundle`, проверяет `cosign verify-blob` с identity-regexp `https://github.com/kostyk348/CapsuleCraft/.github/workflows/release.yml@.*` и issuer `https://token.actions.githubusercontent.com`, опционально `SHA256SUMS.txt.asc` через gpg, сверяет sha256 артефакта из `SHA256SUMS.txt`.
- **План:** `scripts/verify-release.ps1 -Tag <tag> [-Artifact <path>]` (алиасы позиционных аргументов как в bash), совместимый PS 5.1 и pwsh 7: `Invoke-WebRequest`/`Invoke-RestMethod`, временный каталог с очисткой, `cosign verify-blob --bundle ... --certificate-identity-regexp ... --certificate-oidc-issuer ...`, `Get-FileHash -Algorithm SHA256`, понятные ошибки/коды возврата; блок в `docs/SIGNING.md` рядом с bash-примером.
- **Проверка:** Windows PowerShell 5.1; для реального прогона скачать `cosign-windows-amd64.exe` в scratch (не в репозиторий), прогнать на `v2.15.0` (например `CapsuleCraft_2.15.0_x64-setup.exe`), вывод приложить в отчёт/PR. Если cosign недоступен — прогнать с mock-cosign и явно отметить ограничение.

## #74 — Add a `.eml` → Markdown export example

- **Факты:** в приложении есть `--export-markdown <out> --vault <vault>` (`cli.rs:52`, `export::export_vault_markdown`) — полноценный экспорт блоков, таблиц, формул. Issue просит **автономный пример**: `examples/export-to-markdown/` со скриптом, который обходит vault, конвертирует каждый `.eml` в `.md` (subject → heading, body → text, tags → front matter) и печатает сводку (число файлов + использованная команда).
- **План:** `examples/export-to-markdown/export_to_markdown.py` (Python 3 stdlib: `email`, `pathlib`, `re`), README с двумя путями (скрипт и встроенный CLI), небольшой `sample-vault/` (2–3 `.eml` с разными блоками) — «sample vault из docs» в репозитории отсутствует, поэтому пример привозит свой фикстурный vault; прогон и вывод в README.
- **Ограничения:** скрипт — упрощённый пример (plain text из HTML/plain частей + список/чекбоксы), не замена полному экспортёру приложения.

## #80 — Multiple input support

Запрос: (1) копипаст из LLM (ChatGPT/NotebookLM) прямо в страницу с рендером встроенного LaTeX; (2) Mermaid-диаграммы, HTML-страницы, ссылки, CSV, XLS-листы рендерятся блоками.

- **Что уже есть:** импорт файлов `.xlsx/.xls/.xlsb/.ods/.csv/.md/.pptx/.odt` через «Import document…» (`importers/office.rs`, `DocumentKind`), `data_grid_view` с inline-строками и CSV-экспортом (`blocks/grid.rs`), math-блок (`blocks/math.rs`, latex-rust), drawio-блок, code_repl, ссылки `[[wiki]]` и URL в mail/рич-тексте. Inline `$…$` в абзацах НЕ рендерится (ROADMAP A3 в открытом состоянии).
- **Разбиение:**
  - **N1 (7A, ядро, без UI):** `importers/paste.rs` — чистый детерминированный парсер вставленного текста: Markdown-заголовки, абзацы, списки/чекбоксы → todo_list, цитаты → callout, fenced code → code_repl (mermaid сохраняется как code с `language: "mermaid"` до рендера), `$$…$$`/`\[…\]` → math-блок, markdown-таблицы → data_grid_view, сырой CSV/TSV → data_grid_view; inline `$…$` остаётся в тексте; лимиты размера; тесты. Формат блоков — как у `BlockKind::block`/`blocks/grid.rs`.
  - **N1-wire (7B):** палитра/горячая клавиша «Вставить как блоки» на `ViewportCommand::RequestPaste` + перехват `Event::Paste` в `main.rs`; преобразование только если текст структурирован, иначе обычная вставка; RU/EN i18n; интеграционный тест.
  - **N2 (7C, дизайн-мемо сейчас):** inline `$…$` в абзацах (сейчас абзац — egui `TextEdit`; нужен режим предпросмотра/лейаутер с кэшем latex-rust; экспорт сохраняет `$…$`), Mermaid offline (в Rust нет Mermaid-движка; boa JS без DOM/SVG; варианты: подмножество flowchart в egui или рендер через отдельный бинарь/CLI — решить отдельно), HTML-страницы (не рендерить веб-движок, а конвертировать в нативные блоки через расширение `mail::html_to_blocks`: заголовки/абзацы/списки/таблицы/ссылки), ссылки (кликабельные URL + preview-карточка без сети — осторожно с offline-first).
- **Конфликты:** ни один пункт не требует новых сетевых вызовов; «HTML rendering» в документ-вьюере уже помечен `HtmlRenderingNotice` — не ломать честность; Mermaid не обещать, пока нет офлайн-рендерера.

## #81 — Ability to create tasks out of an email

Запрос: задачи/подзадачи, связанные с (а) email, (б) календарной датой, (в) страницей с заметками и блоками.

- **Трактовка (зафиксирована):** «email» = письмо/`.eml`-страница в CapsuleCraft (включая импортированные письма и Mail view). Календарные даты и страница заметок уже есть: задача живёт в todo-блоке `.eml`-страницы, `due/start/end`, `repeat`, `remindDaysBefore`, ICS, Planning. Не хватает: **подзадач** и **явной связи задачи с письмом** + удобной команды создания.
- **T1 (7A, ядро):**
  - `planning.rs`: `TodoItem` получает `parent: Option<String>` (id родителя внутри того же todo-блока) и `source: Option<String>` (id/ссылка исходного письма/страницы); JSON-ключи `parent`, `source`, round-trip, валидация.
  - `blocks/todo.rs`: отрисовка подзадач под родителем с отступом (ограничение глубины/защита от циклов), пункт «Добавить подзадачу» в меню статуса, удаление родителя удаляет потомков; новые ключи i18n RU/EN (`AddSubtask`); unit-тесты на сборку дерева/циклы.
  - `i18n.rs`: только новые ключи подзадач (один владелец на волну).
- **T2 (7B, проводка):** команда палитры (и кнопка в Mail view для письма) «Создать задачу из письма»: создаёт новую `.eml`-страницу задачи с todo-блоком (текст из subject/тела письма, `source` = id/slug письма, `due` = сегодня или запрошенная дата), заметками (цитата письма/ссылка `[[письмо]]`), открывает её; привязка отображается в планировании/ICS; тесты.
- **Конфликты:** `main.rs` — только владелец T2 в 7B; T1 его не трогает. `i18n.rs` — владелец T1 в 7A, у N1-wire/T2 свои добавления в 7B (очередь/один владелец).

## Волна 7A — запущено (субагенты, отдельные worktree/ветки)

1. `task/73-verify-release-ps1` — `scripts/verify-release.ps1`, `docs/SIGNING.md`.
2. `task/74-export-markdown-example` — `examples/export-to-markdown/**`.
3. `task/80-paste-blocks-core` — `native/src/importers/paste.rs`, `native/src/importers/mod.rs`.
4. `task/81-task-subtasks-core` — `native/src/planning.rs`, `native/src/blocks/todo.rs`, `native/src/i18n.rs`.
5. read-only дизайн-мемо по #80 phase 2 (inline math / Mermaid / HTML / links).

**Итог 7A (2026-12-24):** все ветки влиты в `main`; `cargo test --manifest-path native/Cargo.toml` — **566 passed, 0 failed, 2 ignored** (lib и bin). #73 и #74 закрыты с комментариями и реальными прогонами; #79 закрыт (регрессия `confirming_block_delete_removes_the_block`). Открыты #80 и #81 до проводки 7B. Дизайн-мемо по фазе 2 #80 — `docs/ISSUES_80_DESIGN.md`.

## Жалобы пользователя после волны 7A (2026-12-24)

1. **Лаги в канвасе.** В `blocks/canvas.rs::draw_canvas_block` каждый кадр глубоко клонируется `Vec<Value>` элементов (`:529-534`), а в page-режиме `views/document_view.rs:378-396` дополнительно клонирует весь `page_canvas` (и ещё раз при изменении); для каждого элемента создаются `String`-клоны id; взаимодействия/отрисовка идут по всем элементам без culling; штрихи свободного пера перерисовываются целиком, `get_temp` клонирует растущий stroke каждый кадр. Задача `bug/canvas-lag` — убрать клоны (move/take), добавить culling и облегчить stroke-рендер, замерить/закрепить тестами.
2. **Импортированная таблица/Excel не подстраивается под экран.** `blocks/grid.rs:556-557`: `cell_width = ((available_width - 24) / columns - 8).max(70.0)` — минимум 70 px на колонку. При 10+ колонках таблица шире страницы и уезжает в горизонтальный скролл. Задача `bug/grid-fit-width` — адаптивная ширина колонок (сжать под доступную ширину, разумный минимум/порог, для очень широких — горизонтальный скролл), тесты на 1/5/12/30 колонок.


## Итог волны 7B и релиза v2.16.0 (2026-12-24)

- **#81** — ядро и проводка влиты: `TodoItem.parent/source`, вложенные подзадачи с защитой от циклов/сирот, «Добавить подзадачу»; команда палитры и кнопка Mail-вью «Создать задачу из письма» создают связанную страницу задачи (`source`, `due` = сегодня, `From: [[…]]`, цитата тела до 400 символов). Готово к закрытию в v2.16.0.
- **#80** — фаза 1 готова: `importers/paste.rs`, Ctrl+V-автодетект структурированного текста, команда «Вставить как блоки»; фаза 2 (inline math, Mermaid, HTML, ссылки, CSV quoting) — дизайн-мемо `docs/ISSUES_80_DESIGN.md`, issue остаётся открытым.
- **Канвас** — убраны покадровые глубокие клоны JSON, добавлены culling, карта узлов для стрелок, децимация штрихов и bbox раз в кадр; 10 новых тестов; synthetic debug-бенч 150 узлов + 2000-точечный штрих: ~4.0 → ~2.87 мс/кадр.
- **Таблицы** — `grid_cell_width` адаптивный (мин. 40 px, gap 4/6 px): до ~20 колонок на 960 px без скролла, шире — горизонтальный скролл.
- Релиз **v2.16.0**: `cargo test` — 592 passed, 0 failed, 2 ignored; заметки `docs/releases/v2.16.0.md`.


## Волна 8–9 (2026-12-25): #80 фаза 2 закрыта, статическая вики

- **Inline math/links**: `blocks/inline.rs` + preview абзацев; `$…$` через `latex-rust` (кэш 256), клик — правка исходника; внешние ссылки только http/https/mailto, `[[wiki]]` через `document-link-nav`. Baseline приблизительный.
- **HTML-импорт**: `.html/.htm` в диалоге/drag-drop → нативные блоки (`importers/html.rs`); script/style/comment вырезаны, таблицы/картинки/CSS упрощены; оригинал — вложением; notice-callout.
- **Mermaid**: офлайн-подмножество flowchart (`blocks/mermaid.rs` + code_repl), ≤120 узлов/240 рёбер; остальное — фолбэк на исходник.
- **CSV quoting**: RFC 4180-парсер/сериализатор в `blocks/grid.rs`.
- **Статическая вики**: `site_export.rs` (страницы, темы Paper/Slate, `[[wiki]]`-ссылки, backlinks, дерево, клиентский поиск, `file://`), CLI `--export-site/--site-title/--site-theme`, палитра «Экспорт сайта-вики» + модалка с темой и выбором папки.
- **Тесты**: 683 passed, 0 failed, 2 ignored; попутно исправлены флаки (`audio_recorder::stop()` в простое, watcher в test_app).


## Hotfix v2.17.1 (2026-12-25)

- Жалоба пользователя: «при попытке импорта html - вылетело». Причина: `mail::decode_entities` резал `rest[..min(12)]` по байтам → panic «byte index 12 is not a char boundary» на `&` + кириллица/эмодзи (`R&D Привет`, `?a=1&b=Привет`). Исправлено безопасным поиском `;` по байтам без среза через UTF-8-символ; `strip_invisible` переведён на одну ASCII-lowered копию; добавлены регрессионные тесты (686 passed).
