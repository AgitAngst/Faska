//! В реестре меняются только значения одной команды. Перед изменением проверяем
//! все расширения, а перед откатом — что значение всё ещё записано нами.

use super::*;

pub const CLASSES_ROOT: &str = r"Software\Classes\SystemFileAssociations";
pub const RU_LABEL: &str = "Открыть в Faska";
pub const EN_LABEL: &str = "Open in Faska";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellError {
    InvalidExtension(String),
    InvalidExePath,
    Readers,
    Conflict(Vec<&'static str>),
    NotInstalled,
    Moved,
    Registry(u32),
    Changed,
    RollbackFailed,
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExtension(ext) => write!(f, "Invalid extension: {ext}"),
            Self::InvalidExePath => f.write_str("Unsupported Faska executable path"),
            Self::Readers => f.write_str("No compatible F3D readers; check your F3D installation"),
            Self::Conflict(ext) => write!(f, "Foreign or modified Explorer command: {}", ext.join(", ")),
            Self::NotInstalled => f.write_str("Explorer command is not installed"),
            Self::Moved => f.write_str("Another location is registered; use --update-explorer"),
            Self::Registry(code) => write!(f, "Registry operation failed (Windows error {code})"),
            Self::Changed => f.write_str("Registry values changed during the operation"),
            Self::RollbackFailed => f.write_str("Could not restore all changes; check the current registration"),
        }
    }
}

impl std::error::Error for ShellError {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExplorerState {
    pub installed: Vec<&'static str>,
    pub conflicts: Vec<&'static str>,
    pub moved: bool,
}

/// Доступные форматы из закрытого списка. Расширения читателя никогда
/// непосредственно не образуют путь ключа реестра.
pub fn supported_extensions<'a>(readers: impl IntoIterator<Item = &'a str>) -> Vec<&'static str> {
    let mut available = [false; DEFAULT_EXTENSIONS.len()];
    for ext in readers {
        let ext = ext.strip_prefix('.').unwrap_or(ext);
        for (index, allowed) in DEFAULT_EXTENSIONS.iter().enumerate() {
            available[index] |= allowed[1..].eq_ignore_ascii_case(ext);
        }
    }
    DEFAULT_EXTENSIONS.into_iter().zip(available).filter_map(|(e, yes)| yes.then_some(e)).collect()
}

/// Не допускаем подстановки оболочки (включая `%1`) в имени программы.
pub fn build_open_command(path: &Path) -> Result<String, ShellError> {
    let exe = path.to_str().filter(|_| crate::resources::local_path(path)).ok_or(ShellError::InvalidExePath)?;
    if exe.contains(['"', '\n', '\r', '%', '\0']) || !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return Err(ShellError::InvalidExePath);
    }
    Ok(format!(r#""{exe}" --open "%1""#))
}

#[cfg(any(windows, test))]
pub(super) mod store {
    use super::*;
    use ExplorerAction::{Install, Remove, Update};

    pub type Result<T> = std::result::Result<T, ShellError>;
    const OWNER: &str = "AgitAngst.Faska.View/1";
    const NAMES: [&str; 6] = ["Faska.Owner", "MultiSelectModel", "NeverDefault", "", "Faska.Install", ""];
    const COMMAND: usize = 5;
    const RECEIPT: usize = 4;
    const ROOT: u8 = 1;
    const EXTENSION: u8 = 2;
    const SHELL: u8 = 4;

    /// Состояние ключа: число значений и число непосредственных подключей.
    /// Для чужого типа и некорректной строки `get` возвращает `Changed`.
    pub trait Registry {
        fn shape(&self, key: &str) -> Result<Option<(u32, u32)>>;
        fn get(&self, key: &str, name: &str) -> Result<Option<String>>;
        fn create_new(&mut self, key: &str) -> Result<()>;
        fn delete_empty(&mut self, key: &str) -> Result<()>;
        fn set(&mut self, key: &str, name: &str, value: Option<&str>) -> Result<()>;
    }

    struct Paths {
        ext: String,
        shell: String,
        verb: String,
        command: String,
    }

    impl Paths {
        fn new(ext: &str) -> Self {
            let ext = format!(r"{CLASSES_ROOT}\{ext}");
            let shell = format!(r"{ext}\shell");
            let verb = format!(r"{shell}\{VERB_NAME}");
            let command = format!(r"{verb}\command");
            Self { ext, shell, verb, command }
        }

        fn key(&self, index: usize) -> &str {
            if index == COMMAND { &self.command } else { &self.verb }
        }
    }

    #[derive(Debug, PartialEq)]
    struct Entry {
        exe: String,
        created: u8,
        values: [String; NAMES.len()],
    }

    impl Entry {
        fn new(ext: &str, path: &Path, label: &str, created: u8) -> Result<Self> {
            let command = build_open_command(path)?;
            let exe = path.to_str().ok_or(ShellError::InvalidExePath)?.to_owned();
            let receipt =
                serde_json::to_string(&(ext, &exe, label, created)).map_err(|_| ShellError::InvalidExePath)?;
            let values = [OWNER.into(), "Single".into(), String::new(), label.to_owned(), receipt, command];
            Ok(Self { exe, created, values })
        }

        fn read(reg: &dyn Registry, ext: &str) -> Result<Option<Self>> {
            let paths = Paths::new(ext);
            let Some(shape) = reg.shape(&paths.verb)? else { return Ok(None) };
            if shape != (5, 1) || reg.shape(&paths.command)? != Some((1, 0)) {
                return Err(ShellError::Changed);
            }
            let data = reg.get(&paths.verb, NAMES[RECEIPT])?.ok_or(ShellError::Changed)?;
            let (kind, exe, label, created): (String, String, String, u8) =
                serde_json::from_str(&data).map_err(|_| ShellError::Changed)?;
            if kind != ext || !matches!(label.as_str(), EN_LABEL | RU_LABEL) || created > 7 {
                return Err(ShellError::Changed);
            }
            let entry = Self::new(ext, Path::new(&exe), &label, created).map_err(|_| ShellError::Changed)?;
            for (i, name) in NAMES.iter().enumerate() {
                if reg.get(paths.key(i), name)?.as_ref() != Some(&entry.values[i]) {
                    return Err(ShellError::Changed);
                }
            }
            Ok(Some(entry))
        }
    }

    #[derive(Debug)]
    enum Change {
        Create(String),
        Delete(String),
        Value { key: String, name: &'static str, before: Option<String>, after: Option<String> },
    }

    impl Change {
        /// Каждый подтверждённый шаг возвращает свою обратную операцию.
        fn apply(self, reg: &mut dyn Registry) -> Result<Self> {
            match self {
                Self::Create(key) => {
                    reg.create_new(&key)?;
                    Ok(Self::Delete(key))
                }
                Self::Delete(key) => {
                    if reg.shape(&key)? != Some((0, 0)) {
                        return Err(ShellError::Changed);
                    }
                    reg.delete_empty(&key)?;
                    Ok(Self::Create(key))
                }
                Self::Value { key, name, before, after } => {
                    if reg.get(&key, name)? != before {
                        return Err(ShellError::Changed);
                    }
                    reg.set(&key, name, after.as_deref())?;
                    Ok(Self::Value { key, name, before: after, after: before })
                }
            }
        }
    }

    struct Editor<'a> {
        reg: &'a mut dyn Registry,
        undo: Vec<Change>,
    }

    impl Editor<'_> {
        fn apply(&mut self, change: Change) -> Result<()> {
            self.undo.push(change.apply(self.reg)?);
            Ok(())
        }

        fn make(&mut self, key: &str, flag: u8) -> Result<u8> {
            if self.reg.shape(key)?.is_some() {
                return Ok(0);
            }
            self.apply(Change::Create(key.into()))?;
            Ok(flag)
        }

        fn prune(&mut self, key: &str, owned: bool) -> Result<()> {
            if owned && self.reg.shape(key)? == Some((0, 0)) {
                self.apply(Change::Delete(key.into()))?;
            }
            Ok(())
        }

        fn change_entry(
            &mut self,
            ext: &str,
            old: Option<&Entry>,
            new: Option<(&Path, &str)>,
            root: &mut bool,
        ) -> Result<()> {
            let paths = Paths::new(ext);
            let mut created = if let Some(entry) = old {
                entry.created
            } else {
                let mut flags = self.make(CLASSES_ROOT, ROOT)?;
                flags |= self.make(&paths.ext, EXTENSION)?;
                flags |= self.make(&paths.shell, SHELL)?;
                self.apply(Change::Create(paths.verb.clone()))?;
                self.apply(Change::Create(paths.command.clone()))?;
                flags
            };
            // Если исчез первый из читателей, передаём владение общим
            // родителем одной из остающихся команд.
            if new.is_some() && *root {
                created |= ROOT;
                *root = false;
            }
            let next = new.map(|(path, label)| Entry::new(ext, path, label, created)).transpose()?;
            // При отключении команда исчезает первой, при включении появляется последней.
            for n in 0..NAMES.len() {
                let i = if next.is_some() { n } else { COMMAND - n };
                let before = old.map(|e| e.values[i].clone());
                let after = next.as_ref().map(|e| e.values[i].clone());
                if before != after {
                    self.apply(Change::Value { key: paths.key(i).into(), name: NAMES[i], before, after })?;
                }
            }
            if next.is_none() {
                self.apply(Change::Delete(paths.command))?;
                self.apply(Change::Delete(paths.verb))?;
                self.prune(&paths.shell, created & SHELL != 0)?;
                self.prune(&paths.ext, created & EXTENSION != 0)?;
                *root |= created & ROOT != 0;
            }
            if Entry::read(self.reg, ext)? != next {
                return Err(ShellError::Changed);
            }
            Ok(())
        }
    }

    pub fn run(
        reg: &mut dyn Registry,
        path: &Path,
        label: &str,
        enabled: &[&str],
        action: Option<ExplorerAction>,
    ) -> Result<ExplorerState> {
        let mut state = ExplorerState::default();
        let mut entries = Vec::new();
        for ext in DEFAULT_EXTENSIONS {
            match Entry::read(reg, ext) {
                Ok(entry) => {
                    if let Some(own) = &entry {
                        state.moved |= Path::new(&own.exe) != path;
                        state.installed.push(ext);
                    }
                    entries.push((ext, entry));
                }
                Err(ShellError::Changed) => state.conflicts.push(ext),
                Err(e) => return Err(e),
            }
        }
        let Some(action) = action else { return Ok(state) };
        if action != Remove {
            if !state.conflicts.is_empty() {
                return Err(ShellError::Conflict(state.conflicts));
            }
            if enabled.is_empty() {
                return Err(ShellError::Readers);
            }
            if action == Install && state.moved {
                return Err(ShellError::Moved);
            }
            if action == Update && state.installed.is_empty() {
                return Err(ShellError::NotInstalled);
            }
            build_open_command(path)?;
        }
        let mut editor = Editor { reg, undo: Vec::new() };
        let mut root = false;
        let result = (|| {
            // Сначала удалить устаревшие регистрации, чтобы при обновлении
            // сохранилось право убрать созданный нами пустой корень.
            entries.sort_by_key(|(ext, _)| action != Remove && enabled.contains(ext));
            for (ext, old) in entries {
                let new = (action != Remove && enabled.contains(&ext)).then_some((path, label));
                if new.is_none() && old.is_none() {
                    continue;
                }
                if Entry::read(editor.reg, ext)? != old {
                    return Err(ShellError::Changed);
                }
                editor.change_entry(ext, old.as_ref(), new, &mut root)?;
            }
            editor.prune(CLASSES_ROOT, root)?;
            run(editor.reg, path, label, enabled, None)
        })();
        if result.is_err() {
            let mut restored = true;
            for change in editor.undo.into_iter().rev() {
                restored &= change.apply(editor.reg).is_ok();
            }
            if !restored {
                return Err(ShellError::RollbackFailed);
            }
        }
        result
    }
}
