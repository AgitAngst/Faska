//! Словарь окна: у каждого ключа обязательны обе строки.

use crate::worker::LoadError;
use anvil_gpui::Lang;

pub(super) const BRAND: &str = "Faska";

macro_rules! messages {
    ($($key:ident: $ru:literal, $en:literal;)*) => {
        pub(super) struct Text {
            $(pub $key: &'static str,)*
        }
        const RU: Text = Text { $($key: $ru,)* };
        const EN: Text = Text { $($key: $en,)* };

        #[test]
        fn every_message_has_both_translations() {
            $(
                assert!(!RU.$key.trim().is_empty() && !EN.$key.trim().is_empty(), stringify!($key));
                assert_ne!(RU.$key, EN.$key, stringify!($key));
                assert!(!EN.$key.chars().any(|c| ('А'..='я').contains(&c)), stringify!($key));
            )*
        }
    }
}

messages! {
    title: "Faska — просмотр моделей", "Faska — model viewer";
    view: "Просмотр", "View";
    compare: "Сравнить", "Compare";
    compare_layout: "Способ сравнения", "Comparison layout";
    compare_files: "Файлы сравнения", "Compared files";
    choose_a: "Выбрать A…", "Choose A…";
    choose_b: "Выбрать B…", "Choose B…";
    select_side: "Активная сторона", "Active side";
    side_a: "Сторона A", "Side A";
    side_b: "Сторона B", "Side B";
    first_in_a: "Первый файл откроется в A", "First file opens in A";
    choose_other: "Выбрать B в сравнении", "Choose B in comparison";
    choose_model: "Откройте модель для этой команды.", "Open a model to use this command.";
    swap: "Поменять местами", "Swap sides";
    beside: "Рядом", "Side by side";
    wipe: "Шторка", "Wipe";
    solo_a: "Только A", "A only";
    solo_b: "Только B", "B only";
    wipe_position: "Положение шторки", "Wipe position";
    compare_help: "Подробнее: сравнение", "Details: comparison";
    compare_info: "У A и B одна камера. Enter вписывает A, Home возвращает её исходный вид. Выберите сторону для ленты, F5 и закладок. Ctrl+Shift+O открывает B. Границу шторки можно перетащить.", "A and B share a camera. Enter fits A; Home restores its initial view. Select a side for the strip, F5 and bookmarks. Ctrl+Shift+O opens B. Drag the wipe divider to move it.";
    compare_keys: "Рядом, шторка, во весь кадр, обмен", "Side by side, wipe, full view, swap";
    tools: "Инструменты", "Tools";
    tools_hint: "Показать или скрыть инструменты · Ctrl+T", "Show or hide tools · Ctrl+T";
    close_tools: "Закрыть инструменты", "Close tools";
    back_tools: "К инструментам", "Back to tools";
    retry: "Повторить", "Retry";
    reload: "Обновить модель", "Reload model";
    reload_hint: "Перечитать выбранную модель · F5", "Reload the selected model · F5";
    watch: "Автообновление", "Auto-reload";
    watch_info: "После экспорта обновляет открытые файлы и известные зависимости. При ошибке сохраняет показанную модель. F5 повторяет чтение выбранной стороны.", "Reloads open files and known dependencies after export. If an export fails, the previous model stays visible. Press F5 to retry the selected side.";
    watch_help: "Подробнее: автообновление", "Details: auto-reload";
    bookmarks: "Закладки", "Bookmarks";
    book_help: "Подробнее: закладки", "Details: bookmarks";
    book_info: "Закладка хранит путь и ракурс выбранной модели на этом компьютере. У одного файла может быть несколько ракурсов. Чтобы изменить или удалить запись, сначала выберите её.", "A bookmark stores the selected model’s path and camera on this computer. A file can have several views. Select a bookmark to rename or remove it.";
    find_book: "Поиск по закладкам", "Search bookmarks";
    find_ph: "Название или путь…", "Name or path…";
    new_book: "Добавить закладку…", "Add bookmark…";
    book_name: "Название закладки", "Bookmark name";
    book_example: "Например, крепление", "For example, mounting bracket";
    book_empty: "Закладок пока нет", "No bookmarks yet";
    book_missing: "Проверьте путь к файлу или удалите закладку.", "Check the file path or remove the bookmark.";
    book_bad_name: "Введите от 1 до 120 символов.", "Enter 1 to 120 characters.";
    book_saved: "Закладка сохранена", "Bookmark saved";
    book_renamed: "Закладка переименована", "Bookmark renamed";
    book_removed: "Закладка удалена", "Bookmark removed";
    profile_error: "Проверьте файл закладок и доступ к профилю, затем повторите.", "Check the bookmarks file and profile permissions, then retry.";
    book_limit: "Список заполнен. Удалите ненужные закладки.", "The list is full. Remove unused bookmarks.";
    book_busy: "Закладки открыты для записи в другом окне. Повторите позже.", "Another window is saving bookmarks. Try again later.";
    book_changed: "Запись уже удалена. Обновите список.", "The bookmark has been removed. Refresh the list.";
    book_damaged: "Файл закладок повреждён или записан другой версией. Восстановите bookmarks.json из своей копии.", "The bookmark file is damaged or in another format. Restore bookmarks.json from your backup.";
    rename: "Переименовать…", "Rename…";
    remove: "Удалить…", "Remove…";
    remove_book: "Удалить закладку?", "Remove bookmark?";
    remove_info: "Модель и другие закладки останутся на месте.", "The model and other bookmarks will be kept.";
    confirm_remove: "Удалить", "Remove";
    previous_page: "Предыдущая страница", "Previous page";
    next_page: "Следующая страница", "Next page";
    save: "Сохранить", "Save";
    cancel: "Отмена", "Cancel";
    capture: "Снимок", "Snapshot";
    save_png: "Сохранить PNG…", "Save PNG…";
    copy_image: "Копировать снимок", "Copy snapshot";
    transparent_bg: "Прозрачный фон", "Transparent background";
    capture_help: "Подробнее: снимок", "Details: snapshot";
    capture_info: "В снимок входит вся область модели без отметок и панелей. Прозрачность в буфере зависит от принимающего приложения. Существующие файлы не заменяются.", "Captures the entire viewport without markers or controls. Clipboard transparency depends on the receiving app. Existing files are never replaced.";
    capture_ready: "Снимок готов", "Snapshot ready";
    capture_wait: "Создаём снимок…", "Taking snapshot…";
    capture_changed: "Вид изменился. Повторите снимок.", "View changed. Take another snapshot.";
    capture_failed: "Не удалось получить кадр. Уменьшите окно и повторите.", "Could not capture the frame. Reduce the window size and retry.";
    capture_exists: "Файл уже существует. Выберите другое имя.", "File already exists. Choose another name.";
    capture_file: "Не удалось сохранить PNG. Выберите другую папку.", "Could not save the PNG. Choose another folder.";
    capture_buffer: "Буфер обмена недоступен. Повторите копирование.", "Clipboard unavailable. Try copying again.";
    measure: "Измерения", "Measurements";
    measure_distance: "Измерить расстояние", "Measure distance";
    measure_stop: "Завершить выбор", "Stop picking";
    measure_clear: "Очистить измерение", "Clear measurement";
    measure_help: "Подробнее: измерения", "Details: measurements";
    measure_info: "Длина приблизительна: точки выбираются по карте глубины. Габариты относятся к исходной позе. Единицы модели не переводятся в физические. Прицел: стрелки, Shift для шага 10 пикселей, Enter для выбора.", "Distance is approximate: points use the depth image. Dimensions refer to the original pose. Model units are not converted to physical units. Use arrows to aim, Shift for 10 px steps and Enter to pick.";
    measure_first: "Выберите первую точку на поверхности", "Pick the first point on the surface";
    measure_second: "Выберите вторую точку на той же модели", "Pick the second point on the same model";
    measure_miss: "Под прицелом фон. Выберите точку на модели.", "Background hit. Pick a point on the model.";
    measure_other: "Выберите точку на исходной стороне.", "Pick a point on the original side.";
    measure_stale: "Модель изменилась. Выберите точку заново.", "Model changed. Pick the point again.";
    dimensions: "Габариты по осям", "Axis dimensions";
    units: "ед. модели", "model units";
    no_geometry: "Для этого формата габариты недоступны.", "Dimensions are unavailable for this format.";
    partial_geometry: "Не удалось прочитать все координаты. Проверьте геометрию и сжатие.", "Could not read every coordinate. Check geometry and compression.";
    tool_keys: "Инструменты, закладки, измерения", "Tools, bookmarks, measurements";
    photo_keys: "Сохранить / копировать снимок", "Save / copy snapshot";
    viewport: "Область модели", "Model viewport";
    language: "Язык", "Language";
    theme: "Тема", "Theme";
    system: "Система", "System";
    dark: "Тёмная", "Dark";
    light: "Светлая", "Light";
    choose: "Выберите модель", "Choose a model";
    open: "Открыть…", "Open…";
    open_other: "Открыть другой файл…", "Open another file…";
    empty: "Откройте 3D-модель", "Open a 3D model";
    drop_hint: "Перетащите файл в окно или нажмите Ctrl+O", "Drop a file here or press Ctrl+O";
    read_only: "Просмотр не меняет модель и связанные файлы", "Viewing leaves the model and linked files unchanged";
    failed: "Не удалось открыть файл", "Could not open the file";
    missing: "Файл не найден. Проверьте путь.", "File not found. Check the path.";
    unavailable: "Нет доступа к файлу. Проверьте права на чтение.", "Cannot access the file. Check read permissions.";
    unsupported: "Установленный F3D не поддерживает этот формат.", "The installed F3D cannot read this format.";
    damaged: "F3D не смог прочитать модель. Проверьте файл и его зависимости.", "F3D could not read the model. Check the file and its dependencies.";
    render_error: "Не удалось отобразить модель. Проверьте драйвер видеокарты.", "Cannot display this model. Check the graphics driver.";
    startup: "Не удалось запустить просмотр", "Could not start the viewer";
    repair: "Проверьте установку F3D 3.5 x64 и драйвер OpenGL, затем перезапустите программу.", "Check your F3D 3.5 x64 installation and OpenGL driver, then restart the viewer.";
    dialog_error: "Не удалось открыть диалог выбора файла.", "Could not open the file picker.";
    dismiss: "Скрыть сообщение", "Dismiss message";
    loading: "Загрузка…", "Loading…";
    closing: "Завершение работы…", "Closing…";
    previous: "Предыдущий файл · ←", "Previous file · ←";
    next: "Следующий файл · →", "Next file · →";
    of: "из", "of";
    pin: "Закрепить ракурс", "Pin view";
    pin_hint: "Закрепить ракурс при листании · P", "Pin view while browsing · P";
    undo: "Вернуть предыдущий ракурс", "Previous view";
    undo_hint: "Вернуть предыдущий ракурс · Backspace", "Previous view · Backspace";
    fit_hint: "Вписать с текущего направления · Enter", "Fit from current direction · Enter";
    ortho: "Ортография", "Orthographic";
    ortho_hint: "Ортографическая проекция · 5", "Orthographic projection · 5";
    info: "Подробнее: ракурс и проекция", "Details: view and projection";
    explanation: "«Закрепить ракурс» сохраняет положение камеры и масштаб при листании версий в одних координатах. В ортографии дальние детали не уменьшаются.", "Pin view keeps the camera and scale when browsing versions that share coordinates. In orthographic projection, distant parts keep their size.";
    orientation: "Ориентация", "Orientation";
    cube: "Куб ориентации. Стрелки — поворот, Enter — ближайшая грань.", "Orientation cube. Arrow keys rotate, Enter selects the nearest face.";
    front: "Спереди", "Front";
    right: "Справа", "Right";
    top: "Сверху", "Top";
    iso: "Изометрия", "Isometric";
    home: "Исходный", "Home";
    home_hint: "Исходный вид · Home", "Home view · Home";
    only: "Только модель", "Model only";
    only_hint: "Только модель · H", "Model only · H";
    controls: "Управление", "Controls";
    folder: "Папка", "Folder";
    modes: "Режим", "Mode";
    ribbon: "Лента", "Strip";
    ribbon_hint: "Показать или скрыть ленту миниатюр", "Show or hide the thumbnail strip";
    search: "Поиск по папке", "Search folder";
    search_ph: "Имя или расширение…", "Name or extension…";
    clear_search: "Очистить поиск", "Clear search";
    folder_first: "Откройте модель, чтобы увидеть файлы её папки", "Open a model to see its folder";
    folder_empty: "В папке нет поддерживаемых моделей", "No supported models in this folder";
    nothing_found: "Ничего не найдено", "Nothing found";
    adjust_search: "Измените запрос или очистите поиск", "Change the query or clear the search";
    folder_keys_hint: "Стрелки — выбор · Enter — открыть · Ctrl+F — поиск", "Arrows — select · Enter — open · Ctrl+F — search";
    folder_select: "Выбор в папке", "Select in folder";
    inspect: "Осмотр", "Inspect";
    appearance: "Внешний вид", "Appearance";
    original_view: "Как в файле", "Original";
    clay: "Глина", "Clay";
    appearance_info: "«Глина» скрывает цвета и текстуры, чтобы лучше видеть форму. «Как в файле» заново читает модель и возвращает её материалы. Ракурс сохраняется.", "Clay hides colours and textures to reveal the shape. Original reloads the file to restore its materials and keeps your camera view.";
    details_appearance: "Подробнее: внешний вид", "Details: appearance";
    edges: "Рёбра", "Edges";
    edges_info: "Показывает рёбра поверх модели. Так можно оценить плотность сетки и направление разбиения.", "Draws edges over the model to show mesh density and layout.";
    details_edges: "Подробнее: рёбра", "Details: edges";
    floor_grid: "Сетка пола", "Floor grid";
    grid_info: "Добавляет сетку на уровне пола модели — помогает оценить наклон и положение относительно плоскости.", "Adds a grid at the model's floor level, helping judge tilt and position.";
    details_grid: "Подробнее: сетка пола", "Details: floor grid";
    light_setting: "Яркость света", "Light intensity";
    light_info: "Яркость освещения от 0 до 2. Начальное значение — 1,25. Стрелки меняют её на 0,05, Page Up и Page Down — на 0,25.", "Light intensity ranges from 0 to 2 and starts at 1.25. Arrow keys adjust it by 0.05, Page Up and Page Down by 0.25.";
    details_light: "Подробнее: яркость света", "Details: light intensity";
    model_info: "Сведения о модели", "Model info";
    name_label: "Имя файла", "File name";
    format_label: "Формат", "Format";
    size_label: "Размер", "Size";
    path_label: "Путь", "Path";
    copy_path: "Скопировать полный путь", "Copy full path";
    inspect_home: "Исходный вид", "Home view";
    reset_inspect: "Сбросить настройки осмотра", "Reset inspection settings";
    inspect_empty: "Откройте модель, чтобы настроить её осмотр", "Open a model to adjust its inspection";
    inspect_hint: "Материал, рёбра, сетка и свет", "Material, edges, grid and light";
    thumb_failed: "Миниатюру построить не удалось", "Thumbnail unavailable";
    help: "Управление · F1", "Controls · F1";
    browse: "Предыдущий / следующий файл", "Previous / next file";
    orbit: "Вращать вокруг центра", "Orbit around the centre";
    drag: "ЛКМ", "Left drag";
    pan: "Сдвинуть изображение", "Pan";
    pan_gesture: "Shift+ЛКМ / СКМ", "Shift+drag / MMB";
    zoom: "Масштаб к указателю", "Zoom at pointer";
    wheel: "Колесо", "Wheel";
    focus: "Центр вращения на поверхности", "Orbit centre on surface";
    double_click: "Двойной щелчок", "Double-click";
    views: "Спереди, справа, сверху, изометрия", "Front, right, top, isometric";
    reset: "Вписать / исходный вид", "Fit / home view";
    restore: "Показать панели / закрыть справку", "Show panels / close help";
    key_hint: "Для команд камеры и листания щёлкните по области модели.", "Click the model viewport to use camera and browsing shortcuts.";
    mouse_hint: "ЛКМ — вращать   ·   Колесо — масштаб   ·   Двойной щелчок — фокус", "Drag to orbit   ·   Wheel to zoom   ·   Double-click to focus";
}

pub(super) fn get(lang: Lang) -> &'static Text {
    match lang {
        Lang::Ru => &RU,
        Lang::En => &EN,
    }
}

impl Text {
    pub fn error(&self, code: LoadError) -> &'static str {
        match code {
            LoadError::Missing => self.missing,
            LoadError::Unavailable => self.unavailable,
            LoadError::Unsupported => self.unsupported,
            LoadError::Damaged => self.damaged,
            LoadError::Render => self.render_error,
        }
    }
}

#[test]
fn window_titles_keep_the_brand_in_both_languages() {
    assert_eq!(BRAND, "Faska");
    assert_eq!(super::window_title(Lang::Ru), format!("{BRAND} — просмотр моделей"));
    assert_eq!(super::window_title(Lang::En), format!("{BRAND} — model viewer"));
}
