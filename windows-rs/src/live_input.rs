//! Fail-closed provisional editing on native text controls. No global
//! keyboard hooks, clipboard reads, or persisted snapshots of user text.
use crate::platform::{self as os, Target};
use anyhow::{Context, Result, bail};
use nata_windows::live_state::{Change, LiveState, Snapshot};
use std::{
    mem::{size_of, zeroed},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const EM_GETSEL_MESSAGE: u32 = 0x00b0;
const MAX_FIELD: usize = 40_192;
const MAX_FINAL: usize = 32_000;

fn send_query(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> Option<usize> {
    let mut result = 0usize;
    let ok =
        unsafe { SendMessageTimeoutW(w, m, a, b, SMTO_ABORTIFHUNG | SMTO_BLOCK, 60, &mut result) };
    (ok != 0).then_some(result)
}

// Only native Edit/RichEdit classes have the documented cross-process,
// system-marshalled WM_GETTEXT/EM_GETSEL semantics we require. Chromium,
// Firefox, terminals, custom UIs are not safe to edit destructively this way.
fn snapshot(expected: Target) -> Option<Snapshot> {
    if os::target() != Some(expected) {
        return None;
    }
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(w, &mut pid);
        let mut g: GUITHREADINFO = zeroed();
        g.cbSize = size_of::<GUITHREADINFO>() as u32;
        if tid == 0 || GetGUIThreadInfo(tid, &mut g) == 0 || g.hwndFocus.is_null() {
            return None;
        }
        let focus = g.hwndFocus;
        if !expected.matches_focus(w, focus, pid) || os::target() != Some(expected) {
            return None;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(focus, cls.as_mut_ptr(), cls.len() as i32);
        if n <= 0 {
            return None;
        }
        let name = String::from_utf16_lossy(&cls[..n as usize]).to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "edit" | "richedit20w" | "richedit50w" | "richeditd2dpt"
        ) {
            return None;
        }
        let style = GetWindowLongPtrW(focus, GWL_STYLE);
        // Password or read-only edit controls are always refused.
        if style & (0x20 | 0x800) != 0 {
            return None;
        }
        if os::target() != Some(expected) {
            return None;
        }
        let len = send_query(focus, WM_GETTEXTLENGTH, 0, 0)?;
        if len > MAX_FIELD {
            return None;
        }
        // WM_GETTEXT (< WM_USER) is system-marshalled cross-process.
        let mut v = vec![0u16; len + 1];
        if os::target() != Some(expected) {
            return None;
        }
        let got = send_query(focus, WM_GETTEXT, v.len(), v.as_mut_ptr() as LPARAM)?;
        if got != len
            || v.get(got) != Some(&0)
            || os::target() != Some(expected)
            || send_query(focus, WM_GETTEXTLENGTH, 0, 0)? != len
        {
            return None;
        }
        v.truncate(got);
        // RichEdit text and character indices use differing paragraph separators.
        // Do not infer the original caret offset in multiline RichEdit documents.
        if name.starts_with("richedit") && v.iter().any(|u| matches!(*u, 10 | 13)) {
            return None;
        }
        // Windows returns start/end packed for selections within 65535 units.
        // We avoid pointer arguments, which require cross-process marshalling.
        let sel = send_query(focus, EM_GETSEL_MESSAGE, 0, 0)?;
        let start = sel & 0xffff;
        let end = (sel >> 16) & 0xffff;
        if start != end || start > v.len() || os::target() != Some(expected) {
            return None;
        }
        Some(Snapshot {
            text: v,
            caret: start,
        })
    }
}
fn modifiers_held() -> bool {
    unsafe {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(|k| GetAsyncKeyState(k as i32) < 0)
    }
}
fn wait_modifiers(t: Target) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(2);
    while modifiers_held() {
        if os::target() != Some(t) {
            bail!("Фокус изменился")
        }
        if Instant::now() >= until {
            bail!("Модификатор удерживается")
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
fn input(vk: u16, scan: u16, flag: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flag,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn inputs(back: usize, append: &[u16]) -> Vec<INPUT> {
    let mut v = Vec::with_capacity((back + append.len()) * 2);
    for _ in 0..back {
        v.push(input(VK_BACK, 0, 0));
        v.push(input(VK_BACK, 0, KEYEVENTF_KEYUP));
    }
    for &u in append {
        v.push(input(0, u, KEYEVENTF_UNICODE));
        v.push(input(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    v
}
fn send(t: Target, v: &[INPUT]) -> Result<(), (bool, anyhow::Error)> {
    if os::target() != Some(t) || modifiers_held() {
        return Err((false, anyhow::anyhow!("Фокус или модификаторы изменились")));
    }
    let count = unsafe { SendInput(v.len() as u32, v.as_ptr(), size_of::<INPUT>() as i32) };
    if count != v.len() as u32 {
        return Err((
            count != 0,
            anyhow::anyhow!(
                "Неполный SendInput (возможно UIPI); автоматический повтор частичного ввода запрещён"
            ),
        ));
    }
    Ok(())
}
fn confirm(t: Target, expected: &Snapshot) -> Option<Snapshot> {
    let end = Instant::now() + Duration::from_millis(350);
    loop {
        if os::target() != Some(t) {
            return None;
        }
        if let Some(s) = snapshot(t) {
            if &s == expected {
                return Some(s);
            }
        }
        if Instant::now() >= end {
            return None;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

pub struct LiveInput {
    target: Option<Target>,
    state: Option<LiveState>,
}
impl LiveInput {
    pub fn new(expected: Option<Target>) -> Self {
        Self {
            target: expected,
            state: expected.and_then(snapshot).and_then(LiveState::new),
        }
    }
    pub fn has_preview(&self) -> bool {
        self.state.as_ref().is_some_and(LiveState::has_preview)
    }
    fn apply(t: Target, state: &mut LiveState, plan: Change) -> Result<()> {
        // Snapshot immediately before injection, not merely when computing diff.
        if snapshot(t).as_ref() != Some(&state.expected()) {
            bail!("Поле или курсор изменились; обновление приостановлено")
        }
        if modifiers_held() {
            bail!("Модификатор удерживается; обновление приостановлено")
        }
        let v = inputs(plan.backspaces, &plan.append);
        if let Err((partial, e)) = send(t, &v) {
            if partial {
                state.fail();
            }
            return Err(e);
        }
        match confirm(t, &plan.next) {
            Some(s) => state.confirm(plan, &s).map_err(anyhow::Error::msg),
            None => {
                state.fail();
                bail!("Промежуточный ввод не подтверждён; автоматическая замена отключена")
            }
        }
    }
    pub fn update(&mut self, text: &str) -> Result<()> {
        let t = self.target.context("Исходное окно недоступно")?;
        let state = self
            .state
            .as_mut()
            .context("Контрол не поддерживает проверяемую замену: доступен предпросмотр в Nata")?;
        if modifiers_held() {
            bail!("Стриминг ожидает отпускания модификаторов")
        }
        let actual = snapshot(t).context("Исходное поле не на переднем плане или недоступно")?;
        if let Some(plan) = state.plan(&actual, text).map_err(anyhow::Error::msg)? {
            Self::apply(t, state, plan)?;
        }
        Ok(())
    }
    pub fn clear(&mut self) -> Result<()> {
        if !self.has_preview() {
            return Ok(());
        }
        let t = self.target.context("Исходное окно недоступно")?;
        wait_modifiers(t)?;
        self.update("")
    }
    pub fn finish(&mut self, text: &str) -> Result<()> {
        // Never automatically duplicate provisional text after uncertain delivery
        // or loss of the original caret. If no live edit attempted, preserve old
        // ordinary final-input path even for unsupported native/custom controls.
        let Some(state) = self.state.as_ref() else {
            return os::type_text(self.target, text);
        };
        let t = self.target.context("Исходное окно недоступно")?;
        if !state.touched() {
            if snapshot(t).as_ref() != Some(&state.expected()) {
                bail!("Исходное поле или курсор изменились; итог сохранён без автоматической вставки");
            }
            return os::type_text(self.target, text);
        }
        if state.has_preview() {
            bail!("Промежуточный текст не удалён; итог сохранён без автоматической вставки")
        }
        wait_modifiers(t)?;
        let base = state.expected();
        if snapshot(t).as_ref() != Some(&base) {
            bail!("Курсор или текст изменился; итог сохранён без автоматической вставки")
        }
        let utf: Vec<u16> = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .encode_utf16()
            .collect();
        if utf.len() > MAX_FINAL || base.text.len() + utf.len() > MAX_FIELD {
            bail!("Длинный итог сохранён для ручной вставки")
        }
        let v = inputs(0, &utf);
        if v.is_empty() {
            return Ok(());
        }
        if snapshot(t).as_ref() != Some(&base) {
            bail!("Поле изменилось перед вставкой")
        }
        send(t, &v).map_err(|(_, e)| e)?;
        let mut next = base;
        next.text
            .splice(next.caret..next.caret, utf.iter().copied());
        next.caret += utf.len();
        if confirm(t, &next).is_none() {
            bail!(
                "Окончательный ввод не подтверждён; итог сохранён, повтор автоматически не выполняется"
            )
        }
        Ok(())
    }
}
