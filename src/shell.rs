//! Команда Проводника Windows и разбор аргументов запуска (задачи 6.1–6.2).
//!
//! Модуль намеренно не зависит от UI и от `anvil-gpui`: парсинг,
//! построение команды реестра, установка/обновление/удаление/откат и показ
//! файла вызываются из программы снаружи (подключает второй исполнитель).
//! Рабочая регистрация при тестах не затрагивается: операции работают через
//! [`RegistryStore`], тесты используют [`MemoryStore`], а живой `reg.exe`
//! получает только явно созданный [`RegExeStore`] с заданным корнем.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Имя глагола команды в меню Проводника.
pub const VERB_NAME: &str = "AgitAngst.Faska.View";
/// Расширения по умолчанию (дизайн, раздел 5): список можно сузить снаружи.
pub const DEFAULT_EXTENSIONS: [&str; 6] = [".glb", ".gltf", ".obj", ".stl", ".ply", ".fbx"];
/// Корень в `HKCU`, под которым создаются глаголы. Менять приложение по
/// умолчанию нельзя: только дополнительная статическая подкоманда.
pub const DEFAULT_CLASSES_ROOT: &str = r"HKCU\Software\Classes\SystemFileAssociations";
/// Подпись команды по умолчанию; вызывающая сторона передаёт локализованную.
pub const DEFAULT_LABEL: &str = "Открыть в Faska";

const MULTI_SELECT_NAME: &str = "MultiSelectModel";
const MULTI_SELECT_VALUE: &str = "Single";
const NEVER_DEFAULT_NAME: &str = "NeverDefault";
/// Имена значений глагола без команды: `(Default)`, `MultiSelectModel`,
/// `NeverDefault`, затем значение `(Default)` подключаемой подкоманды `command`.
const VALUE_NAMES: [&str; 4] = ["", MULTI_SELECT_NAME, NEVER_DEFAULT_NAME, "command"];

// ---------------------------------------------------------------------------
// Разбор аргументов запуска (6.1)
// ---------------------------------------------------------------------------

/// Язык из прежних ключей запуска; сопоставление с типами UI — снаружи.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageArg {
    Ru,
    En,
}

/// Тема из прежних ключей запуска; сопоставление с типами UI — снаружи.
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

/// Проблема разбора. Не fatal сама по себе: прежнее поведение программы —
/// напечатать неизвестное и продолжить запуск UI; решение принимает вызывающая сторона.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseIssue {
    /// Ключ `--open` / `--bench` остался без значения.
    MissingValue(&'static str),
    /// `--bench` встретился, но ни одного пути после него нет.
    MissingBenchFiles,
    /// Два разных действия Проводника в одной командной строке.
    ConflictingExplorerActions,
    /// Токен, не распознанный как ключ и не оказавшийся значением ключа.
    Unknown(OsString),
}

impl fmt::Display for ParseIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseIssue::MissingValue(flag) => write!(f, "ключ {flag} без значения"),
            ParseIssue::MissingBenchFiles => write!(f, "ключ --bench без файлов моделей"),
            ParseIssue::ConflictingExplorerActions => {
                write!(f, "несколько разных действий Проводника")
            }
            ParseIssue::Unknown(token) => write!(f, "неизвестный аргумент: {}", token.to_string_lossy()),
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
    /// Режим запуска. Приоритет прежнего `main`: `--bench` раньше всего, затем
    /// явное действие Проводника, затем UI. Ошибки вида «без значения» и
    /// конфликт действий дают [`Launch::Invalid`]; неизвестные токены режим
    /// не ломают (как раньше: сообщение и продолжение).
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
    let mut iter = args.into_iter().peekable();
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
                Some(value) => parsed.open = Some(PathBuf::from(value)),
                None => parsed.issues.push(ParseIssue::MissingValue("--open")),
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

// ---------------------------------------------------------------------------
// Ошибки и конфиг регистрации
// ---------------------------------------------------------------------------

/// Ошибка операций Проводника. Сообщения не содержат путей к исполняемому файлу;
/// детали `reg.exe` (только наш ключ реестра) могут попасть в `Registry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    /// Расширение не буквенно-цифровое после точки.
    InvalidExtension(String),
    /// Путь программы пуст, не абсолютен или содержит кавычку/перевод строки:
    /// такую команду `REG_SZ` для оболочки безопасно не построить.
    InvalidExePath,
    /// Одноимённый глагол принадлежит другому владельцу либо частично изменён
    /// извне так, что принадлежность нам не доказана.
    ForeignConflict { extensions: Vec<String> },
    /// Обновление запрошено, но своей команды нет ни под одним расширением.
    NotInstalled,
    /// Операция хранилища не выполнена; откат уже применён вызывающим уровнем
    /// либо не потребовался (см. вариант `RolledBack`).
    Registry(String),
    /// Запись на середине операции отказала; все уже изменённые ключи возвращены
    /// к снимку до операции.
    RolledBack { source: String },
    /// Запись отказала, и вернуть снимок полностью не удалось: перечислены
    /// расширения, чьё состояние могло измениться.
    RollbackFailed { source: String, extensions: Vec<String> },
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShellError::InvalidExtension(ext) => write!(f, "неверное расширение: {ext}"),
            ShellError::InvalidExePath => write!(f, "неверный путь к программе для команды Проводника"),
            ShellError::ForeignConflict { extensions } => {
                write!(f, "команда Проводника под {} занята другим владельцем", extensions.join(", "))
            }
            ShellError::NotInstalled => write!(f, "своя команда Проводника не установлена"),
            ShellError::Registry(msg) => write!(f, "операция реестра не выполнена: {msg}"),
            ShellError::RolledBack { source } => {
                write!(f, "операция прервана и откачена: {source}")
            }
            ShellError::RollbackFailed { source, extensions } => {
                write!(f, "операция прервана, откат не завершён для {}: {source}", extensions.join(", "))
            }
        }
    }
}

impl std::error::Error for ShellError {}

/// Желаемое состояние глагола: исполняемый файл, расширения, подпись.
/// `classes_root` обязан оставаться под управлением вызывающей стороны:
/// для живой проверки на одноразовой машине ему передают изолированный корень.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterConfig {
    pub exe_path: PathBuf,
    pub extensions: Vec<String>,
    pub label: String,
    pub classes_root: String,
}

impl RegisterConfig {
    pub fn new(exe_path: PathBuf) -> Result<Self, ShellError> {
        Ok(Self {
            exe_path,
            extensions: normalize_extensions(DEFAULT_EXTENSIONS)?,
            label: DEFAULT_LABEL.to_string(),
            classes_root: DEFAULT_CLASSES_ROOT.to_string(),
        })
    }

    pub fn with_extensions(mut self, extensions: &[String]) -> Result<Self, ShellError> {
        self.extensions = normalize_extensions(extensions.iter())?;
        Ok(self)
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn with_classes_root(mut self, root: impl Into<String>) -> Self {
        self.classes_root = root.into().trim_end_matches('\\').to_string();
        self
    }

    fn verb_key(&self, ext: &str) -> String {
        format!(r"{}\{}\shell\{}", self.classes_root, ext, VERB_NAME)
    }

    fn command_key(&self, ext: &str) -> String {
        format!(r"{}\command", self.verb_key(ext))
    }

    /// Желаемые значения одного глагола: подпись, `MultiSelectModel`,
    /// `NeverDefault`, команда. Индекс соответствует `VALUE_NAMES`.
    fn desired_values(&self) -> Result<[String; 4], ShellError> {
        Ok([self.label.clone(), MULTI_SELECT_VALUE.to_string(), String::new(), build_open_command(&self.exe_path)?])
    }
}

/// Команда подкоманды: `"<абс. путь>" --open "%1"`. Кавычки внутри пути и
/// переводы строки запрещены: оболочка выполнит строку как есть, и символы
/// пути обязаны остаться одним аргументом, а не командами.
pub fn build_open_command(exe: &Path) -> Result<String, ShellError> {
    let text = exe.to_str().ok_or(ShellError::InvalidExePath)?;
    if text.is_empty() || !exe.is_absolute() || text.contains(['"', '\n', '\r']) {
        return Err(ShellError::InvalidExePath);
    }
    Ok(format!("\"{text}\" --open \"%1\""))
}

/// Обратный разбор именно нашей команды; чужой шаблон — `None`.
fn parse_our_command(value: &str) -> Option<String> {
    let rest = value.strip_prefix('"')?;
    let end = rest.find('"')?;
    let exe = &rest[..end];
    if exe.is_empty() || &rest[end + 1..] != " --open \"%1\"" {
        return None;
    }
    Some(exe.to_string())
}

// ---------------------------------------------------------------------------
// Хранилище реестра
// ---------------------------------------------------------------------------

/// Минимальные операции над реестром. Имя значения `""` — значение по умолчанию.
pub trait RegistryStore {
    fn get(&self, key: &str, name: &str) -> Result<Option<String>, ShellError>;
    fn set(&mut self, key: &str, name: &str, value: &str) -> Result<(), ShellError>;
    fn delete_value(&mut self, key: &str, name: &str) -> Result<(), ShellError>;
    /// Удалить ключ, только если он пуст (нет значений и подключей).
    fn delete_key_if_empty(&mut self, key: &str) -> Result<(), ShellError>;
    fn is_key_empty(&self, key: &str) -> Result<bool, ShellError>;
}

/// Тестовое хранилище в памяти: снимок до/после сравнивается дословно,
/// рабочая регистрация Windows не затрагивается никогда.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    /// ключ (регистр сохранён при записи, поиск без регистра) -> имя -> значение
    values: BTreeMap<String, BTreeMap<String, String>>,
    /// Все когда-либо созданные ключи, включая пустые промежуточные.
    keys: BTreeSet<String>,
}

fn key_id(key: &str) -> String {
    key.to_ascii_lowercase()
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_key(&mut self, key: &str) {
        // Создаём ключ и всех предков, как `reg add` / RegCreateKeyEx.
        let mut current = String::new();
        for part in key.split('\\') {
            if !current.is_empty() {
                current.push('\\');
            }
            current.push_str(part);
            self.keys.insert(key_id(&current));
        }
        self.values.entry(key_id(key)).or_default();
    }

    pub fn has_key(&self, key: &str) -> bool {
        self.keys.contains(&key_id(key))
    }

    /// Дословный снимок: строки `ключ | имя | значение`, ключ/имя — как записаны
    /// при создании (для сравнения снимков до и после).
    pub fn snapshot_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (key, vals) in &self.values {
            for (name, value) in vals {
                lines.push(format!("{key} | {name} | {value}"));
            }
        }
        lines.sort();
        lines
    }
}

impl RegistryStore for MemoryStore {
    fn get(&self, key: &str, name: &str) -> Result<Option<String>, ShellError> {
        Ok(self.values.get(&key_id(key)).and_then(|vals| vals.get(&name.to_ascii_lowercase())).cloned())
    }

    fn set(&mut self, key: &str, name: &str, value: &str) -> Result<(), ShellError> {
        self.ensure_key(key);
        // Имена значений Windows нечувствительны к регистру; храним нижний регистр
        // имени для предсказуемых снимков, кроме особого смысла не несёт.
        self.values.entry(key_id(key)).or_default().insert(name.to_ascii_lowercase(), value.to_string());
        Ok(())
    }

    fn delete_value(&mut self, key: &str, name: &str) -> Result<(), ShellError> {
        if let Some(vals) = self.values.get_mut(&key_id(key)) {
            vals.remove(&name.to_ascii_lowercase());
        }
        Ok(())
    }

    fn delete_key_if_empty(&mut self, key: &str) -> Result<(), ShellError> {
        if self.is_key_empty(key)? {
            let id = key_id(key);
            self.keys.remove(&id);
            self.values.remove(&id);
        }
        Ok(())
    }

    fn is_key_empty(&self, key: &str) -> Result<bool, ShellError> {
        let id = key_id(key);
        if !self.keys.contains(&id) {
            return Ok(true);
        }
        let has_values = self.values.get(&id).is_some_and(|v| !v.is_empty());
        let prefix = format!("{id}\\");
        let has_subkeys = self.keys.iter().any(|k| k.starts_with(&prefix));
        Ok(!has_values && !has_subkeys)
    }
}

/// Живое хранилище поверх `reg.exe`. Создаётся только вызывающей стороной для
/// настоящего действия или для изолированного корня на одноразовой машине;
/// само по себе ничего не пишет при создании.
#[derive(Debug, Clone)]
pub struct RegExeStore {
    /// Корень задан явно; значения по умолчанию — рабочая регистрация HKCU.
    pub root: String,
}

impl Default for RegExeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl RegExeStore {
    pub fn new() -> Self {
        Self { root: DEFAULT_CLASSES_ROOT.to_string() }
    }

    pub fn with_root(root: impl Into<String>) -> Self {
        Self { root: root.into().trim_end_matches('\\').to_string() }
    }
}

fn reg_fail(out: &std::process::Output) -> ShellError {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let first = stderr.lines().next().unwrap_or("reg.exe отказал").trim();
    ShellError::Registry(first.to_string())
}

fn run_reg(args: &[std::ffi::OsString]) -> Result<std::process::Output, ShellError> {
    Command::new("reg.exe").args(args).output().map_err(|e| ShellError::Registry(e.to_string()))
}

impl RegistryStore for RegExeStore {
    fn get(&self, key: &str, name: &str) -> Result<Option<String>, ShellError> {
        let display = if name.is_empty() { "(Default)" } else { name };
        let mut args = vec![OsString::from("query"), OsString::from(key)];
        if name.is_empty() {
            args.push(OsString::from("/ve"));
        } else {
            args.push(OsString::from("/v"));
            args.push(OsString::from(name));
        }
        let out = run_reg(&args)?;
        if !out.status.success() {
            // Ключ или значение отсутствует — обычное состояние «нет записи».
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(parse_reg_query_value(&text, display))
    }

    fn set(&mut self, key: &str, name: &str, value: &str) -> Result<(), ShellError> {
        let mut args = vec![
            OsString::from("add"),
            OsString::from(key),
            OsString::from("/t"),
            OsString::from("REG_SZ"),
            OsString::from("/d"),
            OsString::from(value),
            OsString::from("/f"),
        ];
        if name.is_empty() {
            args.push(OsString::from("/ve"));
        } else {
            args.push(OsString::from("/v"));
            args.push(OsString::from(name));
        }
        let out = run_reg(&args)?;
        if out.status.success() { Ok(()) } else { Err(reg_fail(&out)) }
    }

    fn delete_value(&mut self, key: &str, name: &str) -> Result<(), ShellError> {
        let mut args = vec![OsString::from("delete"), OsString::from(key), OsString::from("/f")];
        if name.is_empty() {
            args.push(OsString::from("/ve"));
        } else {
            args.push(OsString::from("/v"));
            args.push(OsString::from(name));
        }
        let out = run_reg(&args)?;
        if out.status.success() {
            Ok(())
        } else {
            // Отсутствие значения при удалении — не ошибка для идемпотентности.
            Ok(())
        }
    }

    fn delete_key_if_empty(&mut self, key: &str) -> Result<(), ShellError> {
        if !self.is_key_empty(key)? {
            return Ok(());
        }
        if self.get(key, "").is_err() {
            return Ok(());
        }
        let out = run_reg(&[OsString::from("delete"), OsString::from(key), OsString::from("/f")])?;
        let _ = out;
        Ok(())
    }

    fn is_key_empty(&self, key: &str) -> Result<bool, ShellError> {
        let out = run_reg(&[OsString::from("query"), OsString::from(key)])?;
        if !out.status.success() {
            return Ok(true);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        // Первая непустая строка — сам путь ключа; ещё строки = значения/подключи.
        Ok(text.lines().filter(|l| !l.trim().is_empty()).count() <= 1)
    }
}

/// Разбор одной строки вывода `reg query`: имя, `REG_SZ`, значение до конца строки.
fn parse_reg_query_value(output: &str, display_name: &str) -> Option<String> {
    for line in output.lines() {
        let Some(pos) = line.find("REG_SZ") else { continue };
        let name = line[..pos].trim();
        if name.eq_ignore_ascii_case(display_name) {
            let value = line[pos + "REG_SZ".len()..].trim_start_matches(' ');
            return Some(value.to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Состояние, установка, обновление, удаление, откат (6.2)
// ---------------------------------------------------------------------------

/// Состояние глагола под одним расширением.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionState {
    /// Глагола нет.
    Absent,
    /// Своя команда: распознан `exe`, `complete` — все четыре значения на месте
    /// и `MultiSelectModel`/`NeverDefault` не изменены извне.
    Ours { exe: String, complete: bool },
    /// Глагол есть, но принадлежность нам не доказана; трогать нельзя.
    Foreign,
}

/// Состояние по расширению.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStatus {
    pub extension: String,
    pub state: ExtensionState,
}

/// Общее состояние по всем расширениям конфига.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverallState {
    NotInstalled,
    Installed,
    /// Своя команда установлена, но ведёт на другую копию программы.
    Outdated,
    /// Смесь установленных и отсутствующих расширений или неполная своя запись.
    Partial,
    /// Хоть одно расширение занято чужим владельцем.
    Conflict,
}

/// Снимок значений одного глагола до операции — основа отката.
#[derive(Debug, Clone)]
struct ExtSnapshot {
    extension: String,
    /// `[подпись, MultiSelectModel, NeverDefault, команда]`
    before: [Option<String>; 4],
    state: ExtensionState,
}

fn classify(values: &[Option<String>; 4]) -> ExtensionState {
    if values.iter().all(Option::is_none) {
        return ExtensionState::Absent;
    }
    let Some(command) = &values[3] else {
        return ExtensionState::Foreign;
    };
    let Some(exe) = parse_our_command(command) else {
        return ExtensionState::Foreign;
    };
    // Остальные значения обязаны либо совпадать с нашими, либо отсутствовать:
    // постороннее значение = изменено извне до неузнаваемости.
    let multi_ok = values[1].as_deref().is_none_or(|v| v == MULTI_SELECT_VALUE);
    let never_ok = values[2].as_deref().is_none_or(|v| v.is_empty());
    let label_ok = values[0].as_deref().is_none_or(|v| !v.is_empty());
    if multi_ok && never_ok && label_ok {
        let complete = values[0].is_some() && values[1].is_some() && values[2].is_some();
        ExtensionState::Ours { exe, complete }
    } else {
        ExtensionState::Foreign
    }
}

fn snapshot(
    store: &dyn RegistryStore,
    config: &RegisterConfig,
) -> Result<Vec<(ExtensionStatus, ExtSnapshot)>, ShellError> {
    let mut out = Vec::new();
    for ext in &config.extensions {
        let verb = config.verb_key(ext);
        let command_key = config.command_key(ext);
        let mut values: [Option<String>; 4] = [None, None, None, None];
        values[0] = store.get(&verb, VALUE_NAMES[0])?;
        values[1] = store.get(&verb, VALUE_NAMES[1])?;
        values[2] = store.get(&verb, VALUE_NAMES[2])?;
        values[3] = store.get(&command_key, VALUE_NAMES[3])?;
        let state = classify(&values);
        out.push((
            ExtensionStatus { extension: ext.clone(), state: state.clone() },
            ExtSnapshot { extension: ext.clone(), before: values, state },
        ));
    }
    Ok(out)
}

/// Состояние по расширениям конфига без каких-либо записей.
pub fn status(store: &dyn RegistryStore, config: &RegisterConfig) -> Result<Vec<ExtensionStatus>, ShellError> {
    Ok(snapshot(store, config)?.into_iter().map(|(s, _)| s).collect())
}

/// Общее состояние для вызывающей стороны.
pub fn overall(statuses: &[ExtensionStatus], current_exe: &Path) -> OverallState {
    let current = current_exe.to_string_lossy();
    if statuses.iter().any(|s| s.state == ExtensionState::Foreign) {
        return OverallState::Conflict;
    }
    if statuses.iter().all(|s| s.state == ExtensionState::Absent) {
        return OverallState::NotInstalled;
    }
    let mut all_installed_here = true;
    let mut any_partial = false;
    for s in statuses {
        match &s.state {
            ExtensionState::Absent => any_partial = true,
            ExtensionState::Ours { exe, complete } => {
                if !complete {
                    any_partial = true;
                }
                if exe != current.as_ref() {
                    all_installed_here = false;
                }
            }
            ExtensionState::Foreign => unreachable!(),
        }
    }
    if any_partial {
        OverallState::Partial
    } else if all_installed_here {
        OverallState::Installed
    } else {
        OverallState::Outdated
    }
}

/// Отчёт об успешной операции.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OperationReport {
    pub action: ExplorerAction,
    /// Расширения, у которых что-то записано или удалено.
    pub changed: Vec<String>,
    /// Расширения, уже бывшие в желаемом состоянии.
    pub unchanged: Vec<String>,
    /// При удалении: чужие расширения, оставленные как есть.
    pub skipped_foreign: Vec<String>,
}

/// Восстановить снимок после сбоя: значения — дословно, затем подчистить
/// только те ключи, что сами создали и что оказались пустыми.
fn rollback(
    store: &mut dyn RegistryStore,
    config: &RegisterConfig,
    snaps: &[ExtSnapshot],
    source: ShellError,
) -> ShellError {
    let mut failed: Vec<String> = Vec::new();
    for snap in snaps.iter().rev() {
        let verb = config.verb_key(&snap.extension);
        let command_key = config.command_key(&snap.extension);
        let mut ok = true;
        for (i, name) in VALUE_NAMES.iter().enumerate() {
            let key = if i == 3 { &command_key } else { &verb };
            let result = match &snap.before[i] {
                Some(value) => store.set(key, name, value),
                None => store.delete_value(key, name),
            };
            if result.is_err() {
                ok = false;
            }
        }
        for key in [&command_key, &verb] {
            let _ = store.delete_key_if_empty(key);
        }
        if !ok {
            failed.push(snap.extension.clone());
        }
    }
    if failed.is_empty() {
        ShellError::RolledBack { source: source.to_string() }
    } else {
        ShellError::RollbackFailed { source: source.to_string(), extensions: failed }
    }
}

fn foreign_extensions(snaps: &[(ExtensionStatus, ExtSnapshot)]) -> Vec<String> {
    snaps.iter().filter(|(s, _)| s.state == ExtensionState::Foreign).map(|(s, _)| s.extension.clone()).collect()
}

/// Записать желаемые значения, не трогая уже совпадающие; при сбое — откат всего снимка.
fn apply_desired(
    store: &mut dyn RegistryStore,
    config: &RegisterConfig,
    snaps: &[(ExtensionStatus, ExtSnapshot)],
) -> Result<OperationReport, ShellError> {
    let desired = config.desired_values()?;
    let mut report = OperationReport { action: ExplorerAction::Install, ..Default::default() };
    let snap_refs: Vec<ExtSnapshot> = snaps.iter().map(|(_, s)| s.clone()).collect();
    for snap in &snap_refs {
        let verb = config.verb_key(&snap.extension);
        let command_key = config.command_key(&snap.extension);
        let mut changed = false;
        for (i, name) in VALUE_NAMES.iter().enumerate() {
            if snap.before[i].as_deref() == Some(desired[i].as_str()) {
                continue;
            }
            let key = if i == 3 { &command_key } else { &verb };
            if let Err(e) = store.set(key, name, &desired[i]) {
                return Err(rollback(store, config, &snap_refs, e));
            }
            changed = true;
        }
        if changed {
            report.changed.push(snap.extension.clone());
        } else {
            report.unchanged.push(snap.extension.clone());
        }
    }
    Ok(report)
}

/// Включить команду. Идемпотентно: повторный вызов ничего не меняет.
/// Устаревший свой глагол (после переноса программы) обновляется так же,
/// как действие обновления; чужой глагол прерывает всю операцию без записей.
pub fn install(store: &mut dyn RegistryStore, config: &RegisterConfig) -> Result<OperationReport, ShellError> {
    let snaps = snapshot(store, config)?;
    let foreign = foreign_extensions(&snaps);
    if !foreign.is_empty() {
        return Err(ShellError::ForeignConflict { extensions: foreign });
    }
    let mut report = apply_desired(store, config, &snaps)?;
    report.action = ExplorerAction::Install;
    Ok(report)
}

/// Обновить свою команду на текущую копию программы. Если своей команды нет —
/// [`ShellError::NotInstalled`]; если хоть одно расширение чужое — конфликт
/// без единой записи.
pub fn update(store: &mut dyn RegistryStore, config: &RegisterConfig) -> Result<OperationReport, ShellError> {
    let snaps = snapshot(store, config)?;
    if snaps.iter().all(|(s, _)| s.state == ExtensionState::Absent) {
        return Err(ShellError::NotInstalled);
    }
    let foreign = foreign_extensions(&snaps);
    if !foreign.is_empty() {
        return Err(ShellError::ForeignConflict { extensions: foreign });
    }
    let mut report = apply_desired(store, config, &snaps)?;
    report.action = ExplorerAction::Update;
    Ok(report)
}

/// Отключить свою команду: удаляет только значения, принадлежащие нам
/// (включая установку из старой копии — путь к исполняемому файлу не нужен),
/// затем пустые созданные нами ключи глагола и `shell`. Чужие расширения и
/// чужие глаголы не трогаются и перечислены в `skipped_foreign`.
/// Повторное отключение успешно и ничего не меняет.
pub fn remove(store: &mut dyn RegistryStore, config: &RegisterConfig) -> Result<OperationReport, ShellError> {
    let snaps = snapshot(store, config)?;
    let snap_refs: Vec<ExtSnapshot> = snaps.iter().map(|(_, s)| s.clone()).collect();
    let mut report = OperationReport { action: ExplorerAction::Remove, ..Default::default() };
    for snap in &snap_refs {
        match &snap.state {
            ExtensionState::Absent => report.unchanged.push(snap.extension.clone()),
            ExtensionState::Foreign => report.skipped_foreign.push(snap.extension.clone()),
            ExtensionState::Ours { .. } => {
                let verb = config.verb_key(&snap.extension);
                let command_key = config.command_key(&snap.extension);
                // Сначала значения подкоманды, затем глагола; ключи — после,
                // и только пустые, что защищает родительские ключи чужих глаголов.
                let order: [(usize, &str, &str); 4] = [
                    (3, &command_key, VALUE_NAMES[3]),
                    (1, &verb, VALUE_NAMES[1]),
                    (2, &verb, VALUE_NAMES[2]),
                    (0, &verb, VALUE_NAMES[0]),
                ];
                for (i, key, name) in order {
                    if snap.before[i].is_none() {
                        continue;
                    }
                    if let Err(e) = store.delete_value(key, name) {
                        return Err(rollback(store, config, &snap_refs, e));
                    }
                }
                let shell_key = format!(r"{}\{}\shell", config.classes_root, snap.extension);
                let ext_key = format!(r"{}\{}", config.classes_root, snap.extension);
                for key in [&command_key, &verb, &shell_key, &ext_key] {
                    if let Err(e) = store.delete_key_if_empty(key) {
                        return Err(rollback(store, config, &snap_refs, e));
                    }
                }
                report.changed.push(snap.extension.clone());
            }
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// Показ файла в Проводнике и уведомление оболочки
// ---------------------------------------------------------------------------

/// Аргументы `explorer.exe` для выделения файла: `/select,<путь>` одним
/// аргументом параметра и путь отдельным аргументом — кавычки и пробелы
/// обрабатывает `Command`, символы пути командами не становятся.
pub fn build_reveal_args(path: &Path) -> Vec<OsString> {
    vec![OsString::from("/select,"), path.as_os_str().to_os_string()]
}

/// Выделить исходный файл в Проводнике. Исчезнувший файл — ошибка с сохранением
/// состояния вызывающей стороны: вызывающий показывает причину и повторяет позже.
pub fn reveal_in_explorer(path: &Path) -> Result<(), ShellError> {
    #[cfg(windows)]
    {
        if !path.is_file() {
            return Err(ShellError::Registry("исходный файл не найден; показать в Проводнике нечего".to_string()));
        }
        Command::new("explorer.exe")
            .args(build_reveal_args(path))
            .spawn()
            .map(|_| ())
            .map_err(|e| ShellError::Registry(e.to_string()))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(ShellError::Registry("показ в Проводнике доступен только в Windows".to_string()))
    }
}

/// Уведомить оболочку об изменении ассоциаций (`SHChangeNotify` с
/// `SHCNE_ASSOCCHANGED`), чтобы новое меню появилось без перезапуска Проводника.
/// Вызывать после успешных установки/обновления/удаления на живом хранилище.
#[cfg(windows)]
pub fn notify_shell_association_changed() {
    const SHCNE_ASSOCCHANGED: u32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;
    unsafe extern "system" {
        fn SHChangeNotify(event_id: u32, flags: u32, item1: *const core::ffi::c_void, item2: *const core::ffi::c_void);
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, core::ptr::null(), core::ptr::null()) }
}

// ---------------------------------------------------------------------------
// Тесты. Только MemoryStore и чистые функции: живой reg.exe не запускается,
// рабочая регистрация не затрагивается ни при каких условиях.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    fn fake_exe() -> PathBuf {
        // Windows-стиль пути; на Windows is_absolute() истинен.
        PathBuf::from(r"C:\Apps\Faska\faska.exe")
    }

    fn config() -> RegisterConfig {
        RegisterConfig::new(fake_exe()).unwrap()
    }

    // --- разбор аргументов (6.1) ---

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

    #[test]
    fn open_command_quoting_rules() {
        let cmd = build_open_command(Path::new(r"C:\Каталог & файлы\faska.exe")).unwrap();
        assert_eq!(cmd, r#""C:\Каталог & файлы\faska.exe" --open "%1""#);
        assert_eq!(parse_our_command(&cmd).unwrap(), r"C:\Каталог & файлы\faska.exe");
        // Чужой шаблон не признаётся своим.
        assert_eq!(parse_our_command(r#""C:\x\other.exe" --open "%1""#).unwrap(), r"C:\x\other.exe");
        assert_eq!(parse_our_command(r#""C:\x\f.exe" --open %1"#), None);
        assert_eq!(parse_our_command("C:\\x\\faska.exe --open \"%1\""), None);
        // Кавычка внутри пути и относительный путь запрещены.
        assert!(build_open_command(Path::new("C:\\bad\"name\\faska.exe")).is_err());
        assert!(build_open_command(Path::new("relative\\faska.exe")).is_err());
        assert!(build_open_command(Path::new("")).is_err());
    }

    #[test]
    fn reg_query_output_parsing() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Classes\\SystemFileAssociations\\.glb\\shell\\AgitAngst.Faska.View\r\n    (Default)    REG_SZ    Открыть в Faska\r\n    MultiSelectModel    REG_SZ    Single\r\n    NeverDefault    REG_SZ\r\n";
        assert_eq!(parse_reg_query_value(out, "(Default)").as_deref(), Some("Открыть в Faska"));
        assert_eq!(parse_reg_query_value(out, "MultiSelectModel").as_deref(), Some("Single"));
        assert_eq!(parse_reg_query_value(out, "NeverDefault").as_deref(), Some(""));
        assert_eq!(parse_reg_query_value(out, "Missing"), None);
    }

    #[test]
    fn reveal_args_keep_path_as_one_argument() {
        let a = build_reveal_args(Path::new(r"C:\Каталог & файлы\Колесо & ось 01.glb"));
        assert_eq!(a[0], OsString::from("/select,"));
        assert_eq!(a[1], OsString::from(r"C:\Каталог & файлы\Колесо & ось 01.glb"));
    }

    // --- операции на тестовом хранилище (6.2) ---

    fn statuses(store: &MemoryStore, cfg: &RegisterConfig) -> Vec<ExtensionStatus> {
        status(store, cfg).unwrap()
    }

    #[test]
    fn install_is_idempotent_and_complete() {
        let cfg = config();
        let mut store = MemoryStore::new();
        let before = store.snapshot_lines();
        let report = install(&mut store, &cfg).unwrap();
        assert_eq!(report.changed.len(), DEFAULT_EXTENSIONS.len());
        assert_ne!(store.snapshot_lines(), before);
        let snap = store.snapshot_lines().join("\n");
        assert!(snap.contains("multiselectmodel | Single"));
        assert!(snap.contains(r#"--open "%1""#));
        assert!(snap.contains(&cfg.classes_root.to_ascii_lowercase()));

        let again = install(&mut store, &cfg).unwrap();
        assert!(again.changed.is_empty());
        assert_eq!(again.unchanged.len(), DEFAULT_EXTENSIONS.len());
        assert_eq!(overall(&statuses(&store, &cfg), &cfg.exe_path), OverallState::Installed);
        // Обновление на ту же копию — тоже без изменений.
        assert!(update(&mut store, &cfg).unwrap().changed.is_empty());
    }

    #[test]
    fn move_then_update_then_remove_without_exe() {
        let cfg = config();
        let mut store = MemoryStore::new();
        install(&mut store, &cfg).unwrap();

        // Программа переехала в другую папку.
        let moved = RegisterConfig::new(PathBuf::from(r"D:\NewPlace\faska.exe")).unwrap();
        assert_eq!(overall(&statuses(&store, &moved), &moved.exe_path), OverallState::Outdated);
        let report = update(&mut store, &moved).unwrap();
        assert_eq!(report.changed.len(), DEFAULT_EXTENSIONS.len());
        assert_eq!(overall(&statuses(&store, &moved), &moved.exe_path), OverallState::Installed);
        assert!(store.snapshot_lines().join("\n").contains(r"D:\NewPlace\faska.exe"));

        // Удаление доступно из любой копии и даже при отсутствующем файле программы.
        let ghost = RegisterConfig::new(PathBuf::from(r"C:\Gone\faska.exe")).unwrap();
        let report = remove(&mut store, &ghost).unwrap();
        assert_eq!(report.changed.len(), DEFAULT_EXTENSIONS.len());
        assert!(store.snapshot_lines().is_empty());
        for ext in &ghost.extensions {
            assert!(!store.has_key(&ghost.verb_key(ext)));
            assert!(!store.has_key(&ghost.command_key(ext)));
        }
        // Повторное отключение безопасно.
        assert!(remove(&mut store, &ghost).unwrap().changed.is_empty());
    }

    #[test]
    fn foreign_verb_blocks_install_without_any_write() {
        let cfg = config();
        let mut store = MemoryStore::new();
        // Одноимённый глагол чужой программы под .glb, под .obj — частично свой.
        store.set(&cfg.verb_key(".glb"), "", "Чужая программа").unwrap();
        store.set(&cfg.command_key(".glb"), "", r#""C:\Other\other.exe" --open "%V""#).unwrap();
        store.set(&cfg.command_key(".obj"), "", r#""C:\Apps\Faska\faska.exe" --open "%1""#).unwrap();
        store.set(&cfg.verb_key(".obj"), "MultiSelectModel", "Many").unwrap();
        let before = store.snapshot_lines();

        assert_eq!(
            install(&mut store, &cfg),
            Err(ShellError::ForeignConflict { extensions: vec![".glb".into(), ".obj".into()] })
        );
        assert_eq!(store.snapshot_lines(), before);

        // Удаление: чужие остаются и перечислены; своих здесь нет (.obj с чужим
        // MultiSelectModel тоже не признана своей), остальные отсутствуют.
        let report = remove(&mut store, &cfg).unwrap();
        assert_eq!(report.skipped_foreign, [".glb", ".obj"]);
        assert!(report.changed.is_empty());
        assert!(store.snapshot_lines().join("\n").contains("Чужая программа"));
    }

    #[test]
    fn foreign_neighbouring_verbs_are_preserved_on_remove() {
        let cfg = config();
        let mut store = MemoryStore::new();
        install(&mut store, &cfg).unwrap();
        // Соседний чужой глагол и значение самого расширения.
        let other = format!(r"{}\.glb\shell\Other.View\command", cfg.classes_root);
        store.set(&other, "", r#""C:\Other\other.exe" "%1""#).unwrap();
        store.set(&format!(r"{}\.glb", cfg.classes_root), "", "OtherApp.glb").unwrap();

        remove(&mut store, &cfg).unwrap();
        assert_eq!(store.get(&other, "").unwrap().as_deref(), Some(r#""C:\Other\other.exe" "%1""#));
        assert!(!store.has_key(&cfg.verb_key(".glb")));
        assert!(store.has_key(&format!(r"{}\.glb\shell", cfg.classes_root)));
    }

    #[test]
    fn drifted_own_entry_is_partial_and_update_repairs_it() {
        let cfg = config();
        let mut store = MemoryStore::new();
        install(&mut store, &cfg).unwrap();
        // Внешнее изменение содержимого своей записи.
        store.set(&cfg.verb_key(".stl"), "MultiSelectModel", "Player").unwrap();
        let st = statuses(&store, &cfg);
        assert_eq!(st.iter().filter(|s| s.state == ExtensionState::Foreign).count(), 1);
        assert_eq!(overall(&st, &cfg.exe_path), OverallState::Conflict);
        // Чужая на вид запись не перезаписывается молча: нужен разбор владельцем.
        assert!(matches!(update(&mut store, &cfg), Err(ShellError::ForeignConflict { .. })));
    }

    #[test]
    fn update_on_absent_is_not_installed() {
        let cfg = config();
        let mut store = MemoryStore::new();
        assert_eq!(update(&mut store, &cfg), Err(ShellError::NotInstalled));
    }

    /// Обёртка с отказом на N-й мутации — проверка отката на каждом этапе.
    struct FailStore {
        inner: MemoryStore,
        at: usize,
        calls: usize,
    }

    impl RegistryStore for FailStore {
        fn get(&self, key: &str, name: &str) -> Result<Option<String>, ShellError> {
            self.inner.get(key, name)
        }
        fn set(&mut self, key: &str, name: &str, value: &str) -> Result<(), ShellError> {
            self.calls += 1;
            if self.calls == self.at {
                return Err(ShellError::Registry("injected".into()));
            }
            self.inner.set(key, name, value)
        }
        fn delete_value(&mut self, key: &str, name: &str) -> Result<(), ShellError> {
            self.calls += 1;
            if self.calls == self.at {
                return Err(ShellError::Registry("injected".into()));
            }
            self.inner.delete_value(key, name)
        }
        fn delete_key_if_empty(&mut self, key: &str) -> Result<(), ShellError> {
            self.inner.delete_key_if_empty(key)
        }
        fn is_key_empty(&self, key: &str) -> Result<bool, ShellError> {
            self.inner.is_key_empty(key)
        }
    }

    #[test]
    fn failure_at_any_install_stage_rolls_back_to_snapshot() {
        let cfg = config();
        // Всего мутаций установки: 6 расширений x 4 значения.
        for at in 1..=(DEFAULT_EXTENSIONS.len() * 4) {
            let mut store = FailStore { inner: MemoryStore::new(), at, calls: 0 };
            let before = store.inner.snapshot_lines();
            let err = install(&mut store, &cfg).unwrap_err();
            assert!(matches!(err, ShellError::RolledBack { .. }), "at={at}: {err:?}");
            assert_eq!(store.inner.snapshot_lines(), before, "at={at}");
            assert!(!store.inner.has_key(&cfg.verb_key(".glb")), "at={at}");
        }
    }

    #[test]
    fn failure_during_remove_rolls_back_to_snapshot() {
        let cfg = config();
        let mut seeded = MemoryStore::new();
        install(&mut seeded, &cfg).unwrap();
        let before = seeded.snapshot_lines();
        // Отказ на второй мутации удаления первого расширения.
        let mut store = FailStore { inner: seeded, at: 2, calls: 0 };
        let err = remove(&mut store, &cfg).unwrap_err();
        assert!(matches!(err, ShellError::RolledBack { .. }), "{err:?}");
        assert_eq!(store.inner.snapshot_lines(), before);
    }

    #[test]
    fn failure_during_update_restores_previous_exe() {
        let cfg = config();
        let mut seeded = MemoryStore::new();
        install(&mut seeded, &cfg).unwrap();
        let before = seeded.snapshot_lines();
        let moved = RegisterConfig::new(PathBuf::from(r"D:\NewPlace\faska.exe")).unwrap();
        let mut store = FailStore { inner: seeded, at: 3, calls: 0 };
        let err = update(&mut store, &moved).unwrap_err();
        assert!(matches!(err, ShellError::RolledBack { .. }), "{err:?}");
        assert_eq!(store.inner.snapshot_lines(), before);
    }
}
