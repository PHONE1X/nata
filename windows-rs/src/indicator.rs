//! Presentation only; never reads any document or the clipboard.
pub type Snapshot = (bool, bool, &'static str, String);
pub fn snapshot(enabled: bool, pinned: bool, phase: &str, preview: &str) -> Snapshot {
    if !enabled {
        return (false, false, "", String::new());
    }
    let recording = phase == "Идёт запись";
    let processing = phase == "Распознавание";
    let title = if recording {
        "● Запись"
    } else if processing {
        "Распознавание…"
    } else {
        "Готово"
    };
    let tail = if recording {
        let start = preview
            .char_indices()
            .rev()
            .nth(179)
            .map(|p| p.0)
            .unwrap_or(0);
        preview[start..].to_string()
    } else {
        String::new()
    };
    (true, pinned || recording || processing, title, tail)
}
/// Подпись большой кнопки микрофона в строке состояния (мышь/клавиатура).
/// Возвращает (текст, можно ли нажимать).
pub fn mic_button(phase: &str) -> (&'static str, bool) {
    if phase == "Идёт запись" {
        ("■ Остановить и вставить", true)
    } else if phase == "Распознавание" {
        ("… Распознавание", false)
    } else {
        ("● Начать диктовку", true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_button_reflects_phase() {
        assert_eq!(mic_button("Готова"), ("● Начать диктовку", true));
        assert_eq!(mic_button("Идёт запись"), ("■ Остановить и вставить", true));
        assert_eq!(mic_button("Распознавание"), ("… Распознавание", false));
    }
    use super::*;
    #[test]
    fn default_off_never_shows_text() {
        assert_eq!(
            snapshot(false, true, "Идёт запись", "секрет"),
            (false, false, "", "".into())
        );
    }
    #[test]
    fn pinned_and_busy_states() {
        assert_eq!(
            snapshot(true, false, "Готова", "old"),
            (true, false, "Готово", "".into())
        );
        assert_eq!(
            snapshot(true, true, "Готова", "old"),
            (true, true, "Готово", "".into())
        );
        assert_eq!(
            snapshot(true, false, "Распознавание", "old"),
            (true, true, "Распознавание…", "".into())
        );
        assert_eq!(
            snapshot(true, false, "Идёт запись", &"ы".repeat(181)),
            (true, true, "● Запись", "ы".repeat(180))
        );
    }
}
