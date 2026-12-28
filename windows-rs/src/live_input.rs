//! Fail-closed provisional editing on native text controls. No global
//! keyboard hooks, clipboard reads, or persisted snapshots of user text.
use crate::platform::{self as os, Target};
use anyhow::{Context, Result, bail};
use nata_windows::live_state::{Change, LiveState, ProviderId, Snapshot};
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

fn send_query(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> Option<usize> {
    let mut result = 0usize;
    let ok =
        unsafe { SendMessageTimeoutW(w, m, a, b, SMTO_ABORTIFHUNG | SMTO_BLOCK, 60, &mut result) };
    (ok != 0).then_some(result)
}

// Only native Edit/RichEdit classes have the documented cross-process,
// system-marshalled WM_GETTEXT/EM_GETSEL semantics we require. Chromium,
// Firefox, terminals, custom UIs are not safe to edit destructively this way.
fn native_snapshot(expected: Target) -> Option<Snapshot> {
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
#[derive(Clone, Debug)]
enum Reader {
    Native,
    Automation(ProviderId),
    FinalOnly(ProviderId),
}

impl Reader {
    fn capture(t: Target) -> Option<(Self, Snapshot)> {
        use nata_windows::live_state::{Capture, choose_capture};
        if os::target() != Some(t) {
            return None;
        }
        let choice = choose_capture(
            || native_snapshot(t),
            || crate::uia::snapshot(t.hwnd()).ok(),
            || crate::uia::final_snapshot(t.hwnd()).ok(),
        )?;
        if os::target() != Some(t) {
            return None;
        }
        match choice {
            Capture::Native(s) => Some((Self::Native, s)),
            Capture::Live(a) => Some((
                Self::Automation(ProviderId::bind(&a.runtime_id, a.process_id)?),
                Self::as_snapshot(&a),
            )),
            Capture::FinalOnly(a) => Some((
                Self::FinalOnly(ProviderId::bind(&a.runtime_id, a.process_id)?),
                Self::as_snapshot(&a),
            )),
        }
    }

    fn as_snapshot(a: &crate::uia::Snapshot) -> Snapshot {
        Snapshot {
            text: a.text.encode_utf16().collect(),
            caret: a.before.encode_utf16().count(),
        }
    }
    fn checked_uia(&self, t: Target) -> Option<crate::uia::Snapshot> {
        let id = match self {
            Self::Automation(id) | Self::FinalOnly(id) => id,
            Self::Native => return None,
        };
        if os::target() != Some(t) {
            return None;
        }
        let a = if matches!(self, Self::FinalOnly(_)) {
            crate::uia::final_snapshot(t.hwnd())
        } else {
            crate::uia::snapshot(t.hwnd())
        }
        .ok()?;
        (os::target() == Some(t) && id.matches(&a.runtime_id, a.process_id)).then_some(a)
    }
    fn read(&self, t: Target) -> Option<Snapshot> {
        match self {
            Self::Native => native_snapshot(t),
            Self::Automation(_) | Self::FinalOnly(_) => {
                self.checked_uia(t).as_ref().map(Self::as_snapshot)
            }
        }
    }
}

fn confirm(t: Target, reader: &Reader, expected: &Snapshot) -> Option<Snapshot> {
    let end = Instant::now() + Duration::from_millis(350);
    loop {
        if os::target() != Some(t) {
            return None;
        }
        if reader.read(t).as_ref() == Some(expected) {
            return Some(expected.clone());
        }
        if Instant::now() >= end {
            return None;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

pub struct LiveInput {
    target: Option<Target>,
    bound: Option<(Reader, LiveState)>,
}
impl LiveInput {
    pub fn new(target: Option<Target>) -> Self {
        let bound = target
            .and_then(Reader::capture)
            .and_then(|(r, s)| LiveState::new(s).map(|state| (r, state)));
        Self { target, bound }
    }
    pub fn has_preview(&self) -> bool {
        self.bound.as_ref().is_some_and(|(_, s)| s.has_preview())
    }
    fn apply(t: Target, reader: &Reader, state: &mut LiveState, plan: Change) -> Result<()> {
        if modifiers_held() {
            bail!("Модификатор удерживается")
        }
        let expected = state.expected();
        let selection = matches!(reader, Reader::Automation(_)) && plan.backspaces > 0;
        if selection {
            if !nata_windows::live_state::owns_suffix(
                &expected,
                state.draft_units(),
                plan.backspaces,
            ) {
                bail!("Диапазон вне собственного черновика")
            }
            let a = reader
                .checked_uia(t)
                .context("Исходный элемент UI Automation недоступен")?;
            if Reader::as_snapshot(&a) != expected {
                bail!("Текст или каретка изменились")
            }
            // Select only the owned suffix, never send a run of blind Backspaces
            // to a rich web editor (indentation/IME have editor-specific semantics).
            if let Err(e) = crate::uia::select_suffix(t.hwnd(), &a, plan.backspaces) {
                state.fail();
                bail!("Нельзя подтвердить выделение хвоста; дальнейший ввод отключён: {e}")
            }
        } else if reader.read(t).as_ref() != Some(&expected) {
            bail!("Исходное поле или курсор изменились; обновление приостановлено")
        }
        let v = if selection && plan.append.is_empty() {
            vec![input(VK_DELETE, 0, 0), input(VK_DELETE, 0, KEYEVENTF_KEYUP)]
        } else {
            inputs(if selection { 0 } else { plan.backspaces }, &plan.append)
        };
        if let Err((partial, e)) = send(t, &v) {
            if partial || selection {
                state.fail()
            }
            return Err(e);
        }
        if let Some(s) = confirm(t, reader, &plan.next) {
            state.confirm(plan, &s).map_err(anyhow::Error::msg)
        } else {
            state.fail();
            bail!("Доставка не подтверждена; автоматический повтор запрещён")
        }
    }
    pub fn update(&mut self, text: &str) -> Result<()> {
        let t = self.target.context("Исходное окно недоступно")?;
        let (reader, state) = self.bound.as_mut().context(
            "Поле не предоставило проверяемый текст и каретку; доступен предпросмотр в Nata",
        )?;
        if matches!(reader, Reader::FinalOnly(_)) {
            bail!(
                "Провайдер подтвердил только позицию для финала: черновик в Nata, итог будет введён при неизменной цели"
            )
        }
        if state.uncertain() {
            bail!("Доставка не подтверждена. Итог будет сохранён отдельно")
        }
        if modifiers_held() {
            bail!("Стриминг ожидает отпускания модификаторов")
        }
        let actual = reader
            .read(t)
            .context("Изменилась цель, выделение или провайдер недоступен")?;
        if let Some(plan) = state.plan(&actual, text).map_err(anyhow::Error::msg)? {
            Self::apply(t, reader, state, plan)?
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
        let t = self.target.context("Исходное окно недоступно")?;
        wait_modifiers(t)?;
        let (reader, state) = self.bound.as_mut().context(
            "Редактор не подтвердил исходное поле/каретку. Итог оставлен для ручной вставки",
        )?;
        let actual = reader
            .read(t)
            .context("Исходное поле недоступно. Итог сохранён отдельно")?;
        if let Some(plan) = state
            .final_plan(&actual, text)
            .map_err(anyhow::Error::msg)?
        {
            Self::apply(t, reader, state, plan)?
        }
        Ok(())
    }
}
