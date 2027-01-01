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

/// The notification icon version 4 packs its id in HIWORD(lParam);
/// legacy notifications instead put the id in wParam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Select,
    Menu,
    Update,
}
pub fn tray_action(version4: bool, wparam: usize, lparam: isize) -> Option<TrayAction> {
    let v = lparam as u32;
    let (id, notification) = if version4 {
        (v >> 16, v & 0xffff)
    } else {
        (wparam as u32, v)
    };
    if id != 1 {
        return None;
    }
    match notification {
        0x0405 => Some(TrayAction::Update), // NIN_BALLOONUSERCLICK, never toggle recording
        0x0202 | 0x0400 | 0x0401 => Some(TrayAction::Select),
        0x0205 | 0x007b => Some(TrayAction::Menu),
        _ => None,
    }
}
pub fn clamp_position(x: i32, y: i32, width: i32, height: i32, area: [i32; 4]) -> (i32, i32) {
    let [l, t, r, b] = area;
    (
        x.clamp(l, r.saturating_sub(width).max(l)),
        y.clamp(t, b.saturating_sub(height).max(t)),
    )
}
#[cfg(test)]
mod usage_tests {
    use super::*;
    #[test]
    fn decode_v4_and_legacy() {
        assert_eq!(
            tray_action(true, 0, (1 << 16) | 0x405),
            Some(TrayAction::Update)
        );
        assert_eq!(tray_action(false, 1, 0x405), Some(TrayAction::Update));
        assert_eq!(tray_action(true, 0, (1 << 16) | 0x404), None);
        assert_eq!(
            tray_action(true, 0, (1 << 16) | 0x400),
            Some(TrayAction::Select)
        );
        assert_eq!(
            tray_action(true, 0, (1 << 16) | 0x7b),
            Some(TrayAction::Menu)
        );
        assert_eq!(tray_action(true, 0, (2 << 16) | 0x400), None);
        assert_eq!(tray_action(false, 1, 0x202), Some(TrayAction::Select));
        assert_eq!(tray_action(false, 1, 0x205), Some(TrayAction::Menu));
        assert_eq!(tray_action(false, 2, 0x202), None);
    }
    #[test]
    fn clamp_negative_monitor_and_small_work_area() {
        assert_eq!(
            clamp_position(-2050, 2000, 110, 42, [-1920, 0, 0, 1040]),
            (-1920, 998)
        );
        assert_eq!(
            clamp_position(300, 300, 110, 42, [10, 20, 50, 45]),
            (10, 20)
        );
    }
    #[test]
    fn two_key_hotkey() {
        assert_eq!(crate::core::parse_hotkey("Ctrl+U").unwrap(), (2, 85));
    }
}
