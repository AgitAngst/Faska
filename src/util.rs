//! Мелкие общие помощники.

/// Размер файла в человекочитаемой форме по языку интерфейса.
pub fn human_size(bytes: u64, en: bool) -> String {
    if en {
        if bytes >= 1_000_000 {
            format!("{:.1} MB", bytes as f64 / 1e6)
        } else if bytes >= 1_000 {
            format!("{:.1} KB", bytes as f64 / 1e3)
        } else {
            format!("{bytes} B")
        }
    } else if bytes >= 1_000_000 {
        format!("{:.1} МБ", bytes as f64 / 1e6).replace('.', ",")
    } else if bytes >= 1_000 {
        format!("{:.1} КБ", bytes as f64 / 1e3).replace('.', ",")
    } else {
        format!("{bytes} Б")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(500, true), "500 B");
        assert_eq!(human_size(2_500_000, false), "2,5 МБ");
        assert_eq!(human_size(2_500_000, true), "2.5 MB");
        assert_eq!(human_size(1_600, false), "1,6 КБ");
    }
}
