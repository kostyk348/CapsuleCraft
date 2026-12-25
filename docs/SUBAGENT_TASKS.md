# ROADMAP → задачи для субагентов

Источник: [`docs/ROADMAP.md`](ROADMAP.md) (аудит v2.14.0). Составлено после проверки фактического
состояния репозитория: `v2.14.0` (`ba6c416`), нативный тестовый набор — 429 тестов на момент релиза; после волны 1 (S1–S4 + проводка) — 454 passed; после волны 2 — 465 passed; после волны 3 — 485 passed; после волны 4 — 517 passed; после волны 5 — 534 passed; после волны 6 (W6-wire) — 535 passed, 2 ignored; после волны 7 (issues #73/#74/#79/#80/#81, багфиксы канваса и таблиц) — 592 passed, 2 ignored; после волн 8–9 (#80 фаза 2 + статическая вики) — **683 passed, 2 ignored** (`cargo test --manifest-path native/Cargo.toml`).

Правила выдачи (обязательны для каждой карточки):

- **Одна карточка = один git-worktree + ветка** `task/<ID>-<slug>`; в `main` не пушить.
- **Владение файлами** — как в таблице ниже. Две карточки, у которых пересекается хотя бы один файл,
  не запускаются одновременно (особенно `native/src/main.rs`).
- **Без новых зависимостей** (только std и уже подключённые крейты из `native/Cargo.toml`), офлайн,
  честная деградация при ошибке парсинга/отсутствии компонента, строки — в `i18n.rs` на RU и EN.
- **Проверка:** `cargo test --manifest-path native/Cargo.toml <фильтр>` (+ `cargo check --tests`).
  Локальный тулчейн на Windows-машине: `rust-toolchain` не закреплён, но `latex-rust 3.0.3`
  требует rustc ≥ 1.99 — обновить `rustup update stable-x86_64-pc-windows-gnu` и проверять
  `cargo +stable-x86_64-pc-windows-gnu test`; если сборка недоступна — написать это в отчёте,
  не выдавать непроверенное за зелёное.
- **Отчёт субагента:** файлы + строки, что сделано, вывод теста (числа), узкие места/риски.

> **Статус на 2026-12-23 (волна 5 влита):** S13 + S11-UI закрыты (ПКМ/Shift+F10-меню строк, Shift/Ctrl-мультивыбор, массовые duplicate/pin/delete через подтверждение, секция Views в сайдбаре, сохранение/применение/удаление `SavedView`, палитра `save_planning_view`); B5-core — `templates.rs` (шаблоны как `.eml`-страницы в папке Templates, save/list/delete/instantiate/seed, +9 тестов). Полный `cargo test`: **534 passed, 0 failed, 2 ignored** (lib и bin). Попутно: `PlanningState::default()` больше не читает `ui_state.json` (по умолчанию чистое состояние; приложение грузит фильтры через `from_persisted_ui()`), тесты `test_app()` пиннят `View::Page`, чтобы не гонялись через общий `ui_state.json`; починены harness-тесты сайдбара (Area без `set_min_size` обрезал строки после Views-секции) и проверка открытого меню (`egui::Popup::is_any_open`). Открыто: волна 6 — проводка C8 (move/copy/bundle), B9 (git-история/commit vault), B5 (список шаблонов в палитре/создание страницы), S14-B4 split panes.

> Попутно исправлен баг: `EditorAction::absorb()` терял `delete_block` и `toast` — клик «Удалить блок» теперь открывает подтверждение и удаляет блок.

## Волна 1 — параллельно (файлы не пересекаются)

| ID | Пункт ROADMAP | Владелец файлов | Суть и критерий приёмки | Оценка |
|---|---|---|---|---|
| **S1** ✅ | C4 | `native/src/search.rs` | Инкрементальное обновление BM25: `replace_doc(id, text)` (снять старые постинги, добавить новые) + тест паритета «инкремент vs полный `rebuild`» (топ-20 совпадает, оценки в пределах 1e-6). Без правок `main.rs`. | 0.5–1 д |
| **S2** ✅ | B8 (HTML) | `native/src/export.rs` | `page_html(...)`: самодостаточный HTML (инлайн-CSS, `<h1>`-`<h3>`, task-list, callout, code, таблицы, img как data-URI, формулы — SVG/аккуратный фолбэк на исходник `$…$`), экранирование HTML. Тесты на все виды блоков + math-фолбэк. PDF-экспорт не в этой карточке. | 1–2 д |
| **S3** ✅ | B6 | `native/src/planning.rs` | Time-blocking: опциональные `start`/`end` у задач, сериализация в `.eml`/JSON, `VEVENT` с `DTSTART`/`DTEND` в `build_ics`; задачи без времени не меняются; round-trip тест. | 0.5–1 д |
| **S4** ✅ | B7 (остаток) | `native/src/importers/office.rs` | Добавить `pptx` (слайд → заголовок + буллеты, заметки → callout, картинки по rels) и `odt` (`content.xml` → блоки); `document_kind` возвращает вид; тесты на минимальных zip-фикстурах, генерируемых в тесте (без бинарных файлов). Регистрация в диалоге/`main.rs` — отдельной карточкой у координатора. | 1–2 д |
| **S5** ✅ | A5 (доки) | `LIMITATIONS.md`, `docs/NATIVE_MAIN_DECOMPOSITION.md` | Честность документации под v2.14: добавить блоки `math`/`pdf_embed`/`drawio`/data-table, требование pdfium для PDF-embed, лимит 5000×128 и копию оригинала во вложении, фолбэк draw.io на raw XML, частичные пункты #77. `NATIVE_MAIN_DECOMPOSITION.md` врёт: заявляет `main.rs` ~1801 строка, по факту 5205 (и «старт 6494» — устарело); привести таблицы и цифры к `wc -l`. | 2–3 ч |

## Волна 2 — `native/src/main.rs` строго по одному (очередь)

| ID | Пункт ROADMAP | Владелец файлов | Суть и критерий приёмки | Оценка |
|---|---|---|---|---|
| **S6** ✅ | A4 | `main.rs`, `cli.rs`, `modals/*` | Оживить мёртвые `--verify-project <dir>` и `--ingest-project <dir>` в `main()` (exit 0/1 + отчёт), команда палитры «Проверить целостность хранилища…» + модалка отчёта (шаблон `modals/faq.rs`), тест на битую ссылку → exit 1. | 3–5 ч |
| **S7** 🟡 (A6 закрыт: `grid.rs` кэш таблиц + мемо формул; остался A7 undo) | A6 + A7 | `main.rs`, `blocks/grid.rs` | (A6) мемо результатов формул по `(table hash, cell)` с инвалидацией при правке; (A7) `PageSnapshot` покрывает вложения и `page_canvas`: вложение → Ctrl+Z убирает, штрих канваса → Ctrl+Z откатывает; существующие undo-тесты зелёные. | 4–6 ч |
| **S8** ✅ | C1–C4 | `main.rs`, `cli.rs`, `sidebar/*`, `views/*`, `blocks/grid.rs`, `i18n.rs` | Счётчик `revision` и мемо производных (`PageTree`, слова/треды, id→index, title), кэш edited-hint по `(page_id, mtime)`, условный `request_repaint` (без 5 FPS в простое; секундный тик только на относительное время/вотчер). **Плюс измерительная обвязка ROADMAP §9:** `--stress-vault N`, `--stress-blocks N`, `CAPSULECRAFT_FRAME_LOG=1` (ms на кадр + разбивка по секциям) — без неё C1–C5 нечем принимать. | 2–3 д |
| **S9** ✅ | A5 (тосты) | `main.rs`, `i18n.rs` | Локализовать захардкоженные английские тосты импорта (#77: `main.rs` ~2038, 2058, 2092, 2285–2318); grep английских литералов вне `i18n.rs` по затронутым путям пуст; RU/EN ключи. | 2–3 ч |

## Волна 3 — Studio и UX (после S8, файлы `views/*`/`sidebar/*`)

| ID | Пункт ROADMAP | Владелец файлов | Суть и критерий приёмки | Оценка |
|---|---|---|---|---|
| **S10** | B1–B2 | `views/project.rs` (новый), `sidebar/*`, `cli.rs` | `View::Project`: дашборд по `index.eml` + `IndexState` + `PlanningState` (мета, дерево модулей, реестр доков, техдолг, задачи, «последняя индексация»); действия: re-index, verify (S6), reveal, «изменилось с индексации» (mtime/size vs `.index_state.json`), пустое состояние с кнопкой. Snapshot-тест. | 3–4 д |
| **S11** | B3 | `planning_view.rs`, `ui_state.rs`, `sidebar/*` | Сохранённые представления планирования как `view`-блок в обычной `.eml`-странице (режим + фильтры); секция «Views» в сайдбаре; удалил страницу — удалилось представление; round-trip тест. | 1–2 д |
| **S12** ✅ (grid-кэш, doc без клонов, planning-мемо) | C5 | `document_view.rs`, `planning_view.rs`, `blocks/grid.rs`, `sidebar/*` | Убрать глубокие клоны блоков на кадр (рисовать на месте / заимствовать `&mut Value`), мемо `planning_view::collect` по ревизии, кэш inline-строк датагрида, при возможности `show_rows`. Приёмка: 400-блочная страница (`--stress-blocks 400`) скроллится 60 fps в release; счётчик `Value::clone` на нетронутых блоках = 0. | 2–4 д |
| **S13** | C6 | `sidebar/*`, `main.rs` | Контекстное меню строки + мультивыбор (Shift-click) + массовые операции (rename/duplicate/pin/delete/export/copy-`[[link]]`/move to…), клавиатурный путь открывает то же меню; удаление — через `confirm_delete`. | 1–2 д |
| **S14** 🟡 (C7 ✅ Gantt drag/zoom/фильтры; C9 ✅ поиск в PDF-вьюере; остались B4, B5, B9, C8) | C7–C9, B4, B5, B9 | `planning_view.rs`, `views/graph/*`, `blocks/pdf_embed.rs`, `main.rs` | Отдельными карточками: C7 полировка планирования (контекстное меню карточки, drag баров Гантта, фильтры переживают рестарт — связано с S11), C8 move/copy поддерева + bundle export/import, C9 поиск/выделение текста в PDF-вьюере, B4 split-pane, B5 пользовательские шаблоны как `.eml`, B9 локальный git-панель (только если `git` в PATH). B4 и B6 (S3) — повышенного UI-риска: отдельный issue + ревью. | 1–3 д каждая |

## Профилирование (измерительная часть, S8)

Чек-лист, который обязателен до/после C1–C5:

1. `--stress-vault N` — N синтетических капсул в памяти (по образцу `stress_capsules`, `main.rs:492`)
   без записи на диск.
2. `--stress-blocks N` — синтетическая страница: N абзацев + одна таблица 5000 строк + блок `math`.
3. `CAPSULECRAFT_FRAME_LOG=1` → в stderr: ms кадра + грубая разбивка (input / sidebar / doc /
   planning / graph / modals / autosave), вывод раз в секунду (агрегат avg/p95/max).
4. Замеры писать в `docs/PROFILING.md`: простой 30 с (CPU %), скролл 30 с на `--stress-blocks 400`
   (ms/кадр p95), планирование на 5k задач, открытие хранилища 10k страниц.

## Замеченные расхождения (уже исправлено / проверить субагенту)

- `README.md:18` и бейдж уже `429 passing` — замечание ROADMAP §9 про «355» устарело; счётчик
  тестов в тексте README тоже приведён к 429.
- `LIMITATIONS.md` под #77 не обновлялся (item 14 из §6) — входит в S5.
- `docs/NATIVE_MAIN_DECOMPOSITION.md` — цифры не соответствуют `wc -l native/src/main.rs` (5205).
- `native/src/i18n.rs:699` (`BlockPreservedHint`) всё ещё говорит, что сохранённый блок «открывается в веб-версии» — веб-движка нет с v2.9.0; поправить в S9.
- `docs/releases/v2.13.0.md` отсутствует (заметки 2.13.0 только в CHANGELOG.md) — при желании восстановить из CHANGELOG.
- S5 (LIMITATIONS.md, NATIVE_MAIN_DECOMPOSITION.md) закрыт: main.rs = 5205 строк, 93 .rs файла / 58 110 строк.
- A1 (drag-and-drop документов), A6 (кэш inline-строк), C3 (кэш пути pdfium) закрыты частично
  в v2.14.0 — в карточках S7 и S8 делать только незакрытые половины.


## Волна 4 — параллельно (файлы не пересекаются)

Статус-заголовки `page_bundle.rs`, `saved_views.rs`, `templates.rs`, `git_info.rs` объявлены в `main.rs`
до старта, поэтому субагенты не трогают `main.rs` (кроме S10+A7).

| ID | Пункт ROADMAP | Владелец файлов | Суть и критерий приёмки |
|---|---|---|---|
| **S10+A7** | B1–B2 + A7 | `main.rs`, `views/mod.rs`, `views/project.rs` (новый), `sidebar/*`, `views/palette.rs`, `cli.rs`, `i18n.rs` | `View::Project`: дашборд по `index.eml` + `IndexState` + `PlanningState` (мета, дерево модулей, реестр доков, техдолг, задачи, «последняя индексация»), действия re-index / verify (существующая модалка S6) / reveal / «изменилось с индексации» (mtime+size vs `.index_state.json`), пустое состояние для не-проектного хранилища; RU/EN. Плюс A7: `PageSnapshot` покрывает `attachments` и `page_canvas` (undo удаления вложения/штриха). |
| **S11-core** | B3 | `saved_views.rs` (заглушка уже объявлена), `planning.rs`, `views/planning_view.rs`, `ui_state.rs`, `vault.rs` | Модель `SavedView` (режим + фильтры + имя) и хранение как `view`-блок в обычной `.eml`-странице: `create/list/delete`, применение к `PlanningState`, round-trip тесты. UI-секция сайдбара — в волне 5. |
| **C8-core** | C8 | `page_bundle.rs` (заглушка объявлена), при необходимости `export.rs`/`importers/*` | Move/copy поддерева между двумя хранилищами (дети едут, `[[ссылки]]` переписываются) + bundle export/import zip (`.eml` + дети) с round-trip тестом на временных хранилищах. UI-команды — в волне 5. |
| **B9-core** | B9 | `git_info.rs` (заглушка объявлена) | Опциональная локальная git-осведомлённость через `std::process::Command` (`git` только если в PATH; отсутствие — мягкий `None`): `git_available`, `status_porcelain(vault)`, `changed_since_index` (mtime/size vs `.index_state.json`), `page_history(vault, id)`, `commit_vault`; тесты на temp-git-репозитории, skip если git нет. |


## Волна 5 — проводка Studio (файлы не пересекаются)

| ID | Пункт ROADMAP | Владелец файлов | Суть и критерий приёмки |
|---|---|---|---|
| **S13 + S11-UI** | C6 + B3 | `main.rs`, `views/sidebar/{mod,tree,dnd}.rs`, `views/palette.rs`, `views/planning_view.rs` (минимум), `views/mod.rs`, `saved_views.rs` (только фиксы), `i18n.rs` | C6: ПКМ/меню-клавиша по строке дерева → Rename/Duplicate/Pin/Delete/Export/Copy `[[link]]`, Shift/Ctrl-click мультивыбор, массовые операции, удаление через `confirm_delete` (батч), клавиатурный путь открывает то же меню. B3-UI: секция «Сохранить представление»/«Views» в сайдбаре: список `saved_views::list_saved_views`, клик применяет `apply_saved_view` и открывает Planning; сохранить текущие фильтры/режим Planning как view (команда палитры), удалить view; RU/EN ключи, тесты (мультивыбор, батч-удаление, сохранение/применение/удаление view). |
| **B5-core** | B5 | `templates.rs` (заглушка объявлена), при необходимости `vault.rs` (только если без него никак; согласовать — волна 5 владеет только `templates.rs`) | Пользовательские шаблоны как `.eml`-страницы в папке `Templates`: `Template { id/subject, blocks }`, `list_templates(&Vault)`, `save_template(&mut Vault, name, blocks)`, `delete_template`, `instantiate_template(&mut Vault, &Template, parent) -> Result<usize,String>`, опционально `seed_builtin_templates` из переданных снаружи определений; редактирование страницы-шаблона меняет результат instantiate, удаление убирает; round-trip тесты; UI-проводка — волна 6. |


## Волна 6 — остаток Studio (один владелец `main.rs`, остальное параллельно)

| ID | Пункт ROADMAP | Владелец файлов | Суть и критерий приёмки |
|---|---|---|---|
| **W6-wire** | C8 + B9 + B5 | `main.rs`, `views/sidebar/*`, `views/palette.rs`, `views/mime_view.rs`, `views/mod.rs`, `i18n.rs`, `templates.rs`/`page_bundle.rs`/`git_info.rs` (только фиксы) | Проводка ядер волны 4–5: (C8) команды палитры/меню «Переместить страницу в хранилище…», «Копировать в хранилище…», «Экспорт набора страниц (zip)…», «Импорт набора…» с диалогом папки/файла и тостами отчёта; (B9) секция «История git» в MIME-вьюере при `git_info::git_available()/is_repo` + команда «Закоммитить хранилище»; (B5) шаблоны из `templates::list_templates` в палитре/«Новая страница из шаблона» + сохранение текущей страницы как шаблона + удаление; RU/EN i18n; тесты пайплайнов и софт-деградации без git. |
| **B4-panes** | B4 | `main.rs`, `views/mod.rs`, `ui_state.rs`, `views/sidebar/*` — запускать строго ПОСЛЕ W6 (или отдельной волной) | Вторичная панель справа (graph/planning/вторая страница), минимальная ширина 980×640 без перекрытий, состояние в `ui_state`, без per-frame регрессий. |

> **W6-wire закрыт (2026-12-23):** палитра: `MovePageToVault`, `CopyPageToVault`, `ExportPageBundle`, `ImportPageBundle`, `SaveAsTemplate`, `CommitVault`, динамические `NewUserTemplate` (id `String`, `commands_with_templates`); помощники `NativeApp` с перезагрузкой без `save_selected` после внешних изменений, i18n RU/EN; MIME-вьюер показывает «Git history» (5-с кэш `page_history_cached`); `templates::save_template/instantiate_template` из палитры. Тест `wave6_bundle_copy_move_export_import_and_user_template` (копирование/экспорт/перенос/импорт между соседними хранилищами + сохранение страницы-шаблона и создание из неё). Открыт только S14-B4 (split panes).

## Волна 7 — открытые issues (2026-12-24, ветка от main `9a76584`)

Аудит и разбиение — [`docs/ISSUES_AUDIT.md`](ISSUES_AUDIT.md).

| ID | Issue | Владелец файлов | Суть и критерий приёмки |
|---|---|---|---|
| **I73-PS** | #73 | `scripts/verify-release.ps1` (новый), `docs/SIGNING.md` | PowerShell-близнец `verify-release.sh`: скачивает `SHA256SUMS.txt` + `.bundle`, `cosign verify-blob` с тем же identity-regexp/issuer, сверяет SHA-256 артефакта (позиционные `<tag> [artifact]`), совместим PS 5.1/pwsh 7; раздел в SIGNING.md; реальный прогон на v2.15.0 (cosign.exe из scratch) или явно отмеченный mock-прогон |
| **I74-EX** | #74 | `examples/export-to-markdown/**` (новый) | `export_to_markdown.py` (Python stdlib) + README + `sample-vault/` с 2–3 `.eml`; subject → `#`, body → текст, tags → YAML front matter; печатает count и команду; README упоминает встроенный `--export-markdown`; прогон на sample-vault |
| **N1-PASTE** | #80 (ядро) | `native/src/importers/paste.rs` (новый), `native/src/importers/mod.rs` | Чистый парсер вставленного Markdown/LLM/CSV/TSV в JSON-блоки: заголовки, абзацы, чекбоксы/списки → todo_list, цитаты → callout, fenced code → code_repl (`mermaid` — как код), `$$…$$`/`\[…\]` → math, markdown-таблицы и CSV/TSV → data_grid_view; inline `$…$` в тексте не трогать; лимиты; unit-тесты; без UI/i18n/main.rs |
| **T1-SUBTASKS** | #81 (ядро) | `native/src/planning.rs`, `native/src/blocks/todo.rs`, `native/src/i18n.rs` | `TodoItem`: `parent: Option<String>`, `source: Option<String>` (JSON `parent`/`source`, round-trip); todo-блок рисует подзадачи под родителем с отступом (защита от циклов/глубина), «Добавить подзадачу» в меню статуса, удаление родителя сносит потомков; ключи RU/EN; unit-тесты |
| **N2-RESEARCH** | #80 (фаза 2) | без правок кода (только отчёт) | Дизайн-мемо: inline `$…$` в абзацах, офлайн Mermaid, HTML→нативные блоки, кликабельные ссылки; факты с файлами/строками, оценка риска, предлагаемые фазы 7C |
