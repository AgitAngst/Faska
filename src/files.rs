//! Список соседних моделей в папке: порядок по именам, пропуск неподдерживаемых.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub fn is_supported(path: &Path, extensions: &HashSet<String>) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    extensions.contains(&ext.to_lowercase())
}

/// Соседи взятого файла в его папке, отсортированные по имени без учёта регистра.
pub fn siblings(path: &Path, extensions: &HashSet<String>) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| is_supported(&e.path(), extensions) && e.file_type().is_ok_and(|ft| ft.is_file()))
        .map(|e| e.path())
        .collect();
    out.sort_by_cached_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default());
    out
}

/// Следующий/предыдущий элемент с переходом через край. `current` ищется по пути;
/// с отсутствующего элемента переходим в начало или конец списка.
pub fn neighbour(list: &[PathBuf], current: &Path, forward: bool) -> Option<PathBuf> {
    if list.is_empty() {
        return None;
    }
    let Some(idx) = list.iter().position(|p| p == current) else {
        return if forward { list.first() } else { list.last() }.cloned();
    };
    let next = if forward {
        list[(idx + 1) % list.len()].clone()
    } else if idx == 0 {
        list[list.len() - 1].clone()
    } else {
        list[idx - 1].clone()
    };
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("f3d-ui-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn siblings_skip_unsupported_and_wrap() {
        let dir = temp_dir("siblings");
        for name in ["A.glb", "B.txt", "C.OBJ", "b2.stl"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let exts = set(&["glb", "obj", "stl"]);
        let list = siblings(&dir.join("A.glb"), &exts);
        let names: Vec<String> = list.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["A.glb".to_string(), "b2.stl".to_string(), "C.OBJ".to_string()]);
        assert_eq!(neighbour(&list, &dir.join("C.OBJ"), true).unwrap(), dir.join("A.glb"));
        assert_eq!(neighbour(&list, &dir.join("A.glb"), false).unwrap(), dir.join("C.OBJ"));
        assert_eq!(neighbour(&list, &dir.join("B.txt"), true).unwrap(), dir.join("A.glb"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
