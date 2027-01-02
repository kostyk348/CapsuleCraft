//! Localization for the native prototype.
//!
//! The web app keeps Russian as the source dictionary and English as the
//! mirror. This module does the same with a single table: every key carries
//! both strings, so parity is structural — a key without a translation does
//! not compile.
//!
//! The chosen locale is persisted outside the vault (`native-settings.json`),
//! because the vault itself stays pure `.eml`: no app state is allowed to leak
//! into the knowledge folder.

use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    Ru,
    En,
}

impl Locale {
    pub fn code(self) -> &'static str {
        match self {
            Locale::Ru => "ru",
            Locale::En => "en",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Locale::Ru => "RU",
            Locale::En => "EN",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Locale::Ru => Locale::En,
            Locale::En => Locale::Ru,
        }
    }

    /// Saved preference, else the OS language, else Russian.
    pub fn detect() -> Self {
        if let Some(saved) = read_settings().and_then(|raw| match raw.trim() {
            "ru" => Some(Locale::Ru),
            "en" => Some(Locale::En),
            _ => None,
        }) {
            return saved;
        }
        if let Ok(lang) = std::env::var("LANG") {
            if lang.to_lowercase().starts_with("ru") {
                return Locale::Ru;
            }
            return Locale::En;
        }
        Locale::Ru
    }

    pub fn persist(self) {
        let Some(dir) = settings_dir() else {
            return;
        };
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(
            dir.join("native-settings.json"),
            format!("{}\n", self.code()),
        );
    }
}

pub fn settings_dir() -> Option<PathBuf> {
    // AppImage / portable override, mirroring vault::app_data_dir().
    if let Ok(dir) = std::env::var("CAPSULECRAFT_CONFIG_DIR") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        return Some(PathBuf::from(appdata).join("com.capsuleos.app"));
    }
    if let Ok(home) = std::env::var("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(home).join("capsuleos"));
    }
    if let Ok(home) = std::env::var("HOME") {
        return Some(PathBuf::from(home).join(".config").join("capsuleos"));
    }
    // Mobile / container fallback: when standard desktop env vars are unset,
    // root settings under the app-private data directory (e.g. Android internal storage).
    Some(crate::vault::app_data_dir())
}

fn read_settings() -> Option<String> {
    let dir = settings_dir()?;
    fs::read_to_string(dir.join("native-settings.json")).ok()
}

macro_rules! strings {
    ($($key:ident => ($ru:literal, $en:literal)),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Key {
            $($key),*
        }

        impl Key {
            pub fn ru(self) -> &'static str {
                match self {
                    $(Key::$key => $ru),*
                }
            }

            pub fn en(self) -> &'static str {
                match self {
                    $(Key::$key => $en),*
                }
            }

            pub fn get(self, locale: Locale) -> &'static str {
                match locale {
                    Locale::Ru => self.ru(),
                    Locale::En => self.en(),
                }
            }

            /// Every key in declaration order — used by purism tests.
            pub fn all_keys() -> &'static [Key] {
                &[$(Key::$key),*]
            }
        }
    };
}

strings! {
    // Shell
    AppName => ("CapsuleCraft", "CapsuleCraft"),
    NativeBadge => ("NATIVE", "NATIVE"),
    Pages => ("Страницы", "Pages"),
    NewPage => ("Новая страница", "New page"),
    Vault => ("Хранилище", "Vault"),
    NoPageSelected => ("Страница не выбрана", "No page selected"),
    SearchPlaceholder => ("Поиск по хранилищу", "Search the vault"),
    NoMatches => ("Ничего не найдено", "No pages match"),
    Results => ("найдено", "found"),
    ClearSearch => ("Сбросить поиск", "Clear search"),
    CreatePageNamed => ("Создать страницу", "Create page"),
    ChangeFolder => ("Сменить папку…", "Change folder…"),
    ZeroDb => ("Zero-DB хранилище", "Zero-DB vault"),
    Watching => ("папка под наблюдением", "folder watched"),
    PageCount => ("стр. .eml", ".eml pages"),
    PageShort => ("стр.", "page"),
    PageRangeOf => ("из", "of"),
    SearchPagesHint => ("Поиск страниц", "Search pages"),
    PagesEmptyTitle => ("Страниц пока нет.", "No pages yet."),
    PagesEmptyNative => ("Нативных страниц в этом хранилище нет.", "No native pages in this vault."),
    DueDateHint => ("Срок: YYYY-MM-DD", "Due date: YYYY-MM-DD"),
    WordOne => ("слово", "words"),
    WordFew => ("слова", "words"),
    WordMany => ("слов", "words"),
    PageOne => ("страница", "page"),
    PageFew => ("страницы", "pages"),
    PageMany => ("страниц", "pages"),
    ReadOnlyCount => ("только чтение", "read-only"),
    Saved => ("Сохранено", "Saved"),
    SavedAt => ("Сохранено", "Saved"),
    Unsaved => ("Не сохранено", "Unsaved"),
    SaveFailed => ("Ошибка сохранения", "Save failed"),
    Reload => ("Перечитать с диска", "Reload from disk"),
    SaveNow => ("Сохранить (Ctrl+S)", "Save now (Ctrl+S)"),
    AllSaved => ("Всё сохранено", "All changes saved"),
    NewSubpage => ("Подстраница", "Subpage"),
    NewSubpageHint => ("Создать страницу внутри этой", "Create a page under this one"),
    Info => ("Инфо", "Info"),
    MimeAndPage => ("MIME и свойства страницы", "MIME and page details"),
    Untitled => ("Без названия", "Untitled"),
    Blocks => ("блоков", "blocks"),
    BlockOne => ("блок", "block"),
    BlockFew => ("блока", "block"),
    BlockMany => ("блоков", "blocks"),
    ThreadOne => ("тред", "thread"),
    ThreadFew => ("треда", "thread"),
    ThreadMany => ("тредов", "threads"),
    ReplyOne => ("ответ", "reply"),
    ReplyFew => ("ответа", "reply"),
    ReplyMany => ("ответов", "replies"),
    ImportedEmail => ("импортированное письмо", "imported email"),
    ReadOnly => ("ТОЛЬКО ЧТЕНИЕ", "READ-ONLY"),
    Attachment => ("вложение", "attachment"),
    Attachments => ("вложений", "attachments"),
    VaultOpened => ("Хранилище открыто", "Vault opened"),
    Reloaded => ("Перечитано", "Reloaded"),
    NewPageDone => ("Новая страница", "New page"),
    UntitledPage => ("Без названия", "Untitled"),

    // Navigation
    NavPage => ("Страница", "Page"),
    NavPlanning => ("Задачи", "Planning"),
    NavGraph => ("Граф", "Graph"),
    NavThreads => ("Треды", "Threads"),
    NavSearch => ("Поиск", "Search"),
    NavMime => ("MIME", "MIME"),
    NavPreview => ("Письмо", "Email"),
    NavProject => ("Проект", "Project"),
    PaletteHint => ("Команды и страницы", "Commands and pages"),
    PalettePlaceholder => ("Найти страницу или команду…", "Find a page or a command…"),
    PaletteActions => ("Действия", "Actions"),
    PaletteNavigation => ("Навигация", "Navigation"),
    PalettePages => ("Страницы", "Pages"),
    PaletteEmpty => ("Ничего не найдено", "Nothing matches"),
    CommandNewPage => ("Создать страницу", "Create page"),
    CommandNewPageHint => ("Пустая страница в корне", "Empty page at the root"),
    CommandUndo => ("Отменить", "Undo"),
    CommandRedo => ("Повторить", "Redo"),
    CommandExportPage => ("Экспорт .eml", "Export .eml"),
    CommandExportMarkdown => ("Экспорт Markdown", "Export Markdown"),
    CommandExportVault => ("Экспорт хранилища", "Export vault"),
    CommandImport => ("Импорт .eml", "Import .eml"),
    CommandImportObsidian => ("Импорт Obsidian / Markdown…", "Import Obsidian / Markdown…"),
    ImportObsidianTitle => ("Выберите папку хранилища Obsidian", "Select Obsidian Vault Folder"),
    ObsidianImportSummary => ("Импортировано из Obsidian", "Imported from Obsidian"),
    CommandLocale => ("Переключить язык", "Switch language"),
    CommandZenMode => ("Режим фокуса", "Zen mode"),
    ZenModeEntered => ("Режим фокуса (F11 / Esc для выхода)", "Zen mode (F11 / Esc to exit)"),
    ZenModeExited => ("Обычный режим", "Normal mode"),
    CommandToggleSidebar => ("Боковая панель", "Toggle sidebar"),
    CommandZoomIn => ("Увеличить масштаб", "Zoom in"),
    CommandZoomOut => ("Уменьшить масштаб", "Zoom out"),
    CommandResetZoom => ("Сбросить масштаб", "Reset zoom"),
    CommandWideCanvas => ("Широкий холст", "Toggle wide canvas"),
    CommandToggleIconStyle => ("Иконка: следующий стиль (Nova / Документ / Капсула / своя)", "Icon: next style (Nova / Document / Capsule / custom)"),
    CommandIconNova => ("Иконка: Nova (по умолчанию)", "Icon: Nova (default)"),
    CommandIconDocument => ("Иконка: документ (классика)", "Icon: document (classic)"),
    CommandIconCapsule => ("Иконка: капсула", "Icon: capsule"),
    CommandIconCustom => ("Иконка: своя… (выбрать PNG)", "Icon: custom… (pick a PNG)"),
    IconStyleToast => ("Стиль иконки обновлён — окно и таскбар уже переключились", "Icon style updated — the window and taskbar switched live"),
    IconCustomToast => ("Своя иконка установлена", "Custom icon set"),
    IconCustomFailed => ("Не удалось загрузить выбранный PNG", "Could not load the chosen PNG"),
    ZoomLevel => ("Масштаб", "Zoom"),
    UndoEmpty => ("История пуста", "Nothing to undo"),
    RedoEmpty => ("Нечего повторять", "Nothing to redo"),
    Undone => ("Отменено", "Undone"),
    Redone => ("Повторено", "Redone"),

    // Editor
    AddBlock => ("Блок", "Block"),
    AddBlockHint => ("Добавить блок", "Add a block"),
    InsertBelow => ("Вставить ниже", "Insert below"),
    SlashMenuTitle => ("Вставить блок", "Insert a block"),
    SlashNoMatches => ("Ничего не найдено", "No matches"),
    BlockGripHint => ("Меню блока — тяните, чтобы переставить", "Block menu — drag to reorder"),
    BlockHeading => ("Заголовок", "Heading"),
    BlockParagraph => ("Абзац", "Paragraph"),
    BlockTodo => ("Список задач", "Task list"),
    BlockCallout => ("Врезка", "Callout"),
    BlockQuote => ("Цитата", "Quote"),
    BlockDivider => ("Разделитель", "Divider"),
    CalloutEmpty => (
        "Пустая врезка — нажмите, чтобы написать",
        "Empty callout — click to write"
    ),
    CalloutPlaceholder => ("Текст врезки…", "Callout text…"),
    CalloutTitlePlaceholder => ("Заголовок", "Title"),
    CalloutTitleHint => ("Заголовок врезки", "Callout title"),
    CalloutToneHint => ("Цвет врезки", "Callout tone"),
    BlockCode => ("Код", "Code"),
    BlockGrid => ("Таблица данных", "Data table"),
    BlockAudio => ("Аудиозаметка", "Audio note"),
    BlockCanvas => ("Доска", "Whiteboard"),
    BlockImage => ("Изображение", "Image"),
    ImageNoFile => ("Изображение не выбрано", "No image selected"),
    ImageChoose => ("Выбрать файл…", "Choose file…"),
    ImageReplace => ("Заменить", "Replace"),
    ImageFromAttachments => ("Из вложений", "From attachments"),
    ImageCaption => ("Подпись", "Caption"),
    ImageWidth => ("Ширина", "Width"),
    ImageOpen => ("Открыть в просмотрщике", "Open in viewer"),
    ImageDecodeFailed => (
        "Не удалось прочитать изображение (png, jpeg, gif, webp, bmp).",
        "Could not read the image (png, jpeg, gif, webp, bmp)."
    ),
    BlockAi => ("Контраргумент", "Counter-argument"),

    // Issue #77 — document format blocks (PDF, draw.io, LaTeX, office imports)
    BlockPdf => ("PDF-документ", "PDF document"),
    BlockDrawio => ("Диаграмма draw.io", "draw.io diagram"),
    BlockMath => ("Формула LaTeX", "LaTeX formula"),
    PdfNoFile => ("PDF не выбран", "No PDF selected"),
    PdfChoose => ("Выбрать PDF…", "Choose PDF…"),
    PdfReplace => ("Заменить PDF", "Replace PDF"),
    PdfOpen => ("Открыть на весь экран", "Open full screen"),
    PdfRenderFailed => ("Не удалось отрисовать страницу", "Could not render the page"),
    PdfEngineInstall => ("Открыть Интеграции", "Open Integrations"),
    BlockPdfPages => ("страниц", "pages"),
    DrawioEdit => ("Редактировать XML", "Edit XML"),
    DrawioDone => ("Готово", "Done"),
    DrawioEmpty => ("Вставьте XML mxGraphModel или импортируйте .drawio", "Paste mxGraphModel XML or import a .drawio"),
    DrawioFallback => ("Не удалось разобрать диаграмму — показан исходный XML", "Could not parse the diagram — showing the raw XML"),
    DrawioCopyXml => ("Скопировать XML", "Copy XML"),
    DrawioSaveFile => ("Сохранить .drawio…", "Save .drawio…"),
    DrawioSaved => ("Файл сохранён", "File saved"),
    DrawioOpenHint => ("Открыть в браузере: app.diagrams.net — вставьте XML", "Open in browser: app.diagrams.net — paste the XML"),
    DrawioSummary => ("фигур", "shapes"),
    DrawioEdges => ("рёбер", "edges"),
    DrawioChoose => ("Выбрать .drawio…", "Choose .drawio…"),
    MathError => ("Ошибка LaTeX", "LaTeX error"),
    MathPlaceholder => ("Введите формулу LaTeX, например \\frac{a}{b}", "Type a LaTeX formula, e.g. \\frac{a}{b}"),
    MathEditHint => ("Нажмите, чтобы изменить исходник", "Click to edit the source"),
    CommandImportDocument => ("Импорт документа…", "Import document…"),
    CommandImportDocHint => ("PDF, draw.io, DOCX, XLSX/XLS/ODS, CSV, Markdown, HTML", "PDF, draw.io, DOCX, XLSX/XLS/ODS, CSV, Markdown, HTML"),
    ImportDocumentTitle => ("Выберите документ", "Choose a document"),
    ImportDocUnsupported => ("Этот формат пока не поддерживается", "This format is not supported yet"),
    ImportDocInserted => ("Документ вставлен на страницу", "Document inserted into the page"),
    ImportDocFailed => ("Не удалось импортировать документ", "Could not import the document"),
    ImportIntoPage => ("Импортировать в страницу", "Import into page"),
    NoPageForImport => ("Откройте страницу, чтобы вставить документ", "Open a page to insert the document"),
    GridTruncated => ("Таблица обрезана: показаны первые строки и столбцы", "Table truncated: first rows and columns shown"),
    MoveUp => ("Выше", "Move up"),
    MoveDown => ("Ниже", "Move down"),
    DuplicateBlock => ("Дублировать", "Duplicate"),
    BodyText => ("Текст письма", "Email text"),
    SyncFolderMenu => ("Синхронизировать папку", "Sync folder"),
    SyncFolderMenuHint => ("Зеркалим хранилище в выбранную папку — без почты", "Mirror the vault into a folder — no mail needed"),
    SyncFolderDone => ("Папка синхронизирована", "Folder synced"),
    ReloadVault => ("Перечитать хранилище", "Reload vault from disk"),
    DuplicatePage => ("Дублировать страницу", "Duplicate page"),
    Duplicated => ("Копия создана", "Duplicate created"),
    CopyPageMarkdown => ("Скопировать страницу как Markdown", "Copy page as Markdown"),
    CopiedToClipboard => ("Скопировано в буфер", "Copied to clipboard"),
    CopyPageLink => ("Скопировать ссылку на страницу", "Copy page link"),
    CopyBody => ("Скопировать текст письма", "Copy body text"),
    NewestFirst => ("Сначала новые", "Newest first"),
    Alphabetical => ("По алфавиту", "Alphabetical"),
    SortOrder => ("Порядок страниц", "Page order"),
    ReadTime => ("чтение", "read"),
    OpenPage => ("Открыть страницу", "Open page"),
    BackHint => ("Назад (Alt+←)", "Back (Alt+Left)"),
    TodayChip => ("Сегодня", "Today"),
    TomorrowChip => ("Завтра", "Tomorrow"),
    LastSync => ("Последняя синхронизация", "Last sync"),
    UpdatedLetters => ("обновлено", "updated"),
    Never => ("ещё не было", "never yet"),
    UnsavedDot => ("Есть несохранённые правки", "Unsaved changes"),
    SyncFolderHint => (
        "Синхронизировать с папкой (Dropbox, Nextcloud, Syncthing). Shift — выбрать папку.",
        "Sync with a folder (Dropbox, Nextcloud, Syncthing). Shift — pick folder."
    ),
    SyncFolderPick => ("Папка синхронизации", "Sync folder"),
    SyncDone => ("Синхронизировано", "Synced"),
    SyncUpToDate => ("Уже синхронизировано", "Already in sync"),
    SyncFailed => ("Ошибка синхронизации", "Sync failed"),
    DeleteBlock => ("Удалить блок", "Delete block"),
    HeadingLevel => ("Уровень", "Heading level"),
    TurnInto => ("Превратить в…", "Turn into…"),
    EditNote => ("Редактировать", "Edit note"),
    PlaceholderParagraph => ("Пишите. Markdown-lite: **жирный**, *курсив*, `код`, [[ссылка]].", "Write. Markdown-lite: **bold**, *italic*, `code`, [[link]]."),
    PlaceholderHeading => ("Заголовок", "Heading"),
    PlaceholderCode => ("Код без выполнения", "Code, never executed"),
    PlaceholderItem => ("Новая задача", "New task"),
    Due => ("Срок", "Due"),
    Start => ("Начало", "Start"),
    Priority => ("Приоритет", "Priority"),
    PriorityLow => ("низкий", "low"),
    PriorityNormal => ("обычный", "normal"),
    PriorityHigh => ("высокий", "high"),
    Status => ("Статус", "Status"),
    StatusTodo => ("К выполнению", "To do"),
    StatusDoing => ("В работе", "In progress"),
    StatusDone => ("Готово", "Done"),
    Blocked => ("Заблокировано", "Blocked"),
    BlockedBy => ("Зависит от", "Blocked by"),
    Remove => ("Удалить", "Remove"),
    NoDependency => ("Нет зависимостей", "No dependencies"),
    Language => ("Язык", "Language"),
    Copy => ("Копировать", "Copy"),
    Copied => ("Скопировано", "Copied"),
    NotExecuted => ("Нативный прототип не исполняет код. Текст сохраняется в .eml.", "The native prototype never executes code. Source is stored in the .eml."),
    RunUnavailable => ("Запуск недоступен", "Run unavailable"),
    CodeRun => ("Запустить", "Run"),
    CodeExecuted => ("Выполнено", "Executed"),
    CodeExecError => ("Ошибка выполнения", "Execution error"),
    CodeUnsupported => (
        "интерпретатор не входит в offline-сборку (zero-dependency). Код сохранён в .eml как текст. Исполняемые языки: JavaScript, JSON.",
        "has no interpreter in the offline build (zero-dependency). The code is stored in the .eml as text. Executable languages: JavaScript, JSON."
    ),
    AudioNoFile => ("Аудиофайл не приложен", "No audio file attached"),
    AudioAttach => ("Приложить аудио…", "Attach audio…"),
    AudioPlayback => ("Воспроизведение в нативном прототипе не реализовано.", "Playback is not implemented in the native prototype."),
    AudioPlay => ("Играть", "Play"),
    AudioPause => ("Пауза", "Pause"),
    AudioStop => ("Стоп", "Stop"),
    AudioPlaying => ("Играет…", "Playing…"),
    AudioPaused => ("На паузе", "Paused"),
    AudioUnsupportedFmt => (
        "Веб-запись webm/opus не декодируется офлайн-плеером. Приложите mp3/wav/ogg/flac.",
        "Browser-recorded webm/opus cannot be decoded by the offline player. Attach mp3/wav/ogg/flac instead."
    ),
    AudioDeviceFail => ("Аудиоустройство недоступно.", "No audio output device."),
    AudioRecord => ("Записать с микрофона", "Record from mic"),
    AudioRecStop => ("Остановить запись", "Stop recording"),
    AudioRecLive => ("Идёт запись", "Recording"),
    AudioNoMic => ("Микрофон недоступен.", "No microphone available."),
    AudioVolume => ("Громкость", "Volume"),
    Transcript => ("Расшифровка", "Transcript"),
    CanvasEmpty => ("На доске пока нет элементов", "The board has no elements yet"),
    CanvasAddSticky => ("Стикер", "Sticky"),
    CanvasAddRect => ("Прямоугольник", "Rectangle"),
    CanvasAddDiamond => ("Ромб", "Diamond"),
    CanvasAddRounded => ("Скруглённый", "Rounded"),
    CanvasAddText => ("Текст", "Text"),
    CanvasAddPage => ("Страница", "Page node"),
    CanvasAddImage => ("Картинка", "Image"),
    CanvasDraw => ("Рисовать", "Draw"),
    PageModePage => ("Страница", "Page"),
    PageModeCanvas => ("Канвас", "Canvas"),
    CanvasReset => ("Сброс вида", "Reset view"),
    CanvasUndo => ("Отменить", "Undo"),
    CanvasHint => ("Тяните элементы; рамкой выделяйте несколько", "Drag elements; marquee selects several"),
    CanvasFit => ("Вписать", "Fit"),
    CanvasSnap => ("Сетка", "Snap"),
    CanvasViewHint => ("Колесо — панорама, Ctrl+колесо — масштаб", "Wheel pans, Ctrl+wheel zooms"),
    Confidence => ("уверенность", "confidence"),
    SourceClaim => ("Исходное утверждение", "Source claim"),

    // Wiki links
    LinksTitle => ("Ссылки", "Links"),
    NoLinks => ("Нет ссылок. Заключите название страницы в [[двойные скобки]].", "No links yet. Wrap a page title in [[double brackets]]."),
    Backlinks => ("Обратные ссылки", "Linked from"),
    Related => ("Похожие по смыслу", "Related by meaning"),
    OpenLinkedPage => ("Открыть страницу", "Open the page"),
    CreateLinkedPage => ("Создать эту страницу", "Create this page"),
    PageCreated => ("Страница создана", "Page created"),
    LinksUpdated => ("Ссылки обновлены", "Links updated"),

    // Grid formulas (boa)
    FormulaHint => ("=SUM(A1:A5) · =AVG · =MIN · =MAX · =COUNT", "=SUM(A1:A5) · =AVG · =MIN · =MAX · =COUNT"),

    // OpenPGP capsule encryption (rPGP)
    EncryptCapsuleCmd => ("Зашифровать капсулу (.eml.asc)", "Encrypt capsule (.eml.asc)"),
    DecryptEmlCmd => ("Расшифровать .eml.asc в хранилище", "Decrypt .eml.asc into the vault"),
    EncryptTitle => ("Шифрование OpenPGP", "OpenPGP encryption"),
    DecryptTitle => ("Расшифрование OpenPGP", "OpenPGP decryption"),
    LockTitle => ("Зашифровать страницу", "Encrypt page"),
    EncryptAllTitle => ("Зашифровать все страницы ({n})", "Encrypt all pages ({n})"),
    CmdEncryptAllPages => ("Зашифровать все страницы хранилища…", "Encrypt all pages in the vault…"),
    CmdEncryptAllHint => ("Один пароль на все открытые .eml; файлы удаляются только после проверки расшифровки", "One passphrase for every plaintext .eml; files are removed only after a decrypt check"),
    PassUnrecoverable => ("Пароль не хранится и не восстанавливается: без него страницу не расшифровать", "The passphrase is not stored or recoverable: without it the page cannot be decrypted"),
    EncryptAllNone => ("Открытых страниц нет — шифровать нечего", "No plaintext pages — nothing to encrypt"),
    EncryptAllDone => ("Зашифровано страниц: {n}", "Encrypted pages: {n}"),
    EncryptAllPartial => ("Зашифровано: {ok}, не удалось: {fail}", "Encrypted: {ok}, failed: {fail}"),
    LockedPagesHeader => ("Зашифрованные страницы", "Encrypted pages"),
    LockedUnlockHint => ("Нажмите, чтобы расшифровать по паролю", "Click to decrypt with a passphrase"),
    LockedPage => ("Зашифрованная страница", "Encrypted page"),
    EncryptBadge => ("ЗАШИФРОВАНО", "ENCRYPTED"),
    EncryptFailed => ("Не удалось зашифровать: {err}", "Encryption failed: {err}"),
    EncryptSource => ("Источник", "Source"),
    Passphrase => ("Парольная фраза", "Passphrase"),
    RepeatPassphrase => ("Повторите парольную фразу", "Repeat passphrase"),
    PassMismatch => ("Парольные фразы не совпадают", "Passphrases do not match"),
    PassEmpty => ("Пустая парольная фраза", "Empty passphrase"),
    EncryptNow => ("Зашифровать", "Encrypt"),
    DecryptNow => ("Расшифровать", "Decrypt"),
    EncryptedDone => ("Зашифровано", "Encrypted"),
    DecryptDone => ("Расшифровано и добавлено в хранилище", "Decrypted and added to the vault"),
    CryptoFailed => ("Не удалось расшифровать: неверная парольная фраза или повреждённый файл", "Decryption failed: wrong passphrase or corrupted file"),
    EncryptHint => ("AES-256 · SEIPD v1 · офлайн rPGP, без сети", "AES-256 · SEIPD v1 · offline rPGP, no network"),

    // Planning
    PlanningTitle => ("Планирование", "Planning"),
    Agenda => ("Повестка", "Agenda"),
    Kanban => ("Канбан", "Kanban"),
    Gantt => ("Гантт", "Gantt"),
    Calendar => ("Календарь", "Calendar"),
    Overdue => ("Просрочено", "Overdue"),
    Today => ("Сегодня", "Today"),
    Tomorrow => ("Завтра", "Tomorrow"),
    ThisWeek => ("На этой неделе", "This week"),
    Later => ("Позже", "Later"),
    NoDate => ("Без даты", "No date"),
    Done => ("Выполнено", "Done"),
    All => ("Все", "All"),
    Open => ("Открытые", "Open"),
    Filters => ("Фильтры", "Filters"),
    ClearFilters => ("Сбросить", "Clear"),
    FilterText => ("Поиск задач", "Search tasks"),
    FilterCapsule => ("Капсула", "Capsule"),
    FilterTag => ("Тег", "Tag"),
    QuickAdd => ("Быстрое добавление", "Quick add"),
    AddTask => ("Добавить", "Add"),
    TasksTotal => ("всего", "total"),
    TasksOpen => ("открыто", "open"),
    TasksDone => ("готово", "done"),
    TasksOverdue => ("просрочено", "overdue"),
    ExportIcs => ("Экспорт .ics", "Export .ics"),
    EmptyPlanning => ("В хранилище нет задач. Добавьте список задач на любой странице.", "No tasks in this vault yet. Add a task list to any page."),
    EmptyFiltered => ("Под фильтры ничего не подходит.", "Nothing matches these filters."),
    TaskAdded => ("Задача добавлена", "Task added"),
    TasksOn => ("Задачи на", "Tasks on"),
    Rescheduled => ("Срок перенесён:", "Rescheduled to"),
    PastDayHint => ("День уже в прошлом — новая задача сразу попадёт в «просрочено».", "This day is in the past — the task lands in Overdue right away."),
    CalendarHint => ("Клик по дню показывает его задачи справа; перетащите задачу на другой день, чтобы перенести срок.", "Click a day to show its tasks on the right; drag a task onto another day to reschedule it."),
    ShowAllDay => ("Показать все задачи этого дня", "Show all of this day's tasks"),
    InboxSubject => ("Входящие задачи", "Inbox tasks"),
    TodayIs => ("сегодня", "today"),
    SpanDays => ("дн.", "d"),
    BlockedShort => ("зависит", "blocked"),
    Reminders => ("Напоминания", "Reminders"),
    Reminder => ("Напомнить", "Remind me"),
    ReminderOff => ("Не напоминать", "No reminder"),
    ReminderOnDue => ("В день срока", "On the due day"),
    Reminder1Day => ("За 1 день", "1 day before"),
    Reminder3Days => ("За 3 дня", "3 days before"),
    Reminder7Days => ("За 7 дней", "7 days before"),
    ReminderOverdue => ("просрочено на", "overdue by"),
    ReminderDueToday => ("срок сегодня", "due today"),
    ReminderDueIn => ("срок через", "due in"),

    // Graph / threads
    GraphTitle => ("Граф связей", "Relationship graph"),
    GraphHint => ("Колесо — масштаб, перетаскивание — панорама", "Wheel to zoom, drag to pan"),
    Fit => ("Вписать", "Fit"),
    TagFilter => ("Тег", "Tag"),
    OpenInEditor => ("Открыть в редакторе", "Open in editor"),
    Nodes => ("узлов", "nodes"),
    Edges => ("связей", "edges"),
    GraphClusters => ("кластеров", "clusters"),
    GraphClustersPanel => ("Кластеры", "Clusters"),
    GraphBandClusters => ("Обзор кластеров", "Cluster overview"),
    GraphBandDensity => ("Плотность", "Density"),
    GraphBandPages => ("Страницы", "Pages"),
    GraphLayingOut => ("Считаем раскладку", "Laying out"),
    GraphRootCluster => ("Корень хранилища", "Vault root"),
    GraphLocalMode => ("Локальный граф", "Local graph"),
    GraphGlobalMode => ("Глобальный граф", "Global graph"),
    GraphDepth => ("Глубина", "Depth"),
    GraphSearchPlaceholder => ("Поиск…", "Search…"),
    GraphHideOrphans => ("Скрыть сироты", "Hide orphans"),
    GraphContextMenuOpen => ("Открыть заметку", "Open note"),
    GraphContextMenuCopyLink => ("Копировать ссылку", "Copy link"),
    GraphContextMenuCopyWikiLink => ("Копировать [[вики-ссылку]]", "Copy [[wiki link]]"),
    PageParent => ("страница", "page"),
    Reply => ("ответ", "reply"),
    Reference => ("ссылка", "reference"),
    TagCluster => ("тег", "tag"),
    ThreadsTitle => ("Треды мыслей", "Thought threads"),
    ThreadsEmpty => ("Нет цепочек ответов", "No reply chains"),
    ThreadsOnly => ("Треды", "Threads"),
    AllPages => ("Все страницы", "All pages"),
    CreateReply => ("Ответить", "Reply"),
    ReplyCreated => ("Ответ создан", "Reply created"),
    RootThread => ("Начало треда", "Thread root"),

    // MIME / preview
    MimeTitle => ("Сырой MIME", "Raw MIME"),
    MimeHint => ("Ровно те байты, что лежат в .eml", "Exactly the bytes stored in the .eml"),
    ExportEml => ("Скачать .eml", "Download .eml"),
    ExportMarkdown => ("Экспорт Markdown", "Export Markdown"),
    CopyMime => ("Копировать MIME", "Copy MIME"),
    Bytes => ("байт", "bytes"),
    Headers => ("Заголовки", "Headers"),
    Body => ("Тело", "Body"),
    ExternalPreview => ("Импортированное письмо", "Imported email"),
    ExternalReadOnlyNotice => ("Файл не создан CapsuleCraft. Нативная версия показывает текст письма и никогда его не перезаписывает.", "This file was not written by CapsuleCraft. The native app renders its text and never rewrites it."),
    HtmlRenderingNotice => ("Упрощённый рендер: теги и ссылки разбираются, CSS не применяется.", "Simplified rendering: tags and links are parsed, CSS is not applied."),
    NoBody => ("Тело письма пустое или не распознано", "The message body is empty or unrecognised"),
    PlainPart => ("text/plain", "text/plain"),
    HtmlPart => ("text/html", "text/html"),
    OpenLink => ("Открыть ссылку", "Open link"),

    // Attachments / pages
    AttachmentsTitle => ("Вложения", "Attachments"),
    SaveAs => ("Сохранить как…", "Save as…"),
    AddAttachment => ("Добавить файл…", "Add file…"),
    RemoveAttachment => ("Удалить вложение", "Remove attachment"),
    AttachmentSaved => ("Вложение сохранено", "Attachment saved"),
    AttachmentAdded => ("Вложение добавлено", "Attachment added"),
    AttachmentRemoved => ("Вложение удалено", "Attachment removed"),
    AttachFailed => ("Не удалось добавить вложение", "Could not add the attachment"),
    ImportEml => ("Импорт .eml…", "Import .eml…"),
    Imported => ("Импортировано", "Imported"),
    DropHint => ("Отпустите .eml, документы (PDF, DOCX, XLSX, draw.io, CSV, MD) или картинки", "Drop .eml files, documents (PDF, DOCX, XLSX, draw.io, CSV, MD) or images"),
    SkippedFiles => ("пропущено", "skipped"),
    ExportVault => ("Экспорт хранилища…", "Export vault…"),
    VaultExported => ("Хранилище скопировано", "Vault exported"),
    DeletePage => ("Удалить страницу", "Delete page"),
    DeletePageConfirm => ("Удалить этот .eml с диска?", "Delete this .eml from disk?"),
    Delete => ("Удалить", "Delete"),
    Cancel => ("Отмена", "Cancel"),
    PageDeleted => ("Страница удалена", "Page deleted"),
    PageTrashed => ("Страница перемещена в корзину", "Page moved to the trash"),
    CommandTheme => ("Переключить тему", "Toggle theme"),
    CommandOnboarding => ("Обзор приложения", "Onboarding tour"),
    OnbWelcomeT => ("Добро пожаловать в CapsuleCraft", "Welcome to CapsuleCraft"),
    OnbWelcomeB => ("Короткий тур по приложению — двенадцать шагов по всем возможностям. Кнопка-пример в шаге открывает саму функцию, а вернуться к туру можно из палитры команд.", "A short guided tour — twelve steps across every feature. A step's try-button opens the real feature, and you can always resume the tour from the command palette."),
    OnbPagesT => ("Знания — это папка писем", "Your knowledge base is a folder of emails"),
    OnbPagesB => ("Каждая страница — настоящий .eml-файл (RFC 5322): открывается в Thunderbird, ищется grep-ом, версионируется git-ом и синкается Syncthing. Никакой базы данных — папка и есть база знаний.", "Every page is a real .eml file (RFC 5322): it opens in Thunderbird, greps like plain text, versions in git and syncs with Syncthing. No database — the folder is the knowledge base."),
    OnbBlocksT => ("Страница собрана из блоков", "Pages are built from blocks"),
    OnbBlocksB => ("Абзацы, заголовки, задачи, исполняемый код (boa), таблицы-гриды с формулами, коллауты, аудио, изображения и PDF. Блоки перетаскиваются, превращаются друг в друга и удаляются безопасно.", "Paragraphs, headings, todos, runnable code (boa), spreadsheet grids with formulas, callouts, audio, images and PDF. Blocks drag around, transform into each other and delete safely."),
    OnbPaletteT => ("Всё — через палитру команд", "Everything is one keystroke away"),
    OnbPaletteB => ("Ctrl+K — командная палитра: страницы, экспорт, импорт Obsidian и EML, виды, локаль, темы и настройки. Кнопка ниже откроет её прямо сейчас.", "Ctrl+K opens the command palette: pages, export, Obsidian and EML import, views, locale, themes and settings. The button below opens it right now."),
    OnbThemesT => ("Вид под себя: темы, акцент, масштаб", "Make it yours: themes, accent, scale"),
    OnbThemesB => ("Восемь готовых тем — Graphite, Paper, Nord, Gruvbox, Catppuccin, Solarized, Everforest и Rosé Pine. Поверх любой темы — свой акцентный цвет и масштаб интерфейса 80–140 %.", "Eight ready-made themes — Graphite, Paper, Nord, Gruvbox, Catppuccin, Solarized, Everforest and Rosé Pine. On top of any theme: a personal accent colour and an 80–140 % interface scale."),
    OnbGraphT => ("Граф связей", "The link graph"),
    OnbGraphB => ("Обратные ссылки, вики-ссылки [[в скобках]] и хабы — вся структура заметок на одном экране. Раскладка кешируется, поэтому граф не дрожит при перерисовке.", "Backlinks, [[wiki links]] and hubs — your notes' structure on one screen. The layout is cached, so the graph does not jitter between frames."),
    OnbPlanningT => ("Планирование: повестка, канбан, Гант", "Planning: agenda, kanban, Gantt"),
    OnbPlanningB => ("Три вида сразу плюс экспорт в ICS для календаря. Задачи живут в тех же .eml-страницах — планирование не заводит отдельную базу.", "Three views at once plus ICS export for your calendar. Tasks live in the same .eml pages — planning adds no separate database."),
    OnbPkmT => ("Project Knowledge Engine", "The Project Knowledge Engine"),
    OnbPkmB => ("Кодовая база превращается в базу знаний: парсер сигнатур восьми языков, инкрементальный кеш FNV-1a, капсулы .eml в .capsule/ и AI-скиллы для агентов. Целый движок написал наш контрибьютор kobaltGIT.", "A codebase becomes a knowledge base: a signature parser for eight languages, an incremental FNV-1a cache, .eml capsules in .capsule/ and AI skills for agents. This whole engine was built by our contributor kobaltGIT."),
    OnbAiT => ("Локальный AI без облака", "Local AI, no cloud"),
    OnbAiB => ("Co-Thinker разбирает данные и критикует текст офлайн; OCR по картинкам (Xiaomi-OCR-0), распознавание и синтез речи ставятся из каталога компонентов в два клика.", "The Co-Thinker analyses data and critiques text offline; image OCR (Xiaomi-OCR-0), speech-to-text and text-to-speech install from the components catalog in two clicks."),
    OnbMcpT => ("Агенты через MCP", "Agents over MCP"),
    OnbMcpB => ("MCP-сервер открывает хранилище Claude Desktop, Cursor и другим MCP-клиентам: они читают и пишут те же .eml-страницы. Кнопка ниже откроет окно с готовым конфигом.", "The MCP server exposes the vault to Claude Desktop, Cursor and any MCP client: they read and write the same .eml pages. The button below opens a dialog with a ready-made config."),
    OnbSyncT => ("Переезд и синхронизация", "Moving in and staying in sync"),
    OnbSyncB => ("Импорт: Obsidian-хранилище, EML-архивы и обычные .md. Почта: IMAP-синхронизация прямо в страницы. Экспорт: Markdown и весь vault целиком.", "Import: an Obsidian vault, EML archives and plain .md files. Mail: IMAP sync straight into pages. Export: Markdown and the whole vault."),
    OnbDocsT => ("Документы, схемы и формулы", "Documents, diagrams and formulas"),
    OnbDocsB => ("Вставьте PDF, диаграмму draw.io или формулу LaTeX через «/» в абзаце или палитрой блоков, а Word, Excel, CSV и Markdown — командой «Импорт документа…». PDF показывается страницей прямо в странице, draw.io рисуется нативно, формулы LaTeX набираются без сети.", "Insert a PDF, a draw.io diagram or a LaTeX formula via “/” in a paragraph or the block palette, and Word, Excel, CSV or Markdown via the “Import document…” command. A PDF shows as a page right inside the page, draw.io renders natively and LaTeX formulas typeset offline."),
    OnbFinishT => ("Тур закончен", "The tour is over"),
    OnbFinishB => ("Загляните в FAQ (F1) — там хранение, поиск и перенос данных. Приятной работы в CapsuleCraft!", "The built-in FAQ (F1) covers storage, search and data migration. Enjoy CapsuleCraft!"),
    OnbNext => ("Далее", "Next"),
    OnbBack => ("Назад", "Back"),
    OnbSkip => ("Пропустить тур", "Skip tour"),
    OnbDone => ("Готово", "Done"),
    OnbTryPalette => ("Открыть палитру команд", "Open the command palette"),
    OnbTryAppearance => ("Открыть настройки вида", "Open appearance"),
    OnbTryGraph => ("Открыть граф", "Open the graph"),
    OnbTryPlanning => ("Открыть планирование", "Open planning"),
    OnbTryIntegrations => ("Каталог компонентов", "Open the components catalog"),
    OnbTryMcp => ("Настроить MCP", "Set up MCP"),
    OnbTryFaq => ("Открыть FAQ", "Open the FAQ"),
    CommandAppearance => ("Внешний вид", "Appearance"),
    AppearanceTitle => ("Внешний вид", "Appearance"),
    AppearanceTheme => ("Тема", "Theme"),
    AppearanceAccent => ("Акцентный цвет", "Accent colour"),
    AppearanceScale => ("Масштаб интерфейса", "Interface scale"),
    AppearanceDone => ("Готово", "Done"),
    OcrModelCheck => ("Проверка модели OCR…", "Checking the OCR model…"),
    ThemeLight => ("Переключить на светлую", "Switch to light"),
    ThemeDark => ("Переключить на тёмную", "Switch to dark"),
    DeleteBlockConfirm => ("Блок будет удалён со страницы. Восстановить его будет нельзя.", "The block will be removed from the page. This cannot be undone."),
    BlockDeleted => ("Блок удалён", "Block deleted"),
    Tags => ("Теги", "Tags"),
    AddTag => ("Добавить тег", "Add tag"),
    Parent => ("Родитель", "Parent"),
    NoParent => ("Корень", "Root"),
    Reparent => ("Переместить", "Move"),
    CycleRejected => ("Нельзя создать цикл в дереве", "That would create a page cycle"),
    Reparented => ("Страница перемещена", "Page moved"),
    StatusActive => ("Активна", "Active"),
    StatusArchived => ("Архив", "Archived"),
    StatusDraft => ("Черновик", "Draft"),
    StatusSynthesis => ("Синтез", "Synthesis"),

    // Co-Think (offline heuristics)
    CoThink => ("Co-Think (офлайн)", "Co-Think (offline)"),
    CoThinkHint => ("Локальная эвристика по содержимому страницы", "Local heuristics over the page content"),
    Critique => ("Критика", "Critique"),
    Synthesis => ("Синтез", "Synthesis"),
    CounterArg => ("Контраргумент", "Counter-argument"),
    DataInsight => ("Инсайт по данным", "Data insight"),
    CoThinkWorked => ("Локальный анализ добавлен в страницу", "Local analysis added to the page"),
    HeuristicNotice => ("Это детерминированная локальная эвристика, а не модель. Сеть не используется.", "These are deterministic local heuristics, not a model. No network is used."),
    CoThinkTitle => ("Офлайн-помощник Co-Thinker", "Offline Assistant Co-Thinker"),
    CoThinkSubtitle => ("Детерминированный когнитивный анализ содержимого без обращения в сеть", "Deterministic cognitive analysis of content with zero network calls"),
    CoThinkRun => ("Запустить Co-Think", "Run Co-Think"),
    CoThinkFocus => ("Фокус анализа (опционально):", "Analysis focus (optional):"),
    CoThinkFocusPlaceholder => ("Например: риски масштабирования, сроки, бюджет...", "E.g. scaling risks, deadlines, budget..."),
    CritiqueDesc => ("Поиск рисков, проверка гипотез и когнитивный линтер", "Risk detection, claim testing and thought linter"),
    SynthesisDesc => ("Конструктивный синтез и следующие практические шаги", "Constructive synthesis and concrete next steps"),
    CounterArgDesc => ("Создать капсулу-ответ с контраргументами в тред", "Create a counter-argument reply capsule in thread"),
    DataInsightDesc => ("Честный OLS-тренд и корреляция по CSV-вложениям", "Honest OLS trend and correlation over CSV attachments"),
    ReplyCapsuleCreated => ("Создана капсула с контраргументами в треде", "Counter-argument reply capsule created in thread"),

    // MCP Integration
    ConnectMcp => ("Подключить ИИ-агента (MCP)", "Connect AI Agent (MCP)"),
    McpTitle => ("Интеграция с ИИ-агентами (Model Context Protocol)", "AI Agent Integration (Model Context Protocol)"),
    McpSubtitle => ("CapsuleCraft работает как внешняя память (Second Brain) для Claude Desktop, Antigravity, Claude Code и Cursor.", "CapsuleCraft acts as an external Second Brain for Claude Desktop, Antigravity, Claude Code, and Cursor."),
    CopyConfig => ("Скопировать конфиг", "Copy configuration"),
    ConfigCopied => ("Конфигурация скопирована в буфер обмена!", "Configuration copied to clipboard!"),
    McpTabAntigravity => ("Antigravity", "Antigravity"),
    McpTabClaudeDesktop => ("Claude Desktop", "Claude Desktop"),
    McpTabClaudeCode => ("Claude Code", "Claude Code"),
    McpTabCursor => ("Cursor", "Cursor"),

    // Misc
    Yes => ("Да", "Yes"),
    No => ("Нет", "No"),
    Close => ("Закрыть", "Close"),
    Keyword => ("Слово", "Keyword"),
    Page => ("Страница", "Page"),
    EmptyVaultTitle => ("Хранилище пусто", "The vault is empty"),
    EmptyVaultBody => ("Одна страница — один .eml в локальной папке. Ни базы данных, ни сервера.", "One page is one .eml in a local folder. No database, no server."),
    CreateFirstPage => ("Создать первую страницу", "Create the first page"),
    SlashHint => ("«/» в пустом абзаце открывает блоки", "Type “/” in an empty paragraph for blocks"),
    // FAQ modal
    Faq => ("FAQ", "FAQ"),
    FaqTitle => ("CapsuleCraft — FAQ", "CapsuleCraft — FAQ"),
    FaqSubtitle => ("Быстрые ответы о хранении, поиске и переносе данных.", "Quick answers about storage, search and moving your data."),
    FaqQ1 => ("Что такое CapsuleCraft в двух словах?", "What is CapsuleCraft, in two sentences?"),
    FaqA1 => ("Локальный рабочий стол для мышления. Каждая мысль — настоящий RFC 5322/2045 файл .eml: блочный редактор, треды как в почте, граф связей и офлайн Co-Thinker. Никакой базы данных, сервера и облака — папка .eml-файлов и есть вся база знаний.", "A local workbench for thinking. Every thought is a real RFC 5322/2045 .eml file: block editor, mail-style threads, link graph and an offline Co-Thinker. No database, server or cloud — a folder of .eml files is the entire knowledge base."),
    FaqQ2 => ("Где физически хранятся мои заметки?", "Where are my notes stored, physically?"),
    FaqA2 => ("В папке, которую вы выбрали; по умолчанию — папка данных приложения (~/.local/share/com.capsuleos.app/vault в Linux, %APPDATA%\\com.capsuleos.app в Windows). Одна страница — один .eml, vault.json — только одноразовый кэш индекса, папка всегда главнее.", "In the folder you chose; by default the app-data directory (~/.local/share/com.capsuleos.app/vault on Linux, %APPDATA%\\com.capsuleos.app on Windows). One page is one .eml; vault.json is just a disposable index cache — the folder always wins."),
    FaqQ3 => ("Почему .eml, а не база данных?", "Why .eml instead of a database?"),
    FaqA3 => (".eml — открытый стандарт, который старше большинства NoSQL-мод: любой почтовый клиент прочтёт файл, git продиффит, rsync зарезервирует. Миграций не бывает, вендорной базы не существует. Приложение можно удалить — файлы останутся и откроются заново.", ".eml is an open standard older than most NoSQL fashions: any mail client can read the file, git can diff it, rsync can back it up. No migrations ever, no vendor database. Delete the app — the files survive and reopen as-is."),
    FaqQ4 => ("Как работают треды и вики-ссылки?", "How do threads and wiki links work?"),
    FaqA4 => ("Ответ на мысль — дочерний .eml с заголовками In-Reply-To/References, ровно как в электронной почте, поэтому ветки видны в виде тредов. [[вики-ссылки]] между страницами дают обратные ссылки (backlinks) и граф связей; переименование страницы обновляет все ссылки.", "A reply is a child .eml carrying In-Reply-To/References headers — exactly like email, so chains render as threads. [[Wiki links]] between pages produce backlinks and the link graph; renaming a page rewrites its links."),
    FaqQ5 => ("Как устроен поиск?", "How does search work?"),
    FaqA5 => ("Okapi BM25 по всему хранилищу: sidebar показывает баллы релевантности и выдержку с подсветкой первого совпадения. «Похожие по смыслу» ранжируют страницы tf-idf-косинусом по тому же индексу. Всё считается локально.", "Okapi BM25 over the whole vault: the sidebar ranks pages with relevance scores and a highlighted excerpt around the first hit. “Related by meaning” ranks pages by tf-idf cosine over the same index. Everything is computed locally."),
    FaqQ6 => ("Как перенести базу на другой компьютер?", "How do I move my vault to another machine?"),
    FaqA6 => ("Скопируйте папку vault — это и есть вся база. Или нажмите Export Vault в сайдбаре (ZIP со всеми .eml). Подойдёт и синхронзация по git: файлы текстовые и диффятся построчно.", "Copy the vault folder — that is the entire database. Or hit Export Vault in the sidebar (a ZIP of all .eml files). A git sync works too: the files are plain text and diff line by line."),
    FaqQ7 => ("Как импортировать письма (.eml)?", "How do I import emails (.eml)?"),
    FaqA7 => ("Перетащите .eml-файлы в окно приложения или откройте импорт по кнопке в сайдбаре. Файлы копируются байт-в-байт, заголовки From/Subject/In-Reply-To сохраняются, поэтому импорт письма с ответом сразу встраивается в тред.", "Drop the .eml files onto the app window or use the import button in the sidebar. Files are copied byte-for-byte with From/Subject/In-Reply-To headers kept, so a reply email joins its thread on arrival."),
    FaqQ8 => ("Что будет, если удалить или переименовать файл?", "What happens if I delete or rename a file?"),
    FaqA8 => ("Удалите .eml — капсула исчезнет; переименуете — она появится под новым именем: хранилище читается прямо с диска при каждом старте и обновляется при изменении файлов. Это обычная папка, поэтому резервная копия = копия папки.", "Delete an .eml — the capsule is gone; rename it — it reappears under the new name: the vault is read directly from disk at every start and refreshed as files change. It is an ordinary folder, so a backup is just a folder copy."),
    FaqCloseShort => ("Понятно", "Got it"),
    FaqQ9 => ("Как встроить PDF и диаграммы draw.io?", "How do I embed PDFs and draw.io diagrams?"),
    FaqA9 => ("Блок «PDF-документ» показывает выбранную страницу встроенного PDF — листайте ‹ › и нажмите на страницу, чтобы открыть её во весь экран; для PDF нужен движок pdfium из Интеграций. Диаграммы .drawio рисуются нативно (прямоугольники, ромбы, эллипсы, рёбра, подписи); если файл слишком сложный — показывается исходный XML и подсказка про app.diagrams.net.", "A PDF document block shows the selected page of an embedded PDF — page with ‹ › and click the page to open it full screen; PDFs need the pdfium engine from Integrations. .drawio diagrams render natively (rectangles, diamonds, ellipses, edges, labels); if a file is too complex the raw XML and an app.diagrams.net hint are shown."),
    FaqQ10 => ("Как импортировать документы Word и Excel?", "How do I import Word and Excel documents?"),
    FaqA10 => ("Команда «Импорт документа…» (Ctrl+K) по расширению вставляет PDF, .drawio, DOCX, XLSX, CSV или Markdown на текущую страницу: PDF становится блоком «PDF-документ», draw.io — блоком «Диаграмма draw.io», CSV и XLSX — таблицей данных, DOCX и Markdown — обычными блоками. Оригинал остаётся вложением страницы, если он был выбран файлом.", "The “Import document…” command (Ctrl+K) sniffs the extension and inserts PDF, .drawio, DOCX, XLSX, CSV or Markdown into the current page: PDF becomes a PDF document block, draw.io a diagram block, CSV and XLSX a data table, DOCX and Markdown ordinary blocks. The original file stays a page attachment when picked from disk."),
    NoTasks => ("Пока нет задач.", "No tasks yet."),
    AddTaskShort => ("Задача", "Task"),
    TaskStatus => ("Статус задачи", "Task status"),
    DeleteTask => ("Удалить задачу", "Delete task"),
    AddSubtask => ("Добавить подзадачу", "Add subtask"),
    BlockPreserved => ("Сохранён", "Preserved"),
    BlockPreservedHint => ("Этот тип блока не редактируется в нативном редакторе: он сохраняется в .eml как есть (raw). Исходник .eml можно править вручную; веб-версии нет.", "This block type is not editable in the native editor yet: it is kept in the .eml as-is (raw). The .eml source can be edited by hand; there is no web version."),
    CodeOutput => ("Вывод", "Output"),
    DataGridMissing => ("Источник данных не найден среди вложений", "The data source is not among the attachments"),
    CanvasDelete => ("Удалить элемент", "Delete element"),
    AttachAudio => ("Прикрепить аудио", "Attach audio"),
    NoPlayback => ("Воспроизведение в нативном прототипе не реализовано.", "Playback is not implemented in the native prototype."),
    EmptyAttachments => ("Вложений нет", "No attachments"),
    AddColumn => ("Добавить столбец", "Add column"),
    AddRow => ("Добавить строку", "Add row"),
    RenameField => ("Название", "Name"),

    // Drag-and-drop hierarchy
    MakeChildOf => ("Сделать дочерней для", "Make child of"),
    MoveToRoot => ("Переместить в корень", "Move to root"),
    CannotDropInsideSelf => ("Нельзя переместить внутрь собственного поддерева", "Cannot move inside its own subtree"),

    // IMAP Sync
    ImapSyncTitle => ("Синхронизация почты (IMAP)", "Email Sync (IMAP)"),
    ImapSyncDesc => ("Синхронизация капсул через почтовый ящик по протоколу IMAP.", "Synchronize capsules via an IMAP mailbox."),
    ImapHost => ("IMAP сервер", "IMAP Host"),
    ImapPort => ("Порт", "Port"),
    ImapUsername => ("Логин / Email", "Username / Email"),
    ImapPassword => ("Пароль приложения", "App Password"),
    ImapFolder => ("Папка на сервере", "Mailbox Folder"),
    ImapEnable => ("Включить синхронизацию", "Enable synchronization"),
    ImapTestConnection => ("Проверить связь", "Test Connection"),
    ImapSyncNow => ("Синхронизировать сейчас", "Sync Now"),
    ImapSaveSettings => ("Сохранить настройки", "Save Settings"),
    ImapTesting => ("Проверка...", "Testing..."),
    ImapSyncing => ("Синхронизация...", "Syncing..."),
    ImapSynced => ("Синхронизировано", "Synced"),
    ImapDisabled => ("IMAP выкл", "IMAP off"),
    ImapSuccessToast => ("Синхронизация успешно выполнена", "Sync completed successfully"),
    ImapErrorToast => ("Ошибка синхронизации", "Sync error"),

    // Integrations (v1.12.0)
    IntegrationsTitle => ("Интеграции", "Integrations"),
    IntegrationsSubtitle => ("Локальные AI-движки и просмотрщики — скачиваются и подключаются здесь", "Local AI engines and viewers — download and connect them here"),
    IntegrationsHint => ("Компоненты ставятся в папку приложения, вне хранилища", "Components install into the app folder, outside the vault"),
    CompGroupOcr => ("OCR — распознавание текста", "OCR — text recognition"),
    CompGroupStt => ("STT — расшифровка записей", "STT — speech to text"),
    CompGroupTts => ("TTS — озвучивание текста", "TTS — text to speech"),
    CompGroupViewers => ("Просмотр PDF и картинок", "PDF and image viewing"),
    CompDownload => ("Скачать", "Download"),
    CompDownloading => ("Скачивание…", "Downloading…"),
    CompExtracting => ("Распаковка…", "Extracting…"),
    CompInstalled => ("Установлено", "Installed"),
    CompFailed => ("Ошибка", "Failed"),
    CompDelete => ("Удалить", "Delete"),
    CompOpenFolder => ("Папка", "Folder"),
    CompRequires => ("Требуется:", "Requires:"),
    CompReady => ("Готово к работе", "Ready"),
    CompNotReady => ("Не хватает компонентов", "Missing components"),
    CompRetry => ("Повторить", "Retry"),
    IntegrationsOpen => ("Интеграции", "Integrations"),
    CompVersion => ("версия", "version"),
    CompOcrEngine => ("Движок OCR (mistral.rs)", "OCR engine (mistral.rs)"),
    CompOcrModel => ("Модель Xiaomi-OCR-0", "Xiaomi-OCR-0 model"),
    CompSttTiny => ("Whisper tiny (ru/en)", "Whisper tiny (ru/en)"),
    CompSttBase => ("Whisper base (ru/en)", "Whisper base (ru/en)"),
    CompSttSmall => ("Whisper small (ru/en)", "Whisper small (ru/en)"),
    CompTtsRuntime => ("TTS-движок (sherpa-onnx)", "TTS engine (sherpa-onnx)"),
    CompTtsIrina => ("Голос «Ирина» (ru)", "Voice Irina (ru)"),
    CompTtsDmitri => ("Голос «Дмитрий» (ru)", "Voice Dmitri (ru)"),
    CompTtsAmy => ("Голос «Amy» (en)", "Voice Amy (en)"),
    CompPdfEngine => ("PDF-движок (pdfium)", "PDF engine (pdfium)"),
    OcrEngineDesc => ("Движок mistral.rs на Rust: запускает модель OCR локально, без облака", "The mistral.rs engine in Rust: runs the OCR model locally, no cloud"),
    OcrModelDesc => ("Xiaomi-OCR-0 (Qwen3.5, 0.8B, Apache-2.0): чеки, рукописи, формулы, таблицы", "Xiaomi-OCR-0 (Qwen3.5, 0.8B, Apache-2.0): receipts, handwriting, formulas, tables"),
    SttTinyDesc => ("Быстрая модель whisper (~75 МБ), точность ниже", "Fast whisper model (~75 MB), lower accuracy"),
    SttBaseDesc => ("Сбалансированная модель whisper (~145 МБ)", "Balanced whisper model (~145 MB)"),
    SttSmallDesc => ("Точная модель whisper (~480 МБ), медленнее", "Accurate whisper model (~480 MB), slower"),
    TtsRuntimeDesc => ("Библиотека sherpa-onnx: озвучка на CPU, работает офлайн", "The sherpa-onnx library: CPU speech, works offline"),
    TtsIrinaDesc => ("Женский русский голос Ирина (piper, medium)", "Russian female voice Irina (piper, medium)"),
    TtsDmitriDesc => ("Мужской русский голос Дмитрий (piper, medium)", "Russian male voice Dmitri (piper, medium)"),
    TtsAmyDesc => ("Английский женский голос Amy (piper, medium)", "English female voice Amy (piper, medium)"),
    CustomModel => ("Своя модель…", "Custom model…"),
    CustomModelHint => (
        "Папка с моделью на диске: whisper (config.json + model.safetensors), голос piper (*.onnx + tokens.txt) или OCR-модель",
        "A model folder on disk: whisper (config.json + model.safetensors), a piper voice (*.onnx + tokens.txt) or an OCR model"
    ),
    CustomModelPick => ("Выбрать папку", "Pick a folder"),
    CustomModelClear => ("Убрать", "Remove"),
    CustomModelStt => ("Своя модель STT", "Custom STT model"),
    CustomModelTts => ("Свой голос TTS", "Custom TTS voice"),
    CustomModelOcr => ("Своя модель OCR", "Custom OCR model"),
    CustomModelBad => (
        "В папке нет нужных файлов модели — проверь путь.",
        "The folder does not contain the model files — check the path."
    ),
    PdfEngineDesc => ("Рендерер pdfium: страницы PDF в нативном окне", "The pdfium renderer: PDF pages in the native window"),
    SpeakPage => ("Озвучить страницу", "Speak page"),
    OcrAttachment => ("Распознать текст (OCR)", "Recognize text (OCR)"),
    ViewAttachment => ("Просмотр", "View"),
    TranscribeAudio => ("Расшифровать запись", "Transcribe recording"),
    Transcribing => ("Расшифровка…", "Transcribing…"),
    OcrRunning => ("OCR: запускаю движок — загрузка модели может занять пару минут", "OCR: starting the engine — loading the model can take a couple of minutes"),
    OcrAlreadyRunning => ("OCR уже запущен — подожди завершения", "OCR is already running — wait for it to finish"),
    OcrPhaseStarting => ("Запускаю движок, загружаю модель (~2 ГБ)…", "Starting the engine, loading the model (~2 GB)…"),
    OcrPhaseReady => ("Движок готов, распознаю текст…", "Engine ready, recognizing text…"),
    OcrFirstRunHint => ("Первый запуск самый долгий: модель грузится в память, дальше движок остаётся тёплым", "The first run is the slowest: the model loads into memory, then the engine stays warm"),
    OcrResultTitle => ("Распознанный текст", "Recognized text"),
    OcrAddedToEnd => ("Текст добавлен в конец страницы — блок подсвечен", "Text added to the end of the page — the block is highlighted"),
    OcrCopiedReadonly => ("Страница-письмо только для чтения: текст скопирован в буфер обмена", "The email page is read-only: the text was copied to the clipboard"),
    OcrCopy => ("Скопировать", "Copy"),
    OcrCopied => ("Скопировано", "Copied"),
    OcrFailedToast => ("Ошибка OCR", "OCR failed"),
    SttDoneToast => ("Расшифровка готова — текст добавлен к записи", "Transcript ready — text added to the recording"),
    SttFailedToast => ("Ошибка расшифровки", "Transcription failed"),
    TtsDoneToast => ("Озвучка готова", "Speech ready"),
    TtsFailedToast => ("Ошибка озвучки", "Speech failed"),
    TtsEmptyToast => ("На странице нет текста", "The page has no text"),
    NeedComponentsToast => ("Установите компоненты в Интеграциях", "Install components in Integrations"),
    ViewerClose => ("Закрыть", "Close"),
    ViewerPage => ("стр.", "page"),
    ViewerZoom => ("Масштаб", "Zoom"),
    FitWidth => ("По ширине", "Fit width"),
    PdfLoading => ("Рендеринг PDF…", "Rendering PDF…"),
    PdfEngineMissing => ("Для PDF нужен движок — установите его в Интеграциях", "PDF needs its engine — install it in Integrations"),
    PdfPagesCount => ("страниц", "pages"),
    OcrPrompt => ("Распознай весь текст на изображении, сохрани структуру строк", "Transcribe all text in the image, preserving line structure"),
    VaultsAndProjects => ("Хранилища и проекты", "Vaults and Projects"),
    RecentVaults => ("Недавние хранилища и проекты", "Recent Vaults and Projects"),
    CurrentVaultHeader => ("Текущее хранилище", "Current Vault"),
    OpenOtherFolder => ("Выбрать другую папку…", "Choose another folder…"),
    IndexProject => ("Синхронизировать базу знаний проекта", "Sync Project Codebase"),
    OpenProjectAsVault => ("Открыть проект как базу знаний…", "Open project as knowledge vault…"),
    ProjectVaultBadge => ("Проект", "Project"),
    PersonalVaultBadge => ("Личное хранилище", "Personal Vault"),
    CollapseAllFolders => ("Свернуть все подпапки", "Collapse all subfolders"),
    ExpandAllFolders => ("Развернуть все подпапки", "Expand all subfolders"),
    SyncProjectTooltip => ("Синхронизировать базу знаний проекта с кодом", "Sync project knowledge vault with code"),

    // ---- v2.12.0 QoL wave -------------------------------------------------
    PageSort => ("Сортировка", "Sort"),
    PageSortManual => ("Как в хранилище", "Vault order"),
    PageSortTitleAsc => ("Заголовок А→Я", "Title A→Z"),
    PageSortTitleDesc => ("Заголовок Я→А", "Title Z→A"),
    PageSortNewest => ("Сначала новые", "Newest first"),
    PageSortOldest => ("Сначала старые", "Oldest first"),
    Pinned => ("Закреплённые", "Pinned"),
    RecentPages => ("Недавние", "Recent"),
    Pin => ("Закрепить страницу", "Pin page"),
    Unpin => ("Открепить страницу", "Unpin page"),
    PinnedToast => ("Страница закреплена", "Page pinned"),
    UnpinnedToast => ("Страница откреплена", "Page unpinned"),
    SortApplied => ("Сортировка изменена", "Sort changed"),
    WordsShort => ("слов", "words"),
    EditedNow => ("изменено только что", "edited just now"),
    EditedMinutes => ("изменено {n} мин назад", "edited {n}m ago"),
    EditedHours => ("изменено {n} ч назад", "edited {n}h ago"),
    EditedDays => ("изменено {n} дн назад", "edited {n}d ago"),
    CommandWrapBody => ("Перенос строк: вкл/выкл", "Toggle word wrap"),
    WrapOn => ("Перенос строк включён", "Word wrap on"),
    WrapOff => ("Перенос строк выключен", "Word wrap off"),
    CommandCopyMarkdown => ("Скопировать страницу как Markdown", "Copy page as Markdown"),
    CopiedMarkdown => ("Markdown скопирован", "Markdown copied"),
    CommandCopyBody => ("Скопировать текст страницы", "Copy page text"),
    CopiedBody => ("Текст страницы скопирован", "Page text copied"),
    TemplateMeeting => ("Новая заметка о встрече", "New meeting note"),
    TemplateTodo => ("Новый список задач", "New todo list"),
    TemplateJournal => ("Новая запись дневника", "New journal page"),
    TemplateCreated => ("Страница из шаблона создана", "Template page created"),
    CommandCopyVaultPath => ("Скопировать путь хранилища", "Copy vault path"),
    PathCopied => ("Путь скопирован", "Path copied"),
    CommandRevealVault => ("Открыть папку хранилища", "Reveal vault folder"),
    RevealFailed => ("Не удалось открыть папку", "Could not open the folder"),
    CommandTogglePin => ("Закрепить/открепить страницу", "Pin/unpin page"),
    CommandShowShortcuts => ("Шпаргалка по клавишам", "Keyboard shortcuts"),
    ShortcutsTitle => ("Клавиши", "Keyboard shortcuts"),
    ShortcutsGeneral => ("Общее", "General"),
    ShortcutsNavigation => ("Навигация", "Navigation"),
    ShortcutsPages => ("Страницы", "Pages"),
    ShortcutsView => ("Вид", "View"),
    ShcPalette => ("Палитра команд", "Command palette"),
    ShcSearch => ("Поиск по страницам", "Search pages"),
    ShcHelp => ("Эта шпаргалка", "This cheat sheet"),
    ShcLocale => ("Co-Thinker: локальный критик", "Co-Thinker: local critique"),
    ShcNav => ("Следующая / предыдущая страница", "Next / previous page"),
    ShcForward => ("Вперёд по истории", "Forward in history"),
    ShcJump => ("Прыжок к странице 1…9", "Jump to page 1…9"),
    ShcViews => ("Виды: Alt+1…6, цикл Ctrl+Tab", "Views: Alt+1…6, cycle Ctrl+Tab"),
    ShcNew => ("Новая страница", "New page"),
    ShcQuickCapture => ("Быстрая заметка: новая страница и фокус в заголовок", "Quick capture: new page, focus on the subject"),
    ShcToday => ("Сегодня: открыть или создать страницу дня (Hobonichi)", "Today: open or create the Hobonichi day page"),
    ShcDayNav => ("Предыдущий / следующий день дневника", "Previous / next diary day"),
    CmdOpenToday => ("Сегодня: страница дня", "Today: day page"),
    CmdOpenYesterday => ("Вчера: страница дня", "Yesterday: day page"),
    CmdOpenTomorrow => ("Завтра: страница дня", "Tomorrow: day page"),
    CmdDayHint => ("Открыть или создать, без дублей", "Open or create, never duplicates"),
    ShcSave => ("Сохранить страницу", "Save page"),
    ShcUndo => ("Отмена / повтор", "Undo / redo"),
    ShcDuplicate => ("Дубликат страницы", "Duplicate page"),
    ShcPinRow => ("Закрепить/открепить текущую", "Pin/unpin current page"),
    ShcRename => ("Переименовать: фокус в заголовок", "Rename: focus the subject"),
    ShcDelete => ("Удалить страницу", "Delete page"),
    ShcReload => ("Перечитать хранилище", "Reload vault"),
    ShcExport => ("Экспорт .eml", "Export .eml"),
    ShcSync => ("Синхронизация почты", "Mail sync"),
    ShcZen => ("Полноэкранный режим", "Zen mode"),
    ShcSidebar => ("Скрыть/показать сайдбар", "Toggle sidebar"),
    ShcWide => ("Широкий холст", "Wide canvas"),
    ShcZoom => ("Масштаб: увеличить / уменьшить / сброс", "Zoom in / out / reset"),
    ShcWrap => ("Перенос строк", "Word wrap"),
    ShcTopBottom => ("Прокрутка в начало / в конец", "Scroll to top / bottom"),
    ShcFaq => ("FAQ (включая версию приложения)", "FAQ (includes the app version)"),
    FooterThreads => ("тредов", "threads"),
    AboutVersion => ("Версия", "Version"),
    TemplateMeetingH1 => ("Встреча", "Meeting"),
    TemplateMeetingAgenda => ("Повестка", "Agenda"),
    TemplateMeetingDecisions => ("Решения", "Decisions"),
    TemplateMeetingFollowUp => ("Что дальше", "Follow-up"),
    TemplateTodoTitle => ("Задачи", "Tasks"),
    TemplateJournalDate => ("Дата", "Date"),
    TemplateHobonichiDay => ("Hobonichi: страница дня", "Hobonichi: day page"),
    TemplateHobonichiWeek => ("Hobonichi: недельный обзор", "Hobonichi: weekly review"),
    TemplateHobonichiMonth => ("Hobonichi: трекер привычек на месяц", "Hobonichi: monthly habit tracker"),
    TemplateHobonichiYear => ("Hobonichi: годовая сетка", "Hobonichi: year grid"),
    TemplateMood => ("Настроение", "Mood"),
    TemplateOneLine => ("Одна строка дня", "One line of the day"),
    TemplateGratitude => ("Благодарность / заметка", "Gratitude / note"),
    TemplateWeekReview => ("Итоги недели", "Week review"),
    TemplateHabits => ("Привычки", "Habits"),
    TemplateYearGrid => ("Год", "Year"),
    CmdInbox => ("Inbox: быстрая запись в сегодняшний день", "Inbox: quick capture into today"),
    InboxHint => ("Одна строка, Enter — в страницу дня", "One line, Enter drops it into today"),
    InboxSaved => ("Записано в сегодняшний день", "Captured into today"),
    ShcInbox => ("Inbox: быстрая запись в сегодняшний день", "Inbox: quick capture into today"),
    CmdOnThisDay => ("В этот день в прошлые годы", "On this day in past years"),
    OnThisDayNone => ("В этот день в прошлые годы записей нет", "No entries on this day in past years"),
    TemplateEvening => ("Вечерний обзор", "Evening review"),
    TemplateEveningDone => ("Сделано сегодня", "Done today"),
    TemplateEveningTomorrow => ("Завтра", "Tomorrow"),
    TemplateFutureLetter => ("Письмо себе через год", "Letter to myself in a year"),
    TemplateFutureOpen => ("Открыть", "Open on"),
    CmdFutureLetters => ("Письма себе: проверить наступившие", "Future letters: check due ones"),
    FutureLettersDue => ("Писем себе наступило", "Future letters due"),
    TemplatePerson => ("Человек: даты и встречи", "Person: dates and meetings"),
    TemplatePersonDates => ("Важные даты (ММ-ДД)", "Important dates (MM-DD)"),
    TemplatePersonMeetings => ("Встречи и заметки", "Meetings and notes"),
    TemplatePersonGifts => ("Подарки и идеи", "Gifts and ideas"),
    CmdMoodMonth => ("Настроение месяца: собрать полоску", "Month mood: build the strip"),
    MoodMonthSaved => ("Полоска настроения в странице месяца", "Mood strip saved to the month page"),
    CmdSaveSearch => ("Сохранить текущий поиск", "Save current search"),
    CmdCycleSearch => ("Сохранённые поиски: следующий", "Saved searches: next"),
    SearchSaved => ("Поиск сохранён", "Search saved"),
    NoSavedSearches => ("Сохранённых поисков нет", "No saved searches yet"),
    CmdLargeFont => ("Крупный шрифт / обычный", "Large font / normal"),
    CmdReading => ("Режим чтения: крупный шрифт и zen", "Reading mode: large font and zen"),
    CmdExportWeek => ("Экспорт недели одним письмом .eml", "Export the week as one .eml"),
    WeekExported => ("Неделя экспортирована письмом", "Week exported as email"),
    ReminderSnooze => ("Отложить напоминание на завтра", "Snooze reminder until tomorrow"),
    Repeat => ("Повтор", "Repeat"),
    RepeatOff => ("Без повтора", "No repeat"),
    RepeatDaily => ("Каждый день", "Daily"),
    RepeatWeekly => ("Каждую неделю", "Weekly"),
    RepeatMonthly => ("Каждый месяц", "Monthly"),
    RepeatYearly => ("Каждый год", "Yearly"),
    CmdOcrImage => ("OCR: распознать картинку или скриншот в страницу", "OCR: recognize an image or screenshot into the page"),
    CmdOcrHint => ("Нужна локальная модель OCR из каталога компонентов; без неё честно откроется каталог", "Needs the local OCR model from the components catalog; without it the catalog opens"),
    CmdVoiceNote => ("Голосовая заметка в сегодняшний день", "Voice note into today"),
    CmdVoiceHint => ("Запись в .eml-вложение; транскрипт — только если установлена локальная модель Whisper", "Records into an .eml attachment; transcript only if a local Whisper model is installed"),
    VoiceRecording => ("Идёт запись — останови в блоке голосовой заметки", "Recording — stop it in the voice-note block"),
    VoiceNoStt => ("Голос сохранён как аудио. Транскрипта нет: модель Whisper не установлена (каталог компонентов)", "Voice saved as audio. No transcript: no Whisper model installed (components catalog)"),
    VoiceMicFailed => ("Микрофон недоступен — блок заметки создан, запись не началась", "Microphone unavailable — note block created, recording did not start"),
    CmdLockPage => ("Зашифровать страницу… (пароль)", "Encrypt page… (passphrase)"),
    CmdLockHint => ("Открытый .eml удаляется только после проверки расшифровки; пароль не восстановить", "The plaintext .eml is removed only after a decrypt check; the passphrase cannot be recovered"),
    CmdUnlockPage => ("Отпереть страницу: расшифровать .eml.asc из хранилища", "Unlock page: decrypt an .eml.asc from the vault"),
    PageLocked => ("Страница заперта в хранилище", "Page locked inside the vault"),
    LockFailed => ("Не удалось запереть страницу — открытый файл не тронут", "Could not lock the page — the plaintext file is untouched"),
    ShcOcr => ("OCR картинки в страницу", "OCR an image into the page"),
    ShcVoice => ("Голосовая заметка в сегодняшний день", "Voice note into today"),

    // Storage integrity verifier (A4 / S6)
    CommandVerifyVault => ("Проверить целостность хранилища…", "Verify vault integrity…"),
    CommandVerifyHint => ("Проверить .eml-капсулы, вики-ссылки и иерархию проекта", "Check .eml capsules, wiki-links and project hierarchy"),
    VerifyTitle => ("Целостность хранилища", "Vault integrity"),
    VerifySubtitle => ("Проверка .capsule: .eml-капсулы, вики-ссылки и родительские связи", "Checks .capsule: .eml capsules, wiki-links and parent hierarchy"),
    VerifyTarget => ("Путь", "Path"),
    VerifyCapsules => ("Капсулы: проверено / корректно", "Capsules: checked / valid"),
    VerifyLinks => ("Вики-ссылки: всего / разрешено", "Wiki-links: total / resolved"),
    VerifyPassed => ("PASSED", "PASSED"),
    VerifyFailed => ("FAILED", "FAILED"),
    VerifyPassedHint => ("Целостность подтверждена: все ссылки и иерархия в порядке.", "Integrity verified: all links and hierarchy are valid."),
    VerifyFailedHint => ("Обнаружены проблемы: смотрите списки ниже.", "Problems found: see the lists below."),
    VerifyClean => ("Ошибок и предупреждений нет.", "No errors or warnings."),
    VerifyBrokenLinks => ("Битые ссылки", "Broken links"),
    VerifyBrokenParents => ("Битые родительские связи", "Broken parents"),
    VerifyWarnings => ("Предупреждения", "Warnings"),
    VerifyErrors => ("Ошибки", "Errors"),
    VerifyErrorTitle => ("Хранилище не проверено", "Vault not verified"),
    VerifyEmpty => ("Отчёт ещё не сформирован.", "No report yet."),

    // Project workspace dashboard (B1–B2)
    ProjectTitle => ("Рабочая область проекта", "Project workspace"),
    ProjectMenuHint => ("Дашборд проекта: модули, документы, техдолг", "Project dashboard: modules, docs, tech debt"),
    ProjectEmptyTitle => ("Это личное хранилище", "This is a personal vault"),
    ProjectEmptyBody => ("Откройте папку проекта с кодом, чтобы CapsuleCraft построил базу знаний в .capsule и показал модули, документацию, техдолг и задачи.", "Open a project folder with code so CapsuleCraft can build a .capsule knowledge vault and show its modules, docs, tech debt and tasks."),
    ProjectIndexCta => ("Индексировать проект…", "Index a project…"),
    ProjectReindex => ("Переиндексировать", "Re-index"),
    ProjectVerify => ("Проверить целостность", "Verify integrity"),
    ProjectRevealSource => ("Открыть папку исходников", "Reveal source folder"),
    ProjectSourceRevealed => ("Папка исходников открыта", "Source folder opened"),
    ProjectRefresh => ("Проверить изменения", "Check changes"),
    ProjectMetaSection => ("О проекте", "Project"),
    ProjectRootPath => ("Корень проекта", "Project root"),
    ProjectLastIndexed => ("Последняя индексация", "Last indexed"),
    ProjectNeverIndexed => ("Ещё не индексировался", "Not indexed yet"),
    ProjectOverviewPage => ("Открыть обзор", "Open overview"),
    ProjectStatsSection => ("Сводка", "Overview"),
    ProjectSubsystemsLabel => ("Подсистемы", "Subsystems"),
    ProjectModulesLabel => ("Модули", "Modules"),
    ProjectDocsLabel => ("Документы", "Docs"),
    ProjectDebtLabel => ("Техдолг", "Tech debt"),
    ProjectOpenTasksLabel => ("Открытые задачи", "Open tasks"),
    ProjectModuleOne => ("модуль", "module"),
    ProjectModuleFew => ("модуля", "modules"),
    ProjectModuleMany => ("модулей", "modules"),
    ProjectDebtShort => ("TODO", "TODO"),
    ProjectChangedSection => ("Изменилось с индексации", "Changed since last index"),
    ProjectChangedEmpty => ("Всё актуально: изменений нет", "Up to date: no changes"),
    ProjectChangedNew => ("Новые", "New"),
    ProjectChangedModified => ("Изменённые", "Modified"),
    ProjectChangedDeleted => ("Удалённые", "Deleted"),
    ProjectSubsystemsSection => ("Подсистемы и модули", "Subsystems and modules"),
    ProjectNoModules => ("Модули не найдены", "No modules indexed"),
    ProjectDocsSection => ("Реестр документации", "Documentation registry"),
    ProjectNoDocs => ("Документация не найдена", "No documentation indexed"),
    ProjectDebtSection => ("Технический долг", "Tech debt"),
    ProjectNoDebt => ("TODO и FIXME не найдены", "No TODO or FIXME found"),
    ProjectTasksSection => ("Сводка задач", "Task summary"),
    ProjectOpenPlanning => ("Открыть планирование", "Open planning"),
    ProjectSyncDone => ("Проект синхронизирован", "Project synchronized"),
    ProjectModulesWord => ("модулей", "modules"),
    ProjectUpdatedWord => ("обновлено", "updated"),
    ProjectRemovedWord => ("удалено", "removed"),
    ProjectIndexError => ("Ошибка индексации проекта", "Error indexing project"),
    ProjectSyncError => ("Ошибка синхронизации проекта", "Error syncing project"),
    // Wave 5 (C6 + B3): sidebar context menu, multi-select and saved views.
    ViewsSection => ("Представления", "Views"),
    SaveView => ("Сохранить", "Save"),
    SaveViewHint => ("Сохранить текущий режим и фильтры планирования", "Save the current planning mode and filters"),
    SaveViewTitle => ("Новое представление", "New view"),
    SaveViewName => ("Название", "Name"),
    SaveViewPlaceholder => ("Например, На этой неделе", "e.g. This week"),
    ViewNameEmpty => ("Введите название представления", "Enter a view name"),
    ViewSaved => ("Представление сохранено", "View saved"),
    ViewSaveFailed => ("Не удалось сохранить представление", "Could not save view"),
    ViewDeleted => ("Представление удалено", "View deleted"),
    ViewDeleteFailed => ("Не удалось удалить представление", "Could not delete view"),
    ViewApplied => ("Представление применено", "View applied"),
    DeleteView => ("Удалить представление", "Delete view"),
    NoSavedViews => ("Сохранённых представлений пока нет", "No saved views yet"),
    CommandSavePlanningView => ("Сохранить представление планирования", "Save planning view"),
    CommandSavePlanningViewHint => ("Запомнить текущий режим и фильтры как страницу-представление", "Remember the current mode and filters as a view page"),
    ContextRename => ("Переименовать", "Rename"),
    ContextDuplicate => ("Дублировать", "Duplicate"),
    ContextPin => ("Закрепить", "Pin"),
    ContextUnpin => ("Открепить", "Unpin"),
    ContextCopyLink => ("Копировать [[ссылку]]", "Copy [[link]]"),
    ContextExport => ("Экспорт", "Export"),
    SelectedCount => ("выбрано", "selected"),
    DeleteSelectedTitle => ("Удалить выбранные страницы", "Delete selected pages"),
    DeleteSelectedHint => ("Файлы будут перемещены в корзину.", "Files will be moved to the trash."),
    PagesTrashed => ("Страницы перемещены в корзину", "Pages moved to the trash"),
    DuplicatedMany => ("Создано копий", "Duplicates created"),
    PagesExported => ("Страницы экспортированы", "Pages exported"),
    // ---- wave 6: C8 vault move/copy/bundle, B9 git, B5 user templates ----
    CommandMovePageToVault => ("Переместить страницу в хранилище…", "Move page to vault…"),
    CommandMovePageToVaultHint => ("Страница и её потомки переезжают в выбранное хранилище", "Move the page and its descendants into another vault"),
    CommandCopyPageToVault => ("Копировать страницу в хранилище…", "Copy page to vault…"),
    CommandCopyPageToVaultHint => ("Копия страницы с потомками в выбранном хранилище", "Copy the page and its descendants into another vault"),
    CommandExportPageBundle => ("Экспорт набора страниц (zip)…", "Export page bundle (zip)…"),
    CommandExportPageBundleHint => ("Страница с потомками одним архивом для переноса", "The page and its descendants as one portable archive"),
    CommandImportPageBundle => ("Импорт набора страниц…", "Import page bundle…"),
    CommandImportPageBundleHint => ("Загрузить zip-набор .eml в текущее хранилище", "Import a zip bundle of .eml pages into this vault"),
    CommandSaveAsTemplate => ("Сохранить страницу как шаблон", "Save page as template"),
    CommandSaveAsTemplateHint => ("Сделать открытую страницу шаблоном в папке Templates", "Turn the open page into a reusable template in the Templates folder"),
    CommandNewUserTemplate => ("Новая страница из шаблона", "New page from template"),
    CommandNewUserTemplateHint => ("Пользовательский шаблон хранилища", "User template stored in the vault"),
    CommandCommitVault => ("Git: закоммитить хранилище", "Git: Commit vault"),
    CommandCommitVaultHint => ("Снимок всех изменений: git add -A && git commit (git должен быть в PATH)", "Snapshot all changes: git add -A && git commit (git must be on PATH)"),
    GitHistory => ("История git", "Git history"),
    GitNoHistory => ("Коммитов ещё нет", "No commits yet"),
    BundleMoved => ("Страниц перемещено", "Pages moved"),
    BundleCopied => ("Страниц скопировано", "Pages copied"),
    BundleExported => ("Страниц в архиве", "Pages exported"),
    BundleImported => ("Страниц импортировано", "Pages imported"),
    BundleFailed => ("Операция с хранилищем не удалась", "Vault operation failed"),
    TemplateSaved => ("Шаблон сохранён", "Template saved"),
    TemplateSaveFailed => ("Не удалось сохранить шаблон", "Could not save template"),
    TemplateCreateFailed => ("Не удалось создать страницу из шаблона", "Could not create page from template"),
    TemplatePageCreated => ("Страница создана из шаблона", "Page created from template"),
    CommitDone => ("Коммит создан", "Committed"),
    CommitNoChanges => ("Нечего коммитить", "Nothing to commit"),
    CommitFailed => ("Коммит не удался", "Commit failed"),

    // ---- #84 git sync --------------------------------------------------------
    CommandSyncVault => ("Git: синхронизировать хранилище", "Git: Sync vault"),
    CommandSyncVaultHint => ("Коммит локальных правок, затем fetch, merge и push в remote (Ctrl Shift G)", "Commit local edits, then fetch, merge and push to the remote (Ctrl Shift G)"),
    GitSyncTitle => ("Синхронизация хранилища (git)", "Git vault sync"),
    GitSyncDesc => ("Укажите URL удалённого репозитория (HTTPS или SSH). Токены не хранятся в приложении — аутентификацию выполняет git credential helper или SSH-ключ.", "Enter the remote repository URL (HTTPS or SSH). Tokens are never stored by the app — git's credential helper or your SSH key handles auth."),
    GitSyncCredNote => ("Токены не хранятся: аутентификацию выполняет git credential helper или SSH-ключ.", "No tokens stored: the git credential helper or your SSH key handles auth."),
    GitSyncRemoteLabel => ("Remote origin", "Remote origin"),
    GitSyncRemoteUrl => ("URL удалённого репозитория", "Remote URL"),
    GitSyncBranch => ("Ветка", "Branch"),
    GitSyncAhead => ("Впереди", "Ahead"),
    GitSyncBehind => ("Позади", "Behind"),
    GitSyncDirty => ("Есть незакоммиченные изменения", "Uncommitted changes"),
    GitSyncClean => ("Рабочее дерево чистое", "Working tree clean"),
    GitSyncNoRepo => ("Хранилище ещё не git-репозиторий — сохранение remote или синхронизация создадут его", "Vault is not a git repository yet — saving a remote or syncing will initialise it"),
    GitSyncNoRemote => ("не настроен", "not configured"),
    GitSyncRemoteHint => ("https://github.com/user/vault.git или git@github.com:user/vault.git", "https://github.com/user/vault.git or git@github.com:user/vault.git"),
    GitSyncSaveRemote => ("Сохранить remote", "Save remote"),
    GitSyncSyncNow => ("Синхронизировать", "Sync now"),
    GitSyncClose => ("Закрыть", "Close"),
    GitSyncStatusLabel => ("Состояние", "Status"),
    GitSyncOpen => ("Git: синхронизация хранилища", "Git: vault sync"),
    GitSyncDone => ("Синхронизация завершена", "Sync complete"),
    GitSyncFailed => ("Синхронизация не удалась", "Sync failed"),
    GitSyncConflict => ("Конфликт: локальные изменения сохранены, merge отменён", "Conflict: local changes kept, merge aborted"),
    GitSyncNeedsRemote => ("Сначала укажите URL git-remote", "Configure a git remote URL first"),
    GitSyncRemoteSaved => ("Remote сохранён", "Remote saved"),
    GitSyncRemoteInvalid => ("Некорректный URL remote", "Invalid remote URL"),
    GitSyncLastSync => ("Последняя синхронизация", "Last sync"),
    GitSyncNever => ("ещё не синхронизировалось", "never"),
    ShcGitSync => ("Синхронизация с git", "Git sync"),

    // ---- #80 paste -> blocks -------------------------------------------------
    CommandPasteAsBlocks => ("Вставить как блоки", "Paste as blocks"),
    CommandPasteAsBlocksHint => ("Превратить буфер обмена (Markdown, CSV/TSV, таблицы) в блоки открытой страницы", "Turn the clipboard (Markdown, CSV/TSV, tables) into blocks on the open page"),
    PastedBlocks => ("Вставлено блоков: {n}", "Pasted {n} blocks"),
    PasteBlocksNeedPage => ("Вставить как блоки можно только в открытую нативную страницу", "Paste as blocks needs an open native page"),

    // ---- #81 create task from email -------------------------------------------
    CommandCreateTaskFromMail => ("Создать задачу из письма", "Create task from email"),
    CommandCreateTaskFromMailHint => ("Сделать страницу-задачу из открытого письма со сроком на сегодня", "Turn the open email into a task page due today"),
    CreateTaskFromEmailButton => ("Создать задачу", "Create task"),
    TaskFromEmailSubject => ("Задача: {subject}", "Task: {subject}"),
    TaskFromEmailFallbackItem => ("Задача", "Task"),
    TaskFromEmailCreated => ("Задача создана", "Task created"),
    TaskFromEmailNeedMail => ("Откройте письмо или страницу, чтобы создать задачу", "Open an email or a page to create a task"),

    // ---- #80 phase 2 HTML page import ---------------------------------------
    HtmlPageImportNotice => (
        "HTML импортирован в упрощённом виде: без CSS, картинок и скриптов; сложные таблицы развёрнуты в абзацы.",
        "HTML imported in simplified form: no CSS, images or scripts; complex tables are flattened into paragraphs."
    ),

    // ---- static wiki site export ---------------------------------------------
    CommandExportSite => ("Экспорт сайта-вики", "Export wiki site"),
    CommandExportSiteHint => ("Статический HTML-сайт из vault", "Static HTML site from the vault"),
    SiteExportWindowTitle => ("Экспорт сайта-вики", "Export wiki site"),
    SiteExportTitle => ("Название сайта", "Site title"),
    SiteExportThemeLabel => ("Тема оформления", "Theme"),
    SiteExportThemePaper => ("Paper — светлая", "Paper — light"),
    SiteExportThemeSlate => ("Slate — тёмная", "Slate — dark"),
    SiteExportFolderLabel => ("Папка вывода", "Output folder"),
    SiteExportBrowse => ("Обзор…", "Browse…"),
    SiteExportRun => ("Экспортировать", "Export"),
    SiteExportFolderRequired => ("Укажите папку для сайта", "Choose an output folder for the site"),
    SiteExported => ("Сайт экспортирован", "Site exported"),
}

pub fn t(locale: Locale, key: Key) -> &'static str {
    key.get(locale)
}

/// Sidebar footer counter: "стр. 3 из 6" / "page 3 of 6", with an em dash
/// when no page is open. Replaces the old literal `PageCount` string that
/// rendered as "стр. .eml".
pub fn page_range(locale: Locale, current: Option<usize>, total: usize) -> String {
    match current {
        Some(n) => format!(
            "{} {} {} {}",
            t(locale, Key::PageShort),
            n,
            t(locale, Key::PageRangeOf),
            total
        ),
        None => format!(
            "{} – {} {}",
            t(locale, Key::PageShort),
            t(locale, Key::PageRangeOf),
            total
        ),
    }
}

/// Body line for the bulk-delete confirmation modal: the selected page count
/// plus the trash hint, both localized.
pub fn bulk_delete_body(locale: Locale, count: usize) -> String {
    format!(
        "{}. {}",
        plural(locale, count, Key::PageOne, Key::PageFew, Key::PageMany),
        t(locale, Key::DeleteSelectedHint)
    )
}

/// "1 page / 3 pages" with the right plural form for the locale.
///
/// English has two forms; Russian needs three (`1 блок`, `2 блока`,
/// `5 блоков`), so callers always pass all three and English simply reuses
/// `one` for the singular and `many` for everything else.
pub fn plural(locale: Locale, count: usize, one: Key, few: Key, many: Key) -> String {
    let key = match locale {
        Locale::En => {
            if count == 1 {
                one
            } else {
                many
            }
        }
        Locale::Ru => {
            let last_two = count % 100;
            let last = count % 10;
            if last == 1 && last_two != 11 {
                one
            } else if (2..=4).contains(&last) && !(12..=14).contains(&last_two) {
                few
            } else {
                many
            }
        }
    };
    format!("{} {}", count, t(locale, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_both_languages() {
        // The macro cannot produce a missing side, but an empty string would
        // still be a silent hole in the UI.
        for key in Key::all_keys() {
            assert!(!key.ru().is_empty(), "empty RU string for {:?}", key);
            assert!(!key.en().is_empty(), "empty EN string for {:?}", key);
        }
    }

    #[test]
    fn english_strings_are_cyrillic_free() {
        // Strict EN purism: the English locale must never render Russian,
        // so no EN column may contain a single Cyrillic character.
        for key in Key::all_keys() {
            let en = key.en();
            assert!(
                !en.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
                "EN string for {:?} contains Cyrillic: {:?}",
                key,
                en
            );
        }
    }

    #[test]
    fn locale_switches() {
        assert_eq!(t(Locale::Ru, Key::Today), "Сегодня");
        assert_eq!(t(Locale::En, Key::Today), "Today");
        assert_eq!(Locale::Ru.other(), Locale::En);
    }

    #[test]
    fn russian_plurals_follow_the_three_forms() {
        let plural_blocks = |count| {
            plural(
                Locale::Ru,
                count,
                Key::BlockOne,
                Key::BlockFew,
                Key::BlockMany,
            )
        };
        assert_eq!(plural_blocks(1), "1 блок");
        assert_eq!(plural_blocks(2), "2 блока");
        assert_eq!(plural_blocks(4), "4 блока");
        assert_eq!(plural_blocks(5), "5 блоков");
        assert_eq!(plural_blocks(11), "11 блоков");
        assert_eq!(plural_blocks(21), "21 блок");
        assert_eq!(plural_blocks(22), "22 блока");
        assert_eq!(plural_blocks(112), "112 блоков");
    }

    #[test]
    fn english_plurals_have_two_forms() {
        assert_eq!(
            plural(Locale::En, 1, Key::ReplyOne, Key::ReplyFew, Key::ReplyMany),
            "1 reply"
        );
        assert_eq!(
            plural(Locale::En, 2, Key::ReplyOne, Key::ReplyFew, Key::ReplyMany),
            "2 replies"
        );
    }

    #[test]
    fn page_range_names_the_open_page() {
        // The sidebar footer used to render the literal "стр. .eml"; the
        // counter must now name the open page and the total.
        assert_eq!(page_range(Locale::Ru, Some(3), 6), "стр. 3 из 6");
        assert_eq!(page_range(Locale::En, Some(3), 6), "page 3 of 6");
        assert_eq!(page_range(Locale::Ru, None, 6), "стр. – из 6");
        assert_eq!(page_range(Locale::En, None, 6), "page – of 6");
    }

    #[test]
    fn word_plural_forms() {
        assert_eq!(
            plural(Locale::Ru, 1, Key::WordOne, Key::WordFew, Key::WordMany),
            "1 слово"
        );
        assert_eq!(
            plural(Locale::Ru, 3, Key::WordOne, Key::WordFew, Key::WordMany),
            "3 слова"
        );
        assert_eq!(
            plural(Locale::Ru, 61, Key::WordOne, Key::WordFew, Key::WordMany),
            "61 слово"
        );
        assert_eq!(
            plural(Locale::En, 7, Key::WordOne, Key::WordFew, Key::WordMany),
            "7 words"
        );
    }

    fn has_cyrillic(text: &str) -> bool {
        text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
    }

    #[test]
    fn git_sync_strings_are_consistent() {
        // #84: palette titles follow the "Git: ..." pattern in both locales.
        assert_eq!(t(Locale::En, Key::CommandCommitVault), "Git: Commit vault");
        assert_eq!(
            t(Locale::Ru, Key::CommandCommitVault),
            "Git: закоммитить хранилище"
        );
        assert_eq!(t(Locale::En, Key::CommandSyncVault), "Git: Sync vault");
        assert_eq!(
            t(Locale::Ru, Key::CommandSyncVault),
            "Git: синхронизировать хранилище"
        );
        assert_eq!(t(Locale::Ru, Key::ShcGitSync), "Синхронизация с git");
        assert_eq!(t(Locale::En, Key::ShcGitSync), "Git sync");

        // Hints stay actionable: commit mentions add -A && commit, sync mentions
        // the full pipeline and the Ctrl Shift G shortcut.
        assert!(t(Locale::En, Key::CommandCommitVaultHint).contains("git add -A && git commit"));
        assert!(t(Locale::Ru, Key::CommandCommitVaultHint).contains("git add -A && git commit"));
        let en_sync_hint = t(Locale::En, Key::CommandSyncVaultHint).to_lowercase();
        for part in ["commit", "fetch", "merge", "push", "ctrl shift g"] {
            assert!(
                en_sync_hint.contains(part),
                "EN sync hint is missing {part:?}: {}",
                t(Locale::En, Key::CommandSyncVaultHint)
            );
        }
        let ru_sync_hint = t(Locale::Ru, Key::CommandSyncVaultHint).to_lowercase();
        for part in ["коммит", "fetch", "merge", "push", "ctrl shift g"] {
            assert!(
                ru_sync_hint.contains(part),
                "RU sync hint is missing {part:?}: {}",
                t(Locale::Ru, Key::CommandSyncVaultHint)
            );
        }

        // Modal description must explain that tokens are never stored.
        assert!(t(Locale::En, Key::GitSyncDesc).contains("Tokens are never stored"));
        assert!(t(Locale::Ru, Key::GitSyncDesc).contains("Токены не хранятся"));
    }

    #[test]
    fn git_sync_new_keys_are_localized() {
        let new_keys = [
            Key::GitSyncCredNote,
            Key::GitSyncRemoteUrl,
            Key::GitSyncBranch,
            Key::GitSyncAhead,
            Key::GitSyncBehind,
            Key::GitSyncDirty,
            Key::GitSyncClean,
            Key::GitSyncNoRepo,
            Key::GitSyncNoRemote,
            Key::GitSyncLastSync,
            Key::GitSyncNever,
        ];
        for key in new_keys {
            let ru = t(Locale::Ru, key);
            let en = t(Locale::En, key);
            assert!(!ru.is_empty(), "empty RU string for {:?}", key);
            assert!(!en.is_empty(), "empty EN string for {:?}", key);
            assert!(has_cyrillic(ru), "RU string for {:?} has no Cyrillic: {ru:?}", key);
            assert!(
                !has_cyrillic(en),
                "EN string for {:?} contains Cyrillic: {en:?}",
                key
            );
            assert_ne!(ru, en, "RU and EN identical for {:?}: {ru:?}", key);
        }
    }
}
