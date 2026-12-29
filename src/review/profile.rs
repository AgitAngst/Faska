//! Профиль не зависит от языка окна и формата сохраняемого отчёта.
use crate::asset::Metrics;
use crate::bookmarks::atomic_file::{acquire_exclusive_lock, lock_path_for, open_entry, write_atomic};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

const FILE: &str = "game-profile.json";
const MAX_BYTES: u64 = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Triangles,
    Materials,
    Size,
    Memory,
    Bones,
    Influences,
}

impl Limit {
    pub const ALL: [Self; 6] =
        [Self::Triangles, Self::Materials, Self::Size, Self::Memory, Self::Bones, Self::Influences];

    pub fn key(self) -> &'static str {
        match self {
            Self::Triangles => "triangles",
            Self::Materials => "materials",
            Self::Size => "textureSize",
            Self::Memory => "textureMiB",
            Self::Bones => "bones",
            Self::Influences => "influences",
        }
    }

    pub fn label(self, ru: bool) -> &'static str {
        let (r, e) = match self {
            Self::Triangles => ("Треугольники в сцене", "Scene triangles"),
            Self::Materials => ("Материалы", "Materials"),
            Self::Size => ("Сторона карты, пикс.", "Texture side, px"),
            Self::Memory => ("Карты RGBA8, МиБ", "RGBA8 textures, MiB"),
            Self::Bones => ("Кости", "Bones"),
            Self::Influences => ("Влияния на вершину", "Influences per vertex"),
        };
        if ru { r } else { e }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Memory => "MiB",
            Self::Size => "px",
            _ => self.key(),
        }
    }

    pub fn max(self) -> u64 {
        match self {
            Self::Triangles => 1_000_000_000_000,
            Self::Materials | Self::Bones => 1_000_000,
            Self::Size => 1_048_576,
            Self::Memory => 16_777_216,
            Self::Influences => 65_536,
        }
    }

    /// Сравниваем байты до округления; «1 МиБ + 1 байт» превышает 1 МиБ.
    pub fn value(self, m: &Metrics) -> u64 {
        match self {
            Self::Triangles => m.instance_triangles,
            Self::Materials => m.materials,
            Self::Size => m.max_texture_size,
            Self::Memory => m.texture_memory,
            Self::Bones => m.bones,
            Self::Influences => m.max_influences,
        }
    }
    pub fn display_value(self, m: &Metrics) -> String {
        if self == Self::Memory {
            format!("{:.6}", m.texture_memory as f64 / 1048576.)
        } else {
            self.value(m).to_string()
        }
    }
    pub fn exceeded(self, m: &Metrics, limit: u64) -> bool {
        self.value(m) > if self == Self::Memory { limit.saturating_mul(1 << 20) } else { limit }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Lod,
    Uv,
    UnitSquare,
    NoOverlap,
    NoMirror,
}
impl Policy {
    pub const ALL: [Self; 5] = [Self::Lod, Self::Uv, Self::UnitSquare, Self::NoOverlap, Self::NoMirror];
    pub fn key(self) -> &'static str {
        match self {
            Self::Lod => "requireLod",
            Self::Uv => "requireUv",
            Self::UnitSquare => "unitSquare",
            Self::NoOverlap => "noOverlap",
            Self::NoMirror => "noMirror",
        }
    }
    pub fn label(self, ru: bool) -> &'static str {
        let (r, e) = match self {
            Self::Lod => ("Требовать явные LOD", "Require explicit LODs"),
            Self::Uv => ("Требовать UV", "Require UVs"),
            Self::UnitSquare => ("Только UV внутри 0–1", "UVs within 0–1 only"),
            Self::NoOverlap => ("Без перекрытий UV", "No UV overlaps"),
            Self::NoMirror => ("Без отражений UV", "No mirrored UVs"),
        };
        if ru { r } else { e }
    }
    pub fn violations(self, m: &Metrics) -> u64 {
        match self {
            Self::Lod => u64::from(m.lod_chains == 0),
            Self::Uv => m.unwrapped_missing,
            Self::UnitSquare => m.uv_outside,
            Self::NoOverlap => m.uv_overlaps,
            Self::NoMirror => m.uv_mirrored,
        }
    }
}

/// `None` — лимит не задан. Ноль — явный запрет на использование ресурса.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub limits: [Option<u64>; 6],
    pub policies: [bool; 5],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileError {
    Damaged,
    Newer,
    Storage,
    Conflict,
    Range(Limit),
}

impl Profile {
    pub fn set(&mut self, limit: Limit, s: &str) -> Result<(), ProfileError> {
        let s = s.trim();
        let value = if s.is_empty() {
            None
        } else {
            if !s.bytes().all(|c| c.is_ascii_digit()) {
                return Err(ProfileError::Range(limit));
            }
            Some(s.parse().ok().filter(|&n| n <= limit.max()).ok_or(ProfileError::Range(limit))?)
        };
        self.limits[limit as usize] = value;
        Ok(())
    }
    pub fn json(&self) -> Value {
        let mut v = json!({"version":1,"id":"local","limits":{},"rules":{}});
        for limit in Limit::ALL {
            v["limits"][limit.key()] = json!(self.limits[limit as usize]);
        }
        for rule in Policy::ALL {
            v["rules"][rule.key()] = json!(self.policies[rule as usize]);
        }
        v
    }
    fn parse(v: Value) -> Result<Self, ProfileError> {
        let invalid = ProfileError::Damaged;
        let version = v["version"].as_u64().ok_or(invalid)?;
        if version > 1 {
            return Err(ProfileError::Newer);
        }
        if version != 1 || v["id"] != "local" {
            return Err(invalid);
        }
        let mut result = Self::default();
        for limit in Limit::ALL {
            let value = v["limits"].get(limit.key()).ok_or(invalid)?;
            result.limits[limit as usize] =
                if value.is_null() { None } else { Some(value.as_u64().filter(|&n| n <= limit.max()).ok_or(invalid)?) };
        }
        for rule in Policy::ALL {
            result.policies[rule as usize] = v["rules"][rule.key()].as_bool().ok_or(invalid)?;
        }
        Ok(result)
    }
    pub fn load(dir: &Path) -> Result<Self, ProfileError> {
        let path = dir.join(FILE);
        let file = match open_entry(&path, false) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(ProfileError::Storage),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| ProfileError::Storage)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(ProfileError::Damaged);
        }
        Self::parse(serde_json::from_slice(&bytes).map_err(|_| ProfileError::Damaged)?)
    }

    /// Если другой экземпляр изменил профиль, не затираем его. Повреждённый
    /// файл заменяем только после отдельного согласия на восстановление.
    pub fn save(&self, dir: &Path, expected: Result<Self, ProfileError>) -> Result<(), ProfileError> {
        let value = self.json();
        Self::parse(value.clone())?;
        let target = dir.join(FILE);
        fs::create_dir_all(dir).map_err(|_| ProfileError::Storage)?;
        let _guard = acquire_exclusive_lock(&lock_path_for(&target), Duration::from_millis(250))
            .map_err(|_| ProfileError::Storage)?;
        match Self::load(dir) {
            Ok(found) if expected == Ok(found) => {}
            Err(ProfileError::Damaged) if expected == Err(ProfileError::Damaged) => {}
            Err(e) => return Err(e),
            _ => return Err(ProfileError::Conflict),
        }
        write_atomic(&target, &serde_json::to_vec_pretty(&value).map_err(|_| ProfileError::Storage)?)
            .map_err(|_| ProfileError::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damaged_future_and_concurrent_profiles_are_distinct() {
        let dir = std::env::temp_dir().join(format!("faska-profile-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join(FILE);
        let old = Profile::load(&dir);
        let mut p = old.unwrap();
        for invalid in ["-1", "1.2", "18446744073709551616", "3.4e38", "NaN"] {
            assert!(p.set(Limit::Triangles, invalid).is_err());
        }
        p.set(Limit::Triangles, "1000").unwrap();
        p.set(Limit::Bones, "0").unwrap();
        p.policies[Policy::NoMirror as usize] = true;
        p.save(&dir, old).unwrap();
        assert_eq!(Profile::load(&dir), Ok(p));
        let linked = dir.join("linked.json");
        fs::hard_link(&file, &linked).unwrap();
        assert_eq!(Profile::load(&dir), Err(ProfileError::Storage));
        assert_eq!(p.save(&dir, Ok(p)), Err(ProfileError::Storage));
        assert_eq!(fs::read(&linked).unwrap(), fs::read(&file).unwrap());
        fs::remove_file(linked).unwrap();
        assert_eq!(p.save(&dir, old), Err(ProfileError::Conflict));
        let mut json = p.json();
        json["limits"]["textureSize"] = json!(u64::MAX);
        for invalid in ["{".to_string(), json.to_string()] {
            fs::write(&file, &invalid).unwrap();
            assert_eq!(Profile::load(&dir), Err(ProfileError::Damaged));
            assert_eq!(p.save(&dir, Ok(p)), Err(ProfileError::Damaged));
            assert_eq!(fs::read_to_string(&file).unwrap(), invalid);
        }
        p.save(&dir, Err(ProfileError::Damaged)).unwrap();
        assert_eq!(Profile::load(&dir), Ok(p));
        fs::write(&file, br#"{"version":2}"#).unwrap();
        assert_eq!(p.save(&dir, Err(ProfileError::Newer)), Err(ProfileError::Newer));
        fs::remove_dir_all(dir).unwrap();
    }
}
