//! Словарь окна: у каждого ключа обязательны обе строки.

use crate::worker::LoadError;
use anvil_gpui::Lang;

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
    title: "F3D UI — просмотр моделей", "F3D UI — model viewer";
    view: "Просмотр", "View";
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
