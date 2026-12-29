//! Командная строка и управление дополнительной командой Проводника.
//! При обычном запуске обращений к реестру нет.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

mod registration;
pub use registration::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{RevealError, manage, reveal_in_explorer};

/// Имя глагола команды в меню Проводника.
pub const VERB_NAME: &str = "AgitAngst.Faska.View";
pub const DEFAULT_EXTENSIONS: [&str; 6] = [".glb", ".gltf", ".obj", ".stl", ".ply", ".fbx"];

/// Язык окна и подписи команды Проводника.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageArg {
    Ru,
    En,
}

/// Выбор темы при запуске.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeArg {
    Light,
    Dark,
    System,
}

/// Явное управление командой Проводника.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExplorerAction {
    #[default]
    Install,
    Update,
    Remove,
}

impl ExplorerAction {
    /// Ключ командной строки этого действия.
    pub fn flag(self) -> &'static str {
        match self {
            ExplorerAction::Install => "--install-explorer",
            ExplorerAction::Update => "--update-explorer",
            ExplorerAction::Remove => "--remove-explorer",
        }
    }
}

/// Неизвестный аргумент при обычном запуске вызывает предупреждение.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseIssue {
    /// Ключ `--open` остался без значения.
    MissingValue(&'static str),
    /// `--bench` встретился, но ни одного пути после него нет.
    MissingBenchFiles,
    /// Два разных действия Проводника в одной командной строке.
    ConflictingExplorerActions,
    MixedModes,
    /// Токен, не распознанный как ключ и не оказавшийся значением ключа.
    Unknown(OsString),
}

impl fmt::Display for ParseIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseIssue::MissingValue(flag) => write!(f, "Missing value for {flag}"),
            ParseIssue::MissingBenchFiles => write!(f, "Missing files after --bench"),
            ParseIssue::ConflictingExplorerActions => {
                write!(f, "Conflicting Explorer actions")
            }
            ParseIssue::MixedModes => write!(f, "Use Explorer actions separately from --open and --bench"),
            ParseIssue::Unknown(token) => write!(f, "Unknown argument: {}", token.to_string_lossy()),
        }
    }
}

/// Результат разбора `args_os` без программы (первый элемент отбрасывается вызывающим).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedArgs {
    /// Значение последнего `--open ...` (прежнее поведение: последнее побеждает).
    pub open: Option<PathBuf>,
    /// Все токены после `--bench` дословно как пути; `None` — ключа не было.
    pub bench: Option<Vec<PathBuf>>,
    pub language: Option<LanguageArg>,
    pub theme: Option<ThemeArg>,
    pub explorer: Option<ExplorerAction>,
    pub issues: Vec<ParseIssue>,
}

/// Итоговый режим запуска после разбора.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    Bench(Vec<PathBuf>),
    Explorer(ExplorerAction),
    Ui(UiLaunch),
    Invalid(Vec<ParseIssue>),
}

/// Параметры обычного запуска UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiLaunch {
    pub language: Option<LanguageArg>,
    pub theme: Option<ThemeArg>,
    pub open: Option<PathBuf>,
}

impl ParsedArgs {
    /// Действия с реестром разрешены только отдельной, однозначной командой.
    pub fn launch(&self) -> Launch {
        let fatal: Vec<ParseIssue> =
            self.issues.iter().filter(|i| !matches!(i, ParseIssue::Unknown(_))).cloned().collect();
        if !fatal.is_empty() {
            return Launch::Invalid(fatal);
        }
        if let Some(files) = &self.bench {
            return Launch::Bench(files.clone());
        }
        if let Some(action) = self.explorer {
            return Launch::Explorer(action);
        }
        Launch::Ui(UiLaunch { language: self.language, theme: self.theme, open: self.open.clone() })
    }
}

/// Разбор по порядку, как прежний цикл в `main`, но значения ключей не
/// распознаются как ключи: следующий токен после `--open` — всегда путь
/// (даже вида `--<что-то>`), а после `--bench` все оставшиеся токены — пути.
/// Голый позиционный токен вне значений ключей прежней программой считался
/// неизвестным аргументом; здесь он попадает в [`ParsedArgs::issues`].
/// Формы `--open=<путь>` не поддерживаются (как раньше) и уходят в unknown.
pub fn parse_args<I>(args: I) -> ParsedArgs
where
    I: IntoIterator<Item = OsString>,
{
    let mut parsed = ParsedArgs::default();
    let mut iter = args.into_iter();
    while let Some(token) = iter.next() {
        let text = token.to_str();
        match text {
            Some("--bench") => {
                // Дословно все оставшиеся токены — файлы, как в прежнем коде.
                let files: Vec<PathBuf> = iter.by_ref().map(PathBuf::from).collect();
                if files.is_empty() {
                    parsed.issues.push(ParseIssue::MissingBenchFiles);
                }
                parsed.bench = Some(files);
            }
            Some("--open") => match iter.next() {
                Some(value) if !value.is_empty() => parsed.open = Some(PathBuf::from(value)),
                _ => parsed.issues.push(ParseIssue::MissingValue("--open")),
            },
            Some("--ru") => parsed.language = Some(LanguageArg::Ru),
            Some("--en") => parsed.language = Some(LanguageArg::En),
            Some("--light") => parsed.theme = Some(ThemeArg::Light),
            Some("--dark") => parsed.theme = Some(ThemeArg::Dark),
            Some("--system") => parsed.theme = Some(ThemeArg::System),
            Some("--install-explorer") => set_explorer(&mut parsed, ExplorerAction::Install),
            Some("--update-explorer") => set_explorer(&mut parsed, ExplorerAction::Update),
            Some("--remove-explorer") => set_explorer(&mut parsed, ExplorerAction::Remove),
            _ => parsed.issues.push(ParseIssue::Unknown(token)),
        }
    }
    if parsed.explorer.is_some() && (parsed.open.is_some() || parsed.bench.is_some() || !parsed.issues.is_empty()) {
        parsed.issues.push(ParseIssue::MixedModes);
    }
    parsed
}

fn set_explorer(parsed: &mut ParsedArgs, action: ExplorerAction) {
    match parsed.explorer {
        None => parsed.explorer = Some(action),
        Some(existing) if existing == action => {}
        Some(_) => parsed.issues.push(ParseIssue::ConflictingExplorerActions),
    }
}

/// Нормализация списка расширений: нижний регистр, ведущая точка, без дублей,
/// порядок первого вхождения. Пустое или не буквенно-цифровое значение — ошибка.
pub fn normalize_extensions<I, S>(extensions: I) -> Result<Vec<String>, ShellError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for ext in extensions {
        let raw = ext.as_ref().trim().trim_start_matches('.').to_ascii_lowercase();
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(ShellError::InvalidExtension(ext.as_ref().to_string()));
        }
        let with_dot = format!(".{raw}");
        if !out.contains(&with_dot) {
            out.push(with_dot);
        }
    }
    Ok(out)
}

/// Попадает ли путь под расширения модели: регистр не важен, точку в
/// конфигурации можно писать или нет. Файл без расширения — не модель.
pub fn is_supported_model_path(path: &Path, extensions: &[String]) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let needle = format!(".{}", ext.to_ascii_lowercase());
    extensions.iter().any(|e| e.eq_ignore_ascii_case(&needle))
}

/// Значение `--open`, прошедшее фильтр расширений; иначе `None`.
/// Фильтр решает вызывающая сторона: сама по себе неподдерживаемая модель
/// не ошибка разбора.
pub fn supported_open(parsed: &ParsedArgs, extensions: &[String]) -> Option<PathBuf> {
    parsed.open.as_ref().filter(|p| is_supported_model_path(p, extensions)).cloned()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod arguments {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn paths_never_trigger_shell_changes() {
        for key in ["--bench", "--install-explorer", "--update-explorer", "--remove-explorer"] {
            let p = parse_args(args(&["--open", key]));
            assert!(matches!(p.launch(), Launch::Ui(u) if u.open == Some(key.into())));
        }
        for rest in [["--open", "x.glb"], ["--bench", "y.stl"], ["--unexpected", "--dark"]] {
            let p = parse_args(args(&["--install-explorer", rest[0], rest[1]]));
            assert!(matches!(p.launch(), Launch::Invalid(_)));
        }
    }

    #[test]
    fn open_value_is_verbatim_cyrillic_spaces_ampersand() {
        let p = parse_args(args(&["--open", r"Каталог & файлы\Колесо & ось 01.glb"]));
        assert_eq!(p.open, Some(PathBuf::from(r"Каталог & файлы\Колесо & ось 01.glb")));
        assert!(p.issues.is_empty());
        assert!(matches!(p.launch(), Launch::Ui(UiLaunch { .. })));
    }

    #[test]
    fn open_value_may_look_like_a_flag() {
        // Путь на месте значения --open никогда не распознаётся как ключ.
        let p = parse_args(args(&["--open", "--rushed.glb", "--ru"]));
        assert_eq!(p.open, Some(PathBuf::from("--rushed.glb")));
        assert_eq!(p.language, Some(LanguageArg::Ru));
    }

    #[test]
    fn bench_consumes_everything_after_it_verbatim() {
        // Прежнее поведение: путь с именем флага после --bench — файл замеров.
        let p = parse_args(args(&["--ru", "--bench", "a.glb", "--dark", "b.glb"]));
        assert_eq!(p.bench, Some(vec![PathBuf::from("a.glb"), PathBuf::from("--dark"), PathBuf::from("b.glb")]));
        assert!(matches!(p.launch(), Launch::Bench(_)));
    }

    #[test]
    fn missing_values_and_empty_bench_are_invalid() {
        let p = parse_args(args(&["--open"]));
        assert!(matches!(p.launch(), Launch::Invalid(_)));
        let p = parse_args(args(&["--bench"]));
        assert!(matches!(p.launch(), Launch::Invalid(_)));
    }

    #[test]
    fn bare_path_and_unknown_flags_do_not_break_ui_launch() {
        let p = parse_args(args(&["model.glb", "--wat", "--en", "--dark"]));
        assert_eq!(p.open, None);
        assert_eq!(p.issues.len(), 2);
        assert!(matches!(p.issues[0], ParseIssue::Unknown(_)));
        assert!(matches!(p.launch(), Launch::Ui(UiLaunch { .. })));
    }

    #[test]
    fn legacy_modes_preserved_last_wins() {
        let p =
            parse_args(args(&["--ru", "--light", "--en", "--dark", "--system", "--open", "a.glb", "--open", "b.glb"]));
        assert_eq!(p.language, Some(LanguageArg::En));
        assert_eq!(p.theme, Some(ThemeArg::System));
        assert_eq!(p.open, Some(PathBuf::from("b.glb")));
    }

    #[test]
    fn explorer_flags_and_conflict() {
        let p = parse_args(args(&["--install-explorer"]));
        assert_eq!(p.launch(), Launch::Explorer(ExplorerAction::Install));
        let p = parse_args(args(&["--remove-explorer", "--remove-explorer"]));
        assert_eq!(p.launch(), Launch::Explorer(ExplorerAction::Remove));
        let p = parse_args(args(&["--install-explorer", "--update-explorer"]));
        assert!(matches!(p.launch(), Launch::Invalid(_)));
    }

    #[test]
    fn extension_filter_is_case_insensitive() {
        let exts = normalize_extensions(["glb", ".OBJ", "fbx"]).unwrap();
        assert_eq!(exts, [".glb", ".obj", ".fbx"]);
        assert!(is_supported_model_path(Path::new("a.GLB"), &exts));
        assert!(is_supported_model_path(Path::new("a.fbx"), &exts));
        assert!(!is_supported_model_path(Path::new("a.txt"), &exts));
        assert!(!is_supported_model_path(Path::new("noext"), &exts));
        let parsed = parse_args(args(&["--open", "a.txt"]));
        assert_eq!(supported_open(&parsed, &exts), None);
        assert!(normalize_extensions(["."]).is_err());
        assert!(normalize_extensions(["a b"]).is_err());
    }
}
