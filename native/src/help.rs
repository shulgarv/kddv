//! Single source of truth for the F1 help list: section, action, keys and
//! search synonyms. The UI and the search both read this table.

pub const SECTION_PICKER: &str = "Выбор файлов";
pub const SECTION_SERIES: &str = "Серии и срезы";
pub const SECTION_ZOOM: &str = "Масштаб и перемещение";
pub const SECTION_WC: &str = "Окна W/C";
pub const SECTION_GENERAL: &str = "Общее";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    pub section: &'static str,
    pub action: &'static str,
    pub keys: &'static str,
    pub keywords: &'static str,
}

pub const HELP_ENTRIES: &[HelpEntry] = &[
    // Выбор файлов
    HelpEntry {
        section: SECTION_PICKER,
        action: "Переместить выделение в списке",
        keys: "J / ↓ — вниз · K / ↑ — вверх",
        keywords: "выбор файлов папка список picker navigation выделение стрелки down up j k",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Открыть выбранный файл или папку",
        keys: "Enter",
        keywords: "выбор файл папка открыть enter activate",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Открыть выбранный файл",
        keys: "1",
        keywords: "выбор файл открыть one open file 1",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Открыть текущую папку как исследование",
        keys: "2",
        keywords: "выбор папка открыть folder текущая 2 two",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Подняться на уровень выше",
        keys: "Backspace",
        keywords: "выбор папка назад наверх up backspace",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Клик по строке; двойной клик открывает",
        keys: "Мышь",
        keywords: "мышь выбор файл папка click клик двойной double mouse",
    },
    // Серии и срезы
    HelpEntry {
        section: SECTION_SERIES,
        action: "Следующий срез (увеличить номер)",
        keys: "K / ↓",
        keywords: "серия серии срезы следующий вперёд срез slice next k down",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Предыдущий срез (уменьшить номер)",
        keys: "J / ↑",
        keywords: "серия серии срезы предыдущий назад срез slice previous j up",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Следующий срез колесом мыши",
        keys: "Колесо вниз",
        keywords: "мышь колесо срезы следующий wheel down scroll",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Предыдущий срез колесом мыши",
        keys: "Колесо вверх",
        keywords: "мышь колесо срезы предыдущий wheel up scroll",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Следующая серия с первого среза (физическая клавиша . — Ю на русской раскладке)",
        keys: "Shift+.",
        keywords: "серия серии следующая next series shift+. shift period точка ю реконструкция",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Предыдущая серия с первого среза (физическая клавиша , — Б на русской раскладке)",
        keys: "Shift+,",
        keywords: "серия серии предыдущая previous series shift+, shift comma запятая б реконструкция",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Обе реконструкции: войти в общую папку и нажать 2 — обе серии одного исследования; переключать Shift+. (следующая) и Shift+, (предыдущая), всегда с первого среза. Физические . и , (Ю и Б на русской раскладке), не W/C; сейчас видна одна серия.",
        keys: "2 → Shift+. / Shift+,",
        keywords: "серия серии реконструкция реконструкции обе реконструкции общая папка следующая предыдущая с первого среза физические клавиши ю б shift+. shift+, series reconstruction одна серия",
    },
    // Масштаб и перемещение
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Удерживая Z, приблизить изображение (якорь — центр)",
        keys: "Z + J / ↓",
        keywords: "зум zoom масштаб приблизить увеличить zoom in z j down",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Удерживая Z, отдалить изображение (якорь — центр)",
        keys: "Z + K / ↑",
        keywords: "зум zoom масштаб отдалить уменьшить zoom out z k up",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Приблизить без Z (удержание повторяется)",
        keys: "+ / =",
        keywords: "зум zoom масштаб приблизить zoom in плюс равно plus equals",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Отдалить без Z (удержание повторяется)",
        keys: "−",
        keywords: "зум zoom масштаб отдалить zoom out минус minus",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение влево",
        keys: "Ctrl+H",
        keywords: "панорамирование сдвиг pan move left ctrl h",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение вниз",
        keys: "Ctrl+J",
        keywords: "панорамирование сдвиг pan move down ctrl j",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение вверх",
        keys: "Ctrl+K",
        keywords: "панорамирование сдвиг pan move up ctrl k",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение вправо",
        keys: "Ctrl+L",
        keywords: "панорамирование сдвиг pan move right ctrl l",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Инверсия клавиатурного панорамирования Ctrl+H/J/K/L",
        keys: "F12 → Инвертировать Ctrl+H/J/K/L",
        keywords: "инверсия инвертировать панорамирование pan invert ctrl h j k l настройки f12",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "ПКМ-перетаскивание: вверх приближает, вниз отдаляет вокруг точки начала; 100 логических точек = 0,9, независимо от шага клавиатурного зума",
        keys: "ПКМ",
        keywords: "мышь пкм правая кнопка zoom зум drag перетаскивание right mouse drag",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Средняя кнопка: тянет изображение за курсором",
        keys: "СКМ-перетаскивание",
        keywords: "мышь средняя кнопка pan панорамирование перемещение middle drag",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Вернуть вписывание и центр",
        keys: "Двойной щелчок средней кнопкой",
        keywords: "вписывание сброс камеры fit reset центр middle double click двойной",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Шаг клавиатурного зума",
        keys: "F12 → Шаг зума 1–10% (по умолчанию 2%)",
        keywords: "шаг зума настройки f12 zoom step процент масштаб",
    },
    // Окна W/C
    HelpEntry {
        section: SECTION_WC,
        action: "Окно W/C 400/40 (мягкие ткани) в просмотре",
        keys: "1",
        keywords: "окно w/c wc пресет window soft tissue 400 40 1",
    },
    HelpEntry {
        section: SECTION_WC,
        action: "Окно W/C 2000/300 (широкое) в просмотре",
        keys: "2",
        keywords: "окно w/c wc пресет window wide 2000 300 2",
    },
    // Общее
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Показать или скрыть строку снимка (W/C и размер)",
        keys: "I",
        keywords: "информация строка снимка info показать скрыть i",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Открыть эту справку по управлению",
        keys: "F1",
        keywords: "справка помощь help f1 поиск управление",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Открыть настройки управления (прокрутка, шаг зума, инверсия)",
        keys: "F12",
        keywords: "настройки управление f12 прокрутка шаг зума инверсия settings",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Вернуться к выбору исследования; камера сбрасывается",
        keys: "F5",
        keywords: "выбор исследование назад сменить f5 picker reset",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Закрыть справку или настройки; вне модального окна — закрыть приложение",
        keys: "Esc",
        keywords: "закрыть отмена escape esc help settings exit",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Ускорение удержаний: интервал вдвое короче, минимум 4 мс",
        keys: "Shift",
        keywords: "модификатор shift ускорение повтор интервал быстрее hold acceleration",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Панорамирование клавиатурой; Ctrl имеет приоритет над Z",
        keys: "Ctrl",
        keywords: "модификатор ctrl панорамирование pan priority приоритет",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Блокирует клавиатурные жесты",
        keys: "Alt / Meta",
        keywords: "модификатор alt meta command блокировка block",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Удержание нескольких клавиш: последнее нажатие побеждает; после отпускания активной ранее зажатая возобновляется через один интервал без стартовой паузы; смена режима Z/Ctrl сбрасывает старый жест",
        keys: "J / K / Z / Ctrl",
        keywords: "удержание перекрытие возобновление repeat overlap hold last press зажатая",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Справка доступна в выборе исследования, просмотре и на экране ошибки; во время импорта не открывается. F1, Esc или крестик закрывают только справку",
        keys: "F1",
        keywords: "справка f1 help доступность ошибка импорт закрыть",
    },
];

fn normalized(text: &str) -> String {
    text.to_lowercase()
}

/// Empty query returns every entry in declared order. Tokens split on
/// whitespace are ANDed; punctuation such as `.` vs `,` stays significant.
pub fn filter(query: &str) -> Vec<&'static HelpEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(normalized)
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return HELP_ENTRIES.iter().collect();
    }
    HELP_ENTRIES
        .iter()
        .filter(|entry| {
            let haystack = normalized(&format!(
                "{} {} {} {}",
                entry.section, entry.action, entry.keys, entry.keywords
            ));
            tokens.iter().all(|token| haystack.contains(token))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(query: &str) -> Vec<&'static str> {
        filter(query)
            .into_iter()
            .map(|entry| entry.action)
            .collect()
    }

    #[test]
    fn list_is_non_empty_and_grouped_in_the_expected_sections() {
        assert!(!HELP_ENTRIES.is_empty());
        for entry in HELP_ENTRIES {
            assert!(!entry.action.is_empty());
            assert!(!entry.keys.is_empty());
            assert!(!entry.keywords.is_empty());
            assert!(matches!(
                entry.section,
                SECTION_PICKER | SECTION_SERIES | SECTION_ZOOM | SECTION_WC | SECTION_GENERAL
            ));
        }
        for section in [
            SECTION_PICKER,
            SECTION_SERIES,
            SECTION_ZOOM,
            SECTION_WC,
            SECTION_GENERAL,
        ] {
            assert!(
                HELP_ENTRIES.iter().any(|entry| entry.section == section),
                "{section}"
            );
        }
    }

    #[test]
    fn empty_or_whitespace_query_returns_all_entries() {
        assert_eq!(filter(""), HELP_ENTRIES.iter().collect::<Vec<_>>());
        assert_eq!(filter("   \t\n "), HELP_ENTRIES.iter().collect::<Vec<_>>());
    }

    #[test]
    fn required_queries_find_relevant_rows() {
        for query in [
            "серия",
            "серии",
            "реконструкция",
            "Shift+.",
            "зум",
            "zoom",
            "Ctrl J",
            "окно",
            "W/C",
            "F5",
        ] {
            assert!(!filter(query).is_empty(), "{query:?}");
        }

        let series = actions("серия");
        assert!(series
            .iter()
            .any(|action| action.contains("Следующий срез")));
        assert!(series
            .iter()
            .any(|action| action.contains("Предыдущий срез")));
        assert!(actions("серии")
            .iter()
            .any(|action| action.contains("Обе реконструкции")));
        assert!(actions("реконструкция")
            .iter()
            .any(|action| action.contains("Обе реконструкции")));
        assert!(actions("зум")
            .iter()
            .any(|action| action.contains("удерживая Z") || action.contains("Удерживая Z")));
        assert!(actions("zoom")
            .iter()
            .any(|action| action.contains("Удерживая Z")));
        assert!(actions("Ctrl J")
            .iter()
            .any(|action| action.contains("Сдвинуть изображение вниз")));
        assert!(actions("окно")
            .iter()
            .any(|action| action.contains("Окно W/C 400/40")));
        assert!(actions("W/C")
            .iter()
            .any(|action| action.contains("Окно W/C 2000/300")));
        assert!(actions("F5")
            .iter()
            .any(|action| action.contains("Вернуться к выбору")));
    }

    #[test]
    fn case_insensitive_cyrillic_and_english_queries_match_the_same_rows() {
        assert_eq!(actions("СЕРИЯ"), actions("серия"));
        assert_eq!(actions("Серия"), actions("серия"));
        assert_eq!(actions("РЕКОНСТРУКЦИЯ"), actions("реконструкция"));
        assert_eq!(actions("ZOOM"), actions("zoom"));
        assert_eq!(actions("ЗУМ"), actions("зум"));
        assert_eq!(actions("w/c"), actions("W/C"));
        assert_eq!(actions("ctrl j"), actions("Ctrl J"));
        assert_eq!(actions("  ctrl   j  "), actions("Ctrl J"));
    }

    #[test]
    fn period_and_comma_stay_distinct() {
        let dot = actions("Shift+.");
        let comma = actions("Shift+,");
        assert!(dot.iter().any(|action| action.contains("Следующая серия")));
        assert!(comma
            .iter()
            .any(|action| action.contains("Предыдущая серия")));
        assert!(!dot
            .iter()
            .any(|action| action.starts_with("Предыдущая серия с первого")));
        assert!(!comma
            .iter()
            .any(|action| action.starts_with("Следующая серия с первого")));
        assert_ne!(filter("Shift+."), filter("Shift+,"));
        assert!(filter("Shift+,")
            .iter()
            .any(|entry| entry.action.contains("Предыдущая серия")));
    }

    #[test]
    fn no_match_returns_empty_list() {
        assert!(filter("киви-нет-такого-сочетания").is_empty());
        assert!(filter("Ctrl+Q").is_empty());
    }
}
