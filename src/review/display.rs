use crate::asset::Finding;

/// Только для отображения. Коды, адреса и машинные значения в буфере и JSON не меняются.
pub fn number(raw: &str, ru: bool) -> String {
    let (sign, digits) = raw.strip_prefix('-').map_or(("", raw), |s| ("-", s));
    let (whole, fraction) = digits.split_once('.').map_or((digits, ""), |(a, b)| (a, b));
    if whole.is_empty() || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
        return raw.to_owned();
    }
    let mut out = sign.to_owned();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(if ru { '\u{a0}' } else { ',' });
        }
        out.push(ch);
    }
    if !fraction.is_empty() {
        out.push(if ru { ',' } else { '.' });
        out.push_str(fraction);
    }
    out
}

pub fn reading(raw: &str, unit: &str, ru: bool) -> String {
    let value = number(raw, ru);
    if unit.is_empty() || value.is_empty() {
        return value;
    }
    if !ru {
        if raw == "1" && matches!(unit, "pairs" | "faces" | "edges" | "triangles") {
            return format!("{value} {}", unit.trim_end_matches('s'));
        }
        return format!("{value} {unit}");
    }
    let label = match unit {
        "s" => return format!("{value} с"),
        "MiB" => return format!("{value} МиБ"),
        "bytes" => return format!("{value} Б"),
        "px" => return format!("{value} пикс."),
        "units" => return format!("{value} ед."),
        "alpha" => "альфа",
        "bindings" => "привязки",
        "bones" => "кости",
        "channels" => "каналы",
        "components" => "компоненты",
        "corners" => "углы",
        "cutoff" => "порог",
        "determinant" => "определитель",
        "edges" => "рёбра",
        "events" => "события",
        "faces" => "грани",
        "image" => "изображение",
        "indices" => "индексы",
        "influences" => "влияния",
        "joint" => "сустав",
        "length" => "длина",
        "level" => "уровень",
        "material" => "материал",
        "materials" => "материалы",
        "matrices" => "матрицы",
        "mesh" => "сетка",
        "mode" => "режим",
        "node" => "узел",
        "nodes" => "узлы",
        "pairs" => "пары",
        "rows" => "строки",
        "skin" => "скин",
        "texture" => "карта",
        "triangles" => "треугольники",
        "uv_set" => "набор UV",
        "values" => "значения",
        "vertex" => "вершина",
        "vertices" => "вершины",
        "violations" => "нарушения",
        "weight" => "вес",
        _ => unit,
    };
    format!("{label}: {value}")
}

pub fn amount(n: i128, memory: bool, ru: bool) -> String {
    if !memory {
        return number(&n.to_string(), ru);
    }
    let s = format!("{:.6}", n as f64 / 1_048_576.);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    number(s, ru)
}

/// Ввод с клавиатуры и вставка числа из текста с неразрывными пробелами
/// дают одинаковый результат. Код правила и исходная единица тоже доступны.
pub fn search_key(text: &str) -> String {
    text.trim().to_lowercase().replace(['\u{a0}', '\u{202f}'], " ")
}

pub fn matches(row: &Finding, query: &str, ru: bool) -> bool {
    query.is_empty()
        || [&row.code, &row.object, &row.value, &row.unit, if ru { &row.ru } else { &row.en }]
            .iter()
            .any(|s| search_key(s).contains(query))
        || search_key(&reading(&row.value, &row.unit, ru)).contains(query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::Status;

    #[test]
    fn search_includes_localized_value_threshold_and_raw_units() {
        let row = Finding::new(Status::Warning, "budget.triangles", "scene", "Лимит: 1\u{a0}000", "Budget: 1,000")
            .with_value(1001, "triangles");
        for input in ["треугольники: 1 001", "1\u{a0}001", "1\u{202f}001", " ЛИМИТ: 1 000 ", "1001", "triangles"]
        {
            assert!(matches(&row, &search_key(input), true), "{input}");
        }
        assert!(matches(&row, &search_key("1,001 triangles"), false));
        assert!(!matches(&row, &search_key("1,002"), false));
        assert!(!matches(&row, &search_key("Лимит"), false));
    }

    #[test]
    fn localized_readings_keep_precision_and_sign() {
        assert_eq!(reading("2000", "edges", true), "рёбра: 2\u{a0}000");
        assert_eq!(reading("1", "faces", true), "грани: 1");
        assert_eq!(reading("1", "pairs", false), "1 pair");
        assert_eq!(reading("2", "edges", false), "2 edges");
        assert_eq!(reading("0.125", "s", true), "0,125 с");
        assert_eq!(reading("0.125", "s", false), "0.125 s");
        assert_eq!(reading("", "", false), "");
        assert_eq!(reading("NaN", "weight", true), "вес: NaN");
        assert_eq!(amount(-1234567, false, false), "-1,234,567");
        assert_eq!(amount(-1048577, true, true), "-1,000001");
    }
}
