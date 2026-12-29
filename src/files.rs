//! Список соседних моделей в папке: порядок по именам, пропуск неподдерживаемых.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

/// PDAL объявляет расширение BIN для TerraScan. Обычный буфер glTF
/// с тем же расширением нельзя передавать этому читателю даже для миниатюры:
/// в F3D 3.5 это приводит к аварийному завершению процесса.
pub fn standalone(path: &Path) -> bool {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("bin")) {
        return true;
    }
    let mut header = [0; 16];
    std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut header)).is_ok()
        && header[8..12] == 970401u32.to_le_bytes()
        && &header[12..16] == b"CXYZ"
}

pub fn is_supported(path: &Path, extensions: &HashSet<String>) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    extensions.contains(&ext.to_lowercase()) && standalone(path)
}

/// Поддерживаемый файл папки с размером: карточка папки и лента показывают оба.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub bytes: u64,
}

/// Файлы папки взятого файла, отсортированные по имени без учёта регистра.
pub fn entries(path: &Path, extensions: &HashSet<String>) -> Vec<Entry> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let Ok(list) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = list
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ft| ft.is_file()) && is_supported(&e.path(), extensions))
        .map(|e| Entry { bytes: e.metadata().map(|m| m.len()).unwrap_or(0), path: e.path() })
        .collect();
    out.sort_by_cached_key(|e| e.path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default());
    out
}

/// Соседи взятого файла в его папке, отсортированные по имени без учёта регистра.
pub fn siblings(path: &Path, extensions: &HashSet<String>) -> Vec<PathBuf> {
    entries(path, extensions).into_iter().map(|e| e.path).collect()
}

/// Совпадение с запросом поиска папки: подстрока имени без учёта регистра
/// (кириллица — тоже), расширение целиком; запрос с ведущей точкой — только расширение.
pub fn matches_query(path: &Path, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    if let Some(ext_part) = needle.strip_prefix('.') {
        return ext == ext_part;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.contains(&needle) || ext == needle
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
        let dir = std::env::temp_dir().join(format!("faska-test-{tag}-{}", std::process::id()));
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

    #[test]
    fn external_buffers_are_not_point_clouds() {
        let dir = temp_dir("external");
        let model = dir.join("plate.gltf");
        let buffer = dir.join("mesh.BIN");
        std::fs::write(&model, b"{}").unwrap();
        std::fs::write(&buffer, [0; 512]).unwrap();
        let exts = set(&["gltf", "bin"]);
        assert_eq!(siblings(&model, &exts), [model]);
        assert!(!standalone(&buffer));
        let mut header = [0; 56];
        header[8..12].copy_from_slice(&970401u32.to_le_bytes());
        header[12..16].copy_from_slice(b"CXYZ");
        std::fs::write(&buffer, header).unwrap();
        assert!(is_supported(&buffer, &exts));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn entries_carry_sizes_in_name_order() {
        let dir = temp_dir("entries");
        std::fs::write(dir.join("b.glb"), b"12345").unwrap();
        std::fs::write(dir.join("A.obj"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"skip").unwrap();
        let exts = set(&["glb", "obj"]);
        let list = entries(&dir.join("b.glb"), &exts);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path.file_name().unwrap(), "A.obj");
        assert_eq!(list[0].bytes, 1);
        assert_eq!(list[1].path.file_name().unwrap(), "b.glb");
        assert_eq!(list[1].bytes, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_matches_name_and_extension_case_insensitively() {
        assert!(matches_query(Path::new("Деталь v2.glb"), "деталь"));
        assert!(matches_query(Path::new("Деталь v2.glb"), "V2"));
        assert!(matches_query(Path::new("Деталь v2.glb"), ".glb"));
        assert!(matches_query(Path::new("корпус.STL"), ".stl"));
        assert!(matches_query(Path::new("other.glb"), "glb"));
        assert!(matches_query(Path::new("other.glb"), "  GLB "));
        assert!(!matches_query(Path::new("other.glb"), ".obj"));
        assert!(!matches_query(Path::new("other.glb"), "missing"));
        assert!(matches_query(Path::new("other.glb"), ""));
    }
}
