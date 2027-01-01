# Богатый текстовый редактор и инлайн-разметка (Native Rich-Text Editor) — Руководство для мейнтейнера

Данный документ содержит полное архитектурное описание подсистемы визуального форматирования текста (In-place WYSIWYG / Typora-style inline formatting), чистого рендеринга (0% сырых тегов разметки) и блочной модели текстовых элементов в нативном клиенте CapsuleCraft / CapsuleOS.

---

## 1. Архитектурная концепция и цели (Vision & Principles)

В ранних версиях приложения редактирование текста представляло собой обычный многострочный ввод сырого Markdown с ручным набором тегов (`**жирный**`, `_курсив_`, `[[ссылка]]`). При этом в режиме просмотра писем или карточек пользователь сталкивался с визуальным шумом: служебные теги `###`, `**` и квадратные скобки оставались видны на экране.

### Ключевые принципы новой архитектуры:
1. **0% сырых тегов в режиме чтения (Clean Rendering):** 
   В окне просмотра писем (`MailView`), карточках заметок (`Callout`), аналитике Co-Thinker и неактивных блоках служебные символы синтаксиса `**`, `_`, `*`, `` ` ``, `[[`, `]]`, `](url)` полностью исключаются из текстового потока `egui::text::LayoutJob`. Пользователь видит только оформленный контент (жирный, курсив, моноширинный код, аккуратные ссылки).
2. **In-place Typora-style редактор (Inline Ghosting):** 
   Внутри активного поля редактирования (`TextEdit`) разделители не скрываются слепо (что приводило бы к рассинхронизации каретки ввода `egui`), а стилизуются полупрозрачным приглушенным цветом (`theme::FAINT`, прозрачность 45%). Сам форматируемый фрагмент сразу отображается жирным, наклонным или моноширинным шрифтом.
3. **Бесконфликтная вложенность стилей:** 
   Жирный и курсивный текст используют раздельные токены (`**` для bold, `_` для italic). Алгоритм `toggle_wrap` поддерживает многослойное наложение и изолированное снятие стилей (`**_жирный курсив_**` $\rightarrow$ снятие bold $\rightarrow$ `_курсив_`).
4. **Контекстный плавающий тулбар (Notion-style Bubble Bar):** 
   При выделении текста в параграфе или заголовке над выделением плавно всплывает тулбар с быстрыми действиями: `[ B ]`, `[ I ]`, `[[ ]]`, а также меню «Turn into…».

---

## 2. Диаграмма взаимодействия компонентов

```mermaid
flowchart TD
    subgraph Data ["Данные и хранилище (RFC 5322 .eml)"]
        RawText["Сырой текст в блоке / письме<br/>(Markdown-lite + WikiLinks)"]
    end

    subgraph CoreParsers ["Ядро парсинга и обертки"]
        Spans["links::inline_spans(text)<br/>Выделение токенов: Bold, Italic, BoldItalic, Code, WikiLink, ExternalLink"]
        Wrap["rich_text::toggle_wrap(text, start, end, prefix, suffix)<br/>Вложенное наложение и снятие маркеров"]
        Detect["rich_text::detect_smart_transform(text)<br/>Шорткаты #, ##, [], > на лету"]
    end

    subgraph RenderEngine ["Двойной движок рендеринга"]
        CleanLayout["links::layout_clean_job / layout_clean<br/>• Исключает разделители из LayoutJob<br/>• Применяется: MailView, Callout View, Cards"]
        EditorLayout["links::layout_job / layout<br/>• Ghosting разделителей (alpha 0.45)<br/>• Применяется: Paragraph TextEdit, Heading TextEdit"]
    end

    subgraph BlocksRuntime ["Блочный движок (native/src/blocks/)"]
        Heading["blocks/mod.rs: Heading<br/>• Enter перехват -> InsertBelow(Text)<br/>• Bubble Toolbar + Hotkeys"]
        Paragraph["blocks/mod.rs: Paragraph<br/>• Smart Prefix Morphing<br/>• SplitParagraph при трансформации выделения<br/>• Bubble Toolbar + Hotkeys"]
        Callout["blocks/callout.rs: Callout<br/>• View Mode: layout_clean<br/>• Edit Mode: двойной клик"]
    end

    RawText --> Spans
    Spans --> CleanLayout
    Spans --> EditorLayout
    EditorLayout --> Heading
    EditorLayout --> Paragraph
    CleanLayout --> Callout
    Heading --> Wrap
    Paragraph --> Wrap
    Paragraph --> Detect
```

---

## 3. Детальное описание подсистем

### 3.1. Токенизатор и рендерер разметки (`native/src/links.rs`)

Файл расширен структурированным токенизатором `inline_spans`:
```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineKind {
    BoldItalic,
    Bold,
    Italic,
    Code,
    WikiLink,
    ExternalLink { label_len: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSpan {
    pub start: usize,
    pub end: usize,
    pub delim_start_len: usize,
    pub delim_end_len: usize,
    pub kind: InlineKind,
}
```

* **Безопасность UTF-8:** Парсер работает по символьным итераторам и вызовам `starts_with`, гарантируя отсутствие паник на кириллических многобайтовых символах.
* **Функции генерации:**
  - `layout_job(text, size, wrap) -> LayoutJob`: формирует `LayoutJob` для редактора. Делимитеры рендерятся моноширинным уменьшенным шрифтом в цвете `theme::fade(theme::FAINT, 0.45)`.
  - `layout_clean_job(text, size, wrap) -> LayoutJob`: формирует чистый `LayoutJob` для режима просмотра. Служебные токены вообще не добавляются в `job.text`.
  - Обертки `layout(ui, ...)` и `layout_clean(ui, ...)` вызывают `ui.painter().layout_job(...)` и возвращают `Arc<Galley>`.

---

### 3.2. Автономный модуль интерактивного редактора (`native/src/rich_text.rs`)

Модуль инкапсулирует всю математику работы с выделениями и плавающими элементами:

* **`SavedSelection`**: структура, сохраняющая экранный прямоугольник (`Rect`) и байтовые границы (`b_start..b_end`) выделения в `ui.data()` между кадрами. Это решает классическую проблему `egui`: когда пользователь кликает по кнопке плавающего тулбара, текстовое поле теряет фокус, но сохраненное состояние позволяет применить форматирование именно к нужному диапазону байт.
* **`toggle_wrap(text, start, end, prefix, suffix)`**:
  - Распознает 4 сценария:
    1. Снятие стиля из комбинированной вложенности (например, снятие `**` из `**_мир_**` оставляет `_мир_`);
    2. Прямое снятие стиля, если само выделение начинается и заканчивается на маркер;
    3. Снятие стиля, если маркеры находятся непосредственно снаружи выделения;
    4. Оборачивание выделения в новые маркеры.
  - Автоматически выравнивает индексы по UTF-8 границам символов.
* **`detect_smart_transform(text)`**: анализирует первую строку на ввод Markdown-префиксов:
  - `# `, `## `, `### ` $\rightarrow$ заголовок соответствующего уровня;
  - `[] `, `- [ ] `, `* [ ] ` $\rightarrow$ чекбокс задачи;
  - `> ` $\rightarrow$ блок цитаты/заметки (Callout);
  - ` ``` ` $\rightarrow$ блок кода.
* **`draw_bubble_toolbar(ui, menu_id, selection_rect, locale)`**:
  - Отрисовывает аккуратный темный поповер над выделенным фрагментом с кнопками `[ B ]`, `[ I ]`, `[[ ]]` и селектором «Type ▲/▼».

---

### 3.3. Блочный движок и операции над структурой (`native/src/blocks/mod.rs`)

Enum `BlockOp` расширен операциями динамической модификации структуры заметки:
```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockOp {
    Up,
    Down,
    Delete,
    SetLevel(u8),
    TransformTo(BlockKind),
    InsertBelow(BlockKind, String),
    SplitParagraph {
        before: String,
        target_kind: BlockKind,
        target_level: Option<u8>,
        target_text: String,
        after: String,
    },
}
```

* **Автопереход по `Enter` в заголовке:**
  ```rust
  if text.contains('\n') || text.contains('\r') {
      let mut lines = text.splitn(2, |c| c == '\n' || c == '\r');
      let first = lines.next().unwrap_or("").to_string();
      let rest = lines.next().unwrap_or("").to_string();
      set_block_text(block, first);
      *op = Some(BlockOp::InsertBelow(BlockKind::Text, rest));
      return true;
  }
  ```
* **Разделение параграфа при трансформации выделения (`SplitParagraph`):**
  Если пользователь выделил фразу в середине абзаца и выбрал «H2», параграф разделяется на 3 блока: абзац до выделения, заголовок H2 и абзац после выделения. Если выделен весь абзац, выполняется простая замена через `TransformTo`.
* **Универсальная функция `transform_block`:**
  Извлекает текст из любого типа блока (`data.text`, `data.content`, `data.code` или объединение элементов `data.items`) и пересобирает блок в целевой тип без потери пользовательских данных.

---

### 3.4. Адаптация представлений (`native/src/views/`)

* **`document_view.rs`**:
  - Обрабатывает `BlockOp::InsertBelow` через `capsule.blocks.insert(index + 1, ...)`.
  - Обрабатывает `BlockOp::SplitParagraph` через `capsule.blocks.splice(index..=index, new_blocks)`.
* **`mail_view.rs`**:
  - В секции `native_body` блоки `paragraph` и `callout` выводятся через `links::layout_clean`, исключая показ Markdown-синтаксиса в письмах.
* **`blocks/callout.rs`**:
  - Поддерживает двойной клик для входа в редактирование. В режиме просмотра использует `links::layout_clean` и стилизует вложенные маркеры списков (`•`, `1.`) акцентным цветом карточки.

---

## 4. Рекомендации для мейнтейнеров по дальнейшему развитию

1. **Добавление нового инлайн-маркера (например, `~~зачеркнутый~~` или `==маркер==`):**
   - Добавьте вариант в enum `InlineKind` в `native/src/links.rs`.
   - В `inline_spans` зарегистрируйте проверку префикса и закрывающего символа.
   - В `layout_job` добавьте ветку с полупрозрачными маркерами и цветом/перечеркиванием (`strikethrough: Stroke`).
   - В `layout_clean_job` добавьте добавление только внутреннего текста без маркеров.
   - В `rich_text::draw_bubble_toolbar` добавьте кнопку на тулбар при необходимости.

2. **Добавление нового типа блока в меню «Turn into…»:**
   - В `rich_text::draw_bubble_toolbar` добавьте пункт в выпадающий список `menu_item(ui, "badge", "Label")`.
   - В `blocks/mod.rs` в сопоставлении `BubbleAction::TransformBlock(t_name)` сопоставьте имя с соответствующим `BlockKind`.
   - В `transform_block` добавьте ветку сборки JSON структуры нового блока.

3. **Регламент верификации изменений:**
   - Всегда запускайте тесты с флагом `-j 1`:
     ```powershell
     cargo test --manifest-path native/Cargo.toml -j 1
     ```
   - Запуск релизной компиляции:
     ```powershell
     cargo build --manifest-path native/Cargo.toml --release -j 1
     ```

---

## 5. Книжное форматирование, инлайн-картинки и редактируемый Callout (v2.18.0)

### 5.1. Инлайн-разметка v2 (`links.rs`)

`InlineKind` расширен: `Strike` (`~~…~~`), `Highlight` (`==…==`), `Underline`
(`++…++`), `Superscript` (`^…^`), `Subscript` (`<sub>`), `Image { alt_len }`
(`![alt](cid:…)`), плюс HTML-подобные теги из таблицы `INLINE_TAGS`:
`<b>/<strong>`, `<i>/<em>`, `<u>`, `<s>/<del>`, `<mark>`, `<code>`, `<sup>`,
`<sub>`.

- Рендеринг — один рекурсивный проход `append_inline(job, text, size, style, ghost)`:
  - `ghost = true` (редактор): разделители выводятся приглушённым моно
    (25 % alpha) и **всё содержимое байт-в-байт совпадает с исходным текстом**
    — курсор `TextEdit` не съезжает;
  - `ghost = false` (чтение/письмо/экспорт): разделители удаляются, остаётся
    только стилизованный текст;
  - вложенные стили работают: внутренний текст спана рекурсивно сканируется
    с накопленным `InlineStyle` (`**bold _italic_**` → semibold + italics).
- `InlineStyle::apply` и `styled_format` задают `strikethrough: Stroke`,
  `underline: Stroke`, `background` для `code`/`highlight`, `valign = TOP`
  для superscript; `Image` в чистом режиме даёт `🖼 alt`.
- `inline::scan` пропускает `![alt](target)` как обычный текст, чтобы абзац с
  картинкой не уходил в preview-режим математики.

### 5.2. Клавиатура и мышь в текстовых блоках (`blocks/mod.rs`)

- `draw_text_block` — общий рендерер заголовков и абзацев:
  - `Enter` (без модификаторов) при фокусе: делит текст по каретке и отдаёт
    `BlockOp::EnterSplit { before, after, next_kind }` (каретка в новом блоке);
    `---`/`***`/`___` + Enter → блок-разделитель + новый абзац;
  - `Backspace` в самом начале: `BlockOp::MergeWithPrev { current_text }`;
  - `Ctrl+B/I/U`, `Ctrl+E` (inline-код), `Ctrl+K` (wiki), `Ctrl+Shift+X/H`
    (strike/highlight): обрабатываются **до** `TextEdit::show`, правится
    `TextEditState` (выделение остаётся внутри марки) — курсор и фокус не
    теряются;
  - `request_block_focus(ui, block_id, caret)` / `take_block_focus_request`
    — вставленный блок (через меню, Enter-сплит, merge) получает фокус на
    следующем кадре;
  - `char_range_to_byte_range` исправлен (`>` вместо `>=`), поэтому свёрнутый
    диапазон (каретка) больше не улетает в конец строки.
- Глобальные `Ctrl+K` (палитра) и `Ctrl+E` (экспорт страницы) в `main.rs`
  срабатывают только когда ни одно текстовое поле не в фокусе.

### 5.3. Callout / Quote / Divider

- `blocks/callout.rs`: один клик по любому месту карточки (включая отступы и
  заголовок) включает редактирование; в режиме правки — `TextEdit` заголовка,
  `TextEdit` тела (с тем же `links::layout` и шорткатами) и 5 цветных точек
  тона; клик снаружи возвращает чистое превью (`links::layout_clean` +
  мини-разметка `# / ## / ###`, списки, нумерация). Пустой callout показывает
  подсказку и тоже кликабелен.
- `icon: quote` рисует тот же блок как книжную цитату (курсив, без заголовка).
- `BlockKind::Divider` (`type: "divider"`) — горизонтальная линейка с ромбом,
  рисуется `draw_divider_block`.

### 5.4. Картинки инлайнятся в `.eml` (`mime.rs`)

- `collect_inline_images(capsule)` собирает картинки из image-блоков и
  `![alt](cid:…)` в текстах (только существующие вложения).
- `assemble_eml` при наличии таких картинок оборачивает `text/html` в
  `multipart/related` (boundary `BOUNDARY_RELATED_…`): HTML-часть + части
  картинок (`Content-ID: <cid>`, `Content-Disposition: inline; filename=…`,
  `Content-Transfer-Encoding: base64`); в root-цикле эти вложения
  пропускаются (нет дублей).
- HTML-письмо (`generate_html`) — самодостаточная книжная страница: встроенный
  CSS (Georgia, ширина 720 px, светлая/тёмная схемы), заголовки/абзацы через
  общий `export::inline_html`, callout/quote, `hr.divider`, списки задач, код,
  таблицы из inline-`rows`, формулы, `<figure><img src="cid:…">` с подписью,
  аудио-транскрипт.
- `parse_attachments_depth` рекурсивно обходит вложенные multipart’ы, поэтому
  round-trip возвращает inline-картинки в `capsule.attachments`.

### 5.5. HTML-экспорт (`export.rs`)

`inline_html` (pub(crate)) понимает новые маркеры, безопасные теги
(`<b>/<i>/<u>/<s>/<del>/<mark>/<code>/<sup>/<sub>` — любые другие `<…>`
остаются экранированными) и `![alt](safe-url)` → `<img class="inline-img">`
(только `cid:`, `http(s)`, `data:image/`). `render_html_block` умеет
`divider` и `icon: quote`; в `HTML_STYLE` добавлены `mark`, `u`, `s`, `sup/sub`,
`hr.divider`, `img.inline-img`, `blockquote.quote`.

### 5.6. Верификация

- `cargo test --manifest-path native/Cargo.toml -j 1` → **707 passed, 0 failed,
  3 ignored** (3 ignored: 2 старых + `write_book_demo_vault`).
- Визуальная проверка: `cargo test --lib write_book_demo_vault -- --ignored`
  пишет `/tmp/cc-book-vault/book.eml`, затем
  `capsuleos-native --vault /tmp/cc-book-vault --snapshot /tmp/book-new.png --page 0 --locale ru`.
- В `.eml` проверено: 1 вхождение `multipart/related`, 0 — `Content-Disposition:
  attachment`, по одному inline-части с `Content-ID: <inline-pic>` и двумя
  `cid:inline-pic` ссылками в HTML (`<figure>` и инлайн-абзац).
