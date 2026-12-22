# Декомпозиция монолита main.rs и модульная архитектура нативного клиента — Руководство для мейнтейнера

> **Статус на 2026-12-22 (v2.14.0):** цифры приведены к фактическому дереву (`wc -l`).
> `native/src/main.rs` — **5 205 строк**. Цель «~1 800 строк» **не достигнута**.
> Исторические «6 494 / 6 870» из ранней редакции оставлены только как оценка «до»
> и текущим деревом не подтверждаются.

Данный документ описывает модульный рефакторинг и декомпозицию монолитного файла
`native/src/main.rs`, выполненные в ветке `refactor/decompose-main` нативного клиента
CapsuleCraft / CapsuleOS, и фиксирует фактическое состояние дерева на v2.14.0.

---

## 1. Предпосылки и причины рефакторинга (Motivation & Pain Points)

До рефакторинга кодовая база нативного клиента (`native/src/main.rs`) представляла собой
классический монолит: в ранней редакции этого документа указано **6 494 строки** на старте
ветки (и «более 6 870 строк» до неё) — это историческая оценка, которую текущее дерево не
позволяет перепроверить. Фактическое состояние на 2026-12-22:
`wc -l native/src/main.rs` = **5 205 строк** — крупнейший одиночный файл в `native/src/`
(8,96 % от 58 110 строк во всех 93 `.rs`-файлах). Из них 320 строк (с 4886-й) занимают
встроенные тестовые модули `app_tests` и `qol_tests`.

Исторически в одном файле были смешаны 7 разнородных предметных областей:
1. **Блочный движок контента:** отрисовка и редактирование интерактивных блоков (Todo,
   Callout, Code, табличный Grid с CSV, векторный Canvas, Audio, Opponent/Debate).
2. **Модальные окна:** окна (`ConfirmDelete`, `McpConnect`, `Faq`, `ImapSync`, `CoThink`,
   Toast-уведомления).
3. **Боковая панель и навигация:** карточка хранилища, семантический и лексический BM25-поиск,
   иерархическое дерево страниц с Drag-and-Drop, контекстные действия.
4. **Просмотр и редактирование документа:** рендеринг документа, метаданные (теги, статус,
   дата, размер), панель двусторонних ссылок (backlinks, related pages), редактор бинарных
   вложений в MIME.
5. **Двухуровневая шапка (Two-Tier Chrome):** системный Titlebar первого уровня и рабочая
   лента Workspace Strip второго уровня, хлебные крошки.
6. **Дизайн-система и контролы:** кнопки, шевроны, чипы тегов, меню, поповеры, бейджи.
7. **Утилиты форматирования:** расчёт байт, форматирование дат, санитизация MIME/CID,
   определение дубликатов заголовков.

Часть этих областей действительно вынесена в модули (`blocks/`, `modals/`, `views/`,
`widgets/`, `util/`). Однако `main.rs` по-прежнему содержит точку входа desktop/Android
(`main`, `android_main`), состояние `NativeApp` и `eframe::App::update`, оркестрацию,
шаблоны (`PageTemplate`, hobonichi), `PageSnapshot`/undo, связывание модулей и тесты —
поэтому файл остаётся крупнейшим в проекте.

### Ключевые проблемы монолитной структуры:
* **Перегрузка контекста при разработке:** любая попытка внедрения новой функциональности
  (например, rich-text WYSIWYG-редактора) сталкивалась с редактированием файла в тысячи
  строк, создавая риски коллизий и диффов на тысячи строк.
* **Высокая когнитивная сложность и связанность:** методы диспетчеризации модалок и блоков
  были напрямую размазаны по структуре `NativeApp`, прокидывая приватные поля во все
  вспомогательные функции.
* **Затрудненный код-ревью и аудит:** изменения в логике таблицы или аудио-блока требовали
  модификации того же файла, где живет цикл событий `eframe::App::update`.

---

## 2. Цели и критерии успеха (Definition of Done)

* **Сокращение размера `main.rs`:** цель — уменьшение объёма с ~6 500 до **~1 800 строк**.
  **Факт на 2026-12-22: 5 205 строк — цель не достигнута** (на 3 405 строк больше цели,
  ×2,89 к целевому значению).
* **Строгая доменная изоляция:** разделение монолита на независимые модули по принципу
  единственной ответственности (SRP) выполнено частично: `blocks/`, `modals/`, `views/`,
  `widgets/`, `util/` вынесены, но значительная оркестрация остаётся в `main.rs`.
* **100% сохранение функциональности и контрактов:** проверяется тестами и CI; в рамках
  данной правки документа не перепроверялось.
* **100% прохождение тестов:** release notes v2.14.0 заявляют 429 native-тестов, зелёных в CI
  (native + Android); в исходниках `grep` находит 431 атрибут `#[test]`. В этом проходе
  `cargo test --manifest-path native/Cargo.toml -j 1` не запускался.
* **Чистая сборка релиза:** `cargo build --manifest-path native/Cargo.toml --release -j 1`
  в этом проходе не перепроверялась; см. CI и release notes v2.14.0.

---

## 3. Фактическая модульная архитектура (Modular Architecture)

Фактические размеры и состав (2026-12-22, `wc -l`): `native/src/` — **93 `.rs`-файла,
58 110 строк**. Ниже — основные подсистемы; `main.rs` всё ещё 5 205 строк.

```mermaid
flowchart TD
    App["NativeApp (native/src/main.rs)<br/>5 205 строк (wc -l, 2026-12-22)<br/>цель ~1 800 не достигнута"]

    subgraph BlocksSubsystem ["Подсистема блоков (native/src/blocks/) — 12 файлов, 10 365 строк"]
        direction TB
        B_Mod["mod.rs — 1 971<br/>BlockOp, BlockKind, add_block_menu, draw_block_row"]
        B_Math["math.rs — 704<br/>LaTeX (vendored latex-rust 3.0.3)"]
        B_Pdf["pdf_embed.rs — 872<br/>pdfium-страница + фолбэк в Integrations"]
        B_Drawio["drawio.rs — 2 078<br/>mxGraphModel + raw XML"]
        B_Grid["grid.rs — 811<br/>CSV + inline rows"]
        B_Canvas["canvas.rs — 2 294<br/>векторный холст"]
        B_Rest["todo.rs 192 · callout.rs 212 · code.rs 215<br/>audio.rs 447 · image.rs 457 · opponent.rs 112"]
    end

    subgraph ModalsSubsystem ["Модальные окна (native/src/modals/) — 12 файлов, 2 433 строки"]
        direction TB
        M_Mod["mod.rs — 24"]
        M_Core["confirm_delete.rs 71 · mcp_connect.rs 185 · faq.rs 121<br/>imap_sync.rs 196 · cothink.rs 170 · toasts.rs 52"]
        M_More["appearance.rs 240 · encrypt.rs 196 · integrations.rs 651<br/>onboarding.rs 378 · shortcuts.rs 149"]
    end

    subgraph ViewsSubsystem ["Представления (native/src/views/) — 15 файлов, 11 450 строк"]
        direction TB
        V_Sidebar["sidebar/ — 1 950 строк<br/>mod.rs 1 428 · tree.rs 413 · dnd.rs 109"]
        V_Doc["document_view.rs — 1 690 строк<br/>draw_document, meta, links, attachments"]
        V_Graph["graph/ — 1 856 строк<br/>5 файлов: mod, interaction, render_*"]
        V_Other["mod.rs 424 · mail_view.rs 660 · mime_view.rs 197<br/>palette.rs 1 700 · planning_view.rs 2 527 · threads_view.rs 446"]
    end

    subgraph WidgetsSubsystem ["Виджеты и хром (native/src/widgets/) — 4 файла, 1 404 строки"]
        direction TB
        W_Titlebar["titlebar.rs — 553<br/>draw_titlebar, workspace_strip, breadcrumbs"]
        W_Controls["controls.rs — 641<br/>кнопки, поповеры, бейджи, меню"]
        W_Nav["bottom_nav.rs — 203 · mod.rs 7"]
    end

    subgraph UtilSubsystem ["Утилиты (native/src/util/) — 2 файла, 290 строк"]
        direction TB
        U_Mod["mod.rs — 162<br/>format_date, human_bytes, truncate, is_duplicate_heading"]
        U_Dialog["dialog.rs — 128<br/>FileDialog"]
    end

    subgraph OtherSubsystem ["Прочие модули"]
        direction TB
        O_AI["ai/ — 6 файлов, 2 058 строк"]
        O_Importers["importers/ — 3 файла, 2 640 строк"]
        O_Graph["graph/ — 3 файла, 1 462 строки"]
        O_Root["Корневые модули native/src/*.rs<br/>кроме main.rs — 35 файлов, 20 803 строки"]
    end

    App --> BlocksSubsystem
    App --> ModalsSubsystem
    App --> ViewsSubsystem
    App --> WidgetsSubsystem
    App --> UtilSubsystem
    App --> OtherSubsystem
    V_Doc --> BlocksSubsystem
    V_Doc --> WidgetsSubsystem
    V_Sidebar --> WidgetsSubsystem
    W_Titlebar --> WidgetsSubsystem
```

---

## 4. Описание выделенных подсистем

### 4.1. Блочный движок контента (`native/src/blocks/`)

12 файлов, 10 365 строк. Логика работы со структурированными блоками вынесена в отдельный
модуль:

* **`mod.rs` (1 971 строка)**: определяет протокол взаимодействия через enum `BlockOp`
  (сейчас включает `Up`, `Down`, `Duplicate`, `Reorder`, `Delete`, `SetLevel`,
  `TransformTo`, `InsertBelow`, `SplitParagraph`, `AttachAudio`, `AttachImage`,
  `AttachFile`, `OpenViewer`, `RequestTranscribe`, `OpenViewerAt`, `OpenIntegrations`).
  Содержит меню добавления блоков `add_block_menu`, единую точку входа `draw_block_row`
  и диспетчер `draw_block_content`.
* **`math.rs` (704)**: LaTeX-блок на вендоренном `latex-rust` 3.0.3 (egui 0.37):
  типизация, клик-редактирование, живой предпросмотр, фолбэк на исходник при ошибке.
* **`pdf_embed.rs` (872)**: карточка страницы встроенного PDF через pdfium (пейджер, зум
  50/75/100 %, переход во весь экран); без pdfium предлагает каталог Integrations.
* **`drawio.rs` (2 078)**: нативный рендер `mxGraphModel` XML, декодирование сжатых
  `.drawio`, фолбэк на редактируемый raw XML; без нативного редактирования узлов.
- **`grid.rs` (811)**: табличный блок: CSV-вложение или inline `rows` в JSON,
  простой построчный CSV (без кавычек и встроенных запятых), расчёт ширин колонок, тесты.
* **`canvas.rs` (2 294)**: векторный холст: фигуры, соединительные стрелки, сетка,
  undo, marquee-выделение, свободный ввод; без группировки и обхода препятствий.
* **`image.rs` (457)**, **`audio.rs` (447)**, **`code.rs` (215)**, **`callout.rs` (212)**,
  **`todo.rs` (192)**, **`opponent.rs` (112)**: специализированные модули блоков.

### 4.2. Модальные окна и тосты (`native/src/modals/`)

12 файлов, 2 433 строки. Модальные диалоги вынесены из тела `NativeApp` в функции,
возвращающие типизированные действия (Action-паттерн):

* **`confirm_delete.rs` (71)**: `ConfirmDeleteAction { confirmed, cancelled }`.
* **`mcp_connect.rs` (185)**: `McpModalAction` (добавление, сохранение, удаление конфигурации MCP).
* **`imap_sync.rs` (196)**: `ImapModalAction` (сохранение конфига, синхронизация, тест соединения).
* **`cothink.rs` (170)**: `CoThinkModalAction` (запуск ИИ-сессии, сохранение заметки).
* **`faq.rs` (121)**: окно справки.
* **`toasts.rs` (52)**: всплывающие уведомления в правом нижнем углу.
* **`appearance.rs` (240)**, **`encrypt.rs` (196)**, **`integrations.rs` (651)**,
  **`onboarding.rs` (378)**, **`shortcuts.rs` (149)**: внешний вид, шифрование/блокировка
  страниц, каталог интеграций, онбординг, шпаргалка горячих клавиш.
* **`mod.rs` (24)**.

### 4.3. Боковая панель (`native/src/views/sidebar/`)

3 файла, 1 950 строк. Файла `native/src/views/sidebar_view.rs` больше нет;
`native/src/views/mod.rs` реэкспортирует модуль `sidebar` под именем `sidebar_view`.

* **`mod.rs` (1 428)**: `draw_sidebar`, `render_vault_menu_contents`, `draw_vault_dropdown`,
  `vault_switcher`, `vault_card`, `search_box`, `empty_pages`.
* **`tree.rs` (413)**: `draw_page_nodes`, `draw_search_row`, `expand_ancestors` —
  дерево заметок, раскрытие/сворачивание, результаты BM25 с подсветкой.
* **`dnd.rs` (109)**: `draw_root_drop_zone`, `draw_drag_preview`, `handle_drag_release` —
  Drag-and-Drop страниц.

### 4.4. Документ, метаданные и вложения (`native/src/views/document_view.rs`)

1 690 строк. Центральное представление документа:

* Типы `EditorAction` и `LinkContext`, `AttachmentAction`.
* `draw_document`, `document_meta`, `links_panel`, `attachments_editor`,
  `draw_empty_state`, `read_only_notice`, `inline_previews`.
* Вложения: добавление через системный диалог, удаление, расчёт base64, превью
  изображений/PDF и кнопка «Import into page» для офисных вложений.

### 4.5. Виджеты и дизайн-система (`native/src/widgets/`)

4 файла, 1 404 строки.

* **`titlebar.rs` (553)**:
  - `draw_titlebar`: системный Titlebar (32 px) с кнопкой сайдбара, брендом, хранилищем,
    зоной перетаскивания окна, статусом синхронизации IMAP, утилитами и кнопками окна Windows.
  - `draw_workspace_strip`: рабочая полоса разделов (34 px) с вкладками навигации и
    контекстными кнопками.
  - `draw_breadcrumbs`: хлебные крошки иерархии документа.
* **`controls.rs` (641)**: `primary_button`, `secondary_button`, `text_button`, `ghost`,
  `icon_button`, `crumb_button`, `checkbox`, `status_pill`, `tag_chip`, `popover_frame`,
  `info_popover`, `info_row`, `menu_header`, `menu_row`, `hud`, `caps`, `chevron`, `dot_sep`.
* **`bottom_nav.rs` (203)**: `draw_mobile_bottom_nav` — мобильная нижняя навигация.
* **`mod.rs` (7)**.

### 4.6. Вспомогательные утилиты (`native/src/util/`)

2 файла, 290 строк.

* **`mod.rs` (162)**: `folder_name`, `truncate_chars`, `truncate_to_width`, `format_date`,
  `format_date_long`, `human_bytes`, `status_label`, `now_nanos`, `block_data_text`,
  `set_block_text`, `is_duplicate_heading` + юнит-тест.
* **`dialog.rs` (128)**: обёртка `FileDialog` для выбора файлов/папок.

### 4.7. Дополнительные подсистемы (вне исходной пятёрки)

* **`native/src/ai/`** — 6 файлов, 2 058 строк (`ocr.rs`, `stt.rs`, `tts.rs`, `whisper.rs`,
  `custom.rs`, `mod.rs`).
* **`native/src/importers/`** — 3 файла, 2 640 строк (`office.rs` 1 829, `obsidian.rs` 809,
  `mod.rs` 2).
* **`native/src/graph/`** — 3 файла, 1 462 строки (раскладка/метрики графа).
* **`native/src/views/graph/`** — 5 файлов, 1 856 строк (входит в итог `views/`).
* Крупнейшие корневые модули: `project_parser.rs` 2 126, `mcp.rs` 2 029, `planning.rs` 1 320,
  `mime.rs` 1 301, `i18n.rs` 1 124, `links.rs` 1 098, `components.rs` 959, `theme.rs` 921,
  `cothinker.rs` 909, `vault.rs` 693, `search.rs` 634, `viewer.rs` 550, `export.rs` 548,
  `audio_recorder.rs` 548, `audio_player.rs` 507, `sync_imap.rs` 496, `icons.rs` 476,
  `mail.rs` 469, `rich_text.rs` 454, `pdf.rs` 350, `cli.rs` 335, `js_engine.rs` 325,
  `project_verify.rs` 290, `sync.rs` 231, `preview.rs` 210, `brand.rs` 210,
  `project_skill.rs` 193, `history.rs` 165, `daily.rs` 159, `capture.rs` 139, `crypto.rs` 118,
  `watch.rs` 101, `snapshot.rs` 79, `chrome.rs` 224, `ui_state.rs` 512. Всего 35 корневых
  файлов кроме `main.rs` — 20 803 строки.

---

## 5. Метрики «До и После» (Before vs After)

| Метрика | Было (ранняя редакция / ист.) | Сейчас (факт, `wc -l`, 2026-12-22) | Итог |
| :--- | :---: | :---: | :--- |
| **Размер `native/src/main.rs`** | 6 494 строки* | **5 205 строк** | −1 289 (−19,8 % к ист. оценке); **цель ~1 800 не достигнута**: +3 405 строк (×2,89 к цели) |
| **Файлов `.rs` в `native/src/`** | 20* | **93** (36 в корне + 57 в подкаталогах) | 58 110 строк всего |
| **Доля `main.rs`** | — | **8,96 %** | крупнейший одиночный файл |
| **`blocks/`** | 8 файлов* | **12 файлов, 10 365 строк** | 17,84 % кода |
| **`modals/`** | 7 файлов* | **12 файлов, 2 433 строки** | 4,19 % кода |
| **`views/`** (включая `sidebar/` и `graph/`) | — | **15 файлов, 11 450 строк** | 19,70 % (sidebar: 3 / 1 950 = 3,36 %; graph: 5 / 1 856 = 3,19 %) |
| **`widgets/`** | — | **4 файла, 1 404 строки** | 2,42 % |
| **`util/`** | — | **2 файла, 290 строк** | 0,50 % |
| **`importers/`** | — | **3 файла, 2 640 строк** | 4,54 % |
| **`ai/`** | — | **6 файлов, 2 058 строк** | 3,54 % |
| **`graph/` (корневой)** | — | **3 файла, 1 462 строки** | 2,52 % |
| **Остальные корневые модули (без `main.rs`)** | — | **35 файлов, 20 803 строки** | 35,80 % |
| **Тесты** | 102 passed* | release notes v2.14.0: 429 native tests, CI green; `grep` `#[test]` = 431 | в этом проходе `cargo test` не запускался |
| **Сборка релиза** | успешно* | в этом проходе не перепроверялась | см. CI / release notes v2.14.0 |

\* Цифры «До» взяты из ранней редакции документа (историческая оценка) и текущим деревом
не подтверждаются. Доли округлены до сотых: сумма долей даёт 100,01 % из-за округления.

---

## 6. Рекомендации для мейнтейнеров по дальнейшей разработке

1. **Добавление нового блока контента:**
   - Создайте файл `native/src/blocks/<my_block>.rs`.
   - Реализуйте функцию отрисовки (простые блоки —
     `pub fn draw_<my_block>_block(ui: &mut Ui, block: &mut Value, locale: Locale) -> bool`;
     блокам с вложениями/операциями передаются `attachments`, `op`, `pdfium` — см.
     `draw_block_content` в `native/src/blocks/mod.rs`).
   - Зарегистрируйте в `native/src/blocks/mod.rs` в enum `BlockKind` и вызове
     `draw_block_content` (и в `BlockKind::block`/меню, если блок создаётся из UI).
   - Для простых блоков файл `main.rs` модифицировать не требуется; для новых действий
     `BlockOp` их обработка в `main.rs` всё ещё может понадобиться.

2. **Добавление нового модального окна:**
   - Создайте файл `native/src/modals/<my_modal>.rs`.
   - Спроектируйте функцию отображения, возвращающую действие (enum или struct Action).
   - Зарегистрируйте модуль в `native/src/modals/mod.rs`.
   - В `main.rs` добавьте только вызов в соответствующую ветку `NativeApp::update`.

3. **Разработка Rich-Text редактора:**
   - Интеграция текстового WYSIWYG-движка локализована в
     `native/src/views/document_view.rs` и `native/src/rich_text.rs`, не затрагивая
     остальной шелл приложения.

4. **Регламент верификации изменений:**
   - Всегда компилировать и тестировать с флагом `-j 1`:
     ```powershell
     cargo check --manifest-path native/Cargo.toml -j 1
     cargo test --manifest-path native/Cargo.toml -j 1
     cargo build --manifest-path native/Cargo.toml --release -j 1
     ```
   - Проверять размеры и состав модулей фактическим `wc -l` (а не оценками из старых
     редакций документа):
     ```bash
     wc -l native/src/main.rs
     find native/src -name '*.rs' -print0 | xargs -0 wc -l
     ```
