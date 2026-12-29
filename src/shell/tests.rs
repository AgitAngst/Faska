//! Одни сценарии для модели реестра и настоящего отдельного улья Windows.
//! Здесь нет доступа к действующим ассоциациям пользователя.

use super::registration::store::{Registry, Result, run};
use super::*;
use ExplorerAction::{Install, Remove, Update};
use std::collections::BTreeMap;

#[derive(Clone, Default, Debug, PartialEq)]
struct MemoryStore(BTreeMap<String, BTreeMap<String, String>>);

impl Registry for MemoryStore {
    fn shape(&self, key: &str) -> Result<Option<(u32, u32)>> {
        let prefix = format!(r"{key}\");
        let n = self.0.keys().filter(|k| k.strip_prefix(&prefix).is_some_and(|p| !p.contains('\\'))).count();
        Ok(self.0.get(key).map(|values| (values.len() as u32, n as u32)))
    }
    fn get(&self, key: &str, name: &str) -> Result<Option<String>> {
        Ok(self.0.get(key).and_then(|values| values.get(name)).cloned())
    }
    fn create_new(&mut self, key: &str) -> Result<()> {
        if self.0.contains_key(key) {
            return Err(ShellError::Changed);
        }
        self.0.insert(key.to_string(), BTreeMap::new());
        Ok(())
    }
    fn delete_empty(&mut self, key: &str) -> Result<()> {
        assert_eq!(self.shape(key)?, Some((0, 0)));
        self.0.remove(key);
        Ok(())
    }
    fn set(&mut self, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        let values = self.0.get_mut(key).ok_or(ShellError::Changed)?;
        if let Some(value) = value {
            values.insert(name.to_owned(), value.to_owned());
        } else {
            assert!(values.remove(name).is_some());
        }
        Ok(())
    }
}

struct FailStore<'a> {
    inner: &'a mut dyn Registry,
    at: usize,
    steps: usize,
}

impl FailStore<'_> {
    fn step(&mut self) -> Result<()> {
        self.steps += 1;
        if self.steps == self.at { Err(ShellError::Registry(5)) } else { Ok(()) }
    }
}

impl Registry for FailStore<'_> {
    fn shape(&self, key: &str) -> Result<Option<(u32, u32)>> {
        self.inner.shape(key)
    }
    fn get(&self, key: &str, name: &str) -> Result<Option<String>> {
        self.inner.get(key, name)
    }
    fn create_new(&mut self, key: &str) -> Result<()> {
        self.step()?;
        self.inner.create_new(key)
    }
    fn delete_empty(&mut self, key: &str) -> Result<()> {
        self.step()?;
        self.inner.delete_empty(key)
    }
    fn set(&mut self, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        self.step()?;
        self.inner.set(key, name, value)
    }
}

fn exe(dir: &str) -> PathBuf {
    if cfg!(windows) { PathBuf::from(r"C:\Demo") } else { PathBuf::from("/demo") }.join(dir).join("faska.exe")
}

fn verb(ext: &str) -> String {
    format!(r"{CLASSES_ROOT}\{ext}\shell\{VERB_NAME}")
}

#[test]
fn quoted_command_and_reader_intersection() {
    let path = exe("Программы & Tools");
    assert_eq!(build_open_command(&path).unwrap(), format!("\"{}\" --open \"%1\"", path.display()));
    for p in [exe("bad\"dir"), exe("x%1"), exe("a\nb"), "faska.exe".into(), "relative/file.exe".into()] {
        assert!(build_open_command(&p).is_err());
    }
    let supported = supported_extensions(["GLB", ".Obj", "stl", "GlB", "svg", "png", "..ply", r".obj\shell", "FBX"]);
    assert_eq!(supported, [".glb", ".obj", ".stl", ".fbx"]);
    let mut memory = MemoryStore::default();
    assert_eq!(run(&mut memory, &path, EN_LABEL, &[], Some(Install)), Err(ShellError::Readers));
    assert_eq!(run(&mut memory, &path, EN_LABEL, &supported, Some(Install)).unwrap().installed, supported);
    assert_eq!(memory.shape(&format!(r"{CLASSES_ROOT}\.png")).unwrap(), None);
    assert_eq!(memory.shape(&format!(r"{CLASSES_ROOT}\.ply")).unwrap(), None);
    let reduced = [".glb", ".ply"];
    assert_eq!(run(&mut memory, &path, EN_LABEL, &reduced, Some(Update)).unwrap().installed, reduced);
    run(&mut memory, &path, EN_LABEL, &[], Some(Remove)).unwrap();
    assert_eq!(memory, MemoryStore::default());
}

fn snapshot(reg: &dyn Registry) -> Vec<String> {
    let mut result = Vec::new();
    let mut keys = vec![CLASSES_ROOT.to_owned(), format!(r"{CLASSES_ROOT}\.glb\shell\Demo.Other")];
    for ext in DEFAULT_EXTENSIONS {
        keys.extend([
            format!(r"{CLASSES_ROOT}\{ext}"),
            format!(r"{CLASSES_ROOT}\{ext}\shell"),
            verb(ext),
            format!(r"{}\command", verb(ext)),
        ]);
    }
    for key in keys {
        if let Some(shape) = reg.shape(&key).unwrap() {
            result.push(format!("{key} {shape:?}"));
            for name in ["", "Faska.Owner", "Faska.Install", "MultiSelectModel", "NeverDefault", "Other"] {
                if let Some(value) = reg.get(&key, name).unwrap() {
                    result.push(format!("{name}={value}"));
                }
            }
        }
    }
    result
}

fn lifecycle(reg: &mut dyn Registry) {
    let first = exe("Просмотр & 01");
    let second = exe("Новая папка");
    let ext = format!(r"{CLASSES_ROOT}\.glb");
    let shell = format!(r"{ext}\shell");
    let other = format!(r"{shell}\Demo.Other");
    for key in [CLASSES_ROOT, &ext, &shell, &other, &format!(r"{CLASSES_ROOT}\.ply")] {
        reg.create_new(key).unwrap();
    }
    reg.set(&ext, "", Some("Demo.Editor")).unwrap();
    reg.set(&other, "", Some("Открыть в редакторе")).unwrap();
    let initial = snapshot(reg);
    assert_eq!(run(reg, &first, RU_LABEL, &DEFAULT_EXTENSIONS, Some(Update)), Err(ShellError::NotInstalled));
    for (action, exe, label) in [(Install, &first, RU_LABEL), (Update, &second, EN_LABEL), (Remove, &second, EN_LABEL)]
    {
        let supported = if action == Remove { &[][..] } else { &DEFAULT_EXTENSIONS[..] };
        let before = snapshot(reg);
        if action == Update {
            let status = run(reg, exe, label, supported, None).unwrap();
            assert!(status.moved);
            assert_eq!(run(reg, exe, label, supported, Some(Install)), Err(ShellError::Moved));
        }
        // Отказ перед каждой отдельной записью, созданием и удалением ключа.
        for at in 1..=100 {
            let mut store = FailStore { inner: reg, at, steps: 0 };
            let outcome = run(&mut store, exe, label, supported, Some(action));
            if store.steps < at {
                let status = outcome.unwrap();
                assert_eq!(status.installed, supported);
                assert!(!status.moved && status.conflicts.is_empty());
                assert!(at > 6);
                break;
            }
            assert_eq!(outcome, Err(ShellError::Registry(5)), "{action:?}, step {at}");
            assert_eq!(snapshot(reg), before, "{action:?}, step {at}");
        }
        let after = snapshot(reg);
        let mut deny = FailStore { inner: reg, at: 1, steps: 0 };
        run(&mut deny, exe, label, supported, Some(action)).unwrap();
        assert_eq!(deny.steps, 0);
        assert_eq!(snapshot(reg), after);
        if action != Remove {
            let key = verb(".glb");
            assert_eq!(reg.get(&key, "").unwrap().as_deref(), Some(label));
            assert_eq!(reg.get(&key, "NeverDefault").unwrap(), Some(String::new()));
            assert_eq!(reg.get(&key, "MultiSelectModel").unwrap().as_deref(), Some("Single"));
            assert_eq!(reg.get(&format!(r"{key}\command"), "").unwrap(), Some(build_open_command(exe).unwrap()));
        }
    }
    assert_eq!(snapshot(reg), initial);

    let key = verb(".obj");
    let command = format!(r"{key}\command");
    for (path, name, value) in [
        (&key, "", Some("Other")),
        (&key, "MultiSelectModel", Some("Player")),
        (&key, "NeverDefault", None),
        (&key, "Faska.Owner", Some("Demo")),
        (&key, "Faska.Install", Some("[]")),
        (&key, "Other", Some("external")),
        (&command, "", Some(build_open_command(&second).unwrap().as_str())),
    ] {
        run(reg, &first, RU_LABEL, &DEFAULT_EXTENSIONS, Some(Install)).unwrap();
        let old = reg.get(path, name).unwrap();
        reg.set(path, name, value).unwrap();
        let changed = snapshot(reg);
        for action in [Install, Update] {
            assert_eq!(
                run(reg, &second, EN_LABEL, &DEFAULT_EXTENSIONS, Some(action)),
                Err(ShellError::Conflict(vec![".obj"]))
            );
            assert_eq!(snapshot(reg), changed);
        }
        let status = run(reg, &second, EN_LABEL, &[], Some(Remove)).unwrap();
        assert_eq!(status.conflicts, [".obj"]);
        assert!(status.installed.is_empty());
        assert_eq!(reg.get(path, name).unwrap().as_deref(), value);
        reg.set(path, name, old.as_deref()).unwrap();
        run(reg, &second, EN_LABEL, &[], Some(Remove)).unwrap();
        assert_eq!(snapshot(reg), initial);
    }
}

#[test]
fn memory_store_full_cycle_and_rollback() {
    lifecycle(&mut MemoryStore::default());
}

#[cfg(windows)]
#[test]
fn private_windows_hive_full_cycle_and_rollback() {
    super::windows::isolated_hive(lifecycle);
}
