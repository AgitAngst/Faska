//! Настройки осмотра и сведения о показанной модели без привязки к окну и F3D.

use crate::util::human_size;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Appearance {
    pub clay: bool,
    pub edges: bool,
    pub grid: bool,
    pub light: f64,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { clay: false, edges: false, grid: false, light: 1.25 }
    }
}

impl Appearance {
    /// F3D 3.5 не восстанавливает материалы уже загруженных объектов при сбросе опций.
    pub fn needs_reload(self, next: Self) -> bool {
        self.clay && !next.clay
    }
}

/// Значения строк сведений в порядке панели: имя, формат, размер, полный путь.
pub fn model_rows(path: &Path, bytes: u64, en: bool) -> [String; 4] {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    let format = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_uppercase())
        .filter(|ext| !ext.is_empty())
        .unwrap_or_else(|| "—".to_string());
    [name, format, human_size(bytes, en), path.display().to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_leaving_clay_requires_a_reload() {
        let original = Appearance::default();
        assert_eq!(original, Appearance { clay: false, edges: false, grid: false, light: 1.25 });
        let lit = Appearance { edges: true, grid: true, light: 0.5, ..original };
        let clay = Appearance { clay: true, ..lit };
        assert!(!original.needs_reload(lit));
        assert!(!lit.needs_reload(clay));
        assert!(!clay.needs_reload(Appearance { light: 1.5, ..clay }));
        assert!(clay.needs_reload(lit));
        assert!(clay.needs_reload(original));
    }

    #[test]
    fn rows_from_cyrillic_path() {
        let path = Path::new("модели").join("Деталь.glb");
        let rows = model_rows(&path, 2_500_000, false);
        assert_eq!(rows[0], "Деталь.glb");
        assert_eq!(rows[1], "GLB");
        assert_eq!(rows[2], "2,5 МБ");
        assert_eq!(rows[3], path.display().to_string());
    }

    #[test]
    fn rows_without_extension_and_english_size() {
        let rows = model_rows(Path::new("model"), 500, true);
        assert_eq!(rows[0], "model");
        assert_eq!(rows[1], "—");
        assert_eq!(rows[2], "500 B");
    }
}
