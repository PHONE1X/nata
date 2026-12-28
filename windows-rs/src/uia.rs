//! UI Automation snapshots and guarded selection; no SetValue or blind deletion.
//! COM lives on a single MTA thread. Never queue mutations behind a stalled
//! provider; a mutation that fails verification must not be retried.
use std::{
    sync::{
        OnceLock,
        mpsc::{self, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{BOOL, HWND},
        System::Variant::VT_I4,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, SAFEARRAY,
            },
            Ole::{
                SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize,
                SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype,
            },
        },
        UI::Accessibility::*,
    },
    core::{Interface, VARIANT},
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const MAX_TEXT: usize = 40_192;
const READ_TIMEOUT: Duration = Duration::from_millis(650);
type Res<T> = Result<T, String>;

#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub runtime_id: Vec<i32>,
    pub process_id: i32,
    pub before: String,
    pub after: String,
    pub text: String,
}

fn err(_: windows::core::Error) -> String {
    // Providers can include arbitrary text in diagnostics. Never propagate it.
    "UI Automation: провайдер недоступен".into()
}
fn require(ok: bool, msg: &str) -> Res<()> {
    if ok { Ok(()) } else { Err(msg.into()) }
}
fn foreground(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { GetForegroundWindow() as isize == hwnd }
}
struct Array(*mut SAFEARRAY);
impl Drop for Array {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = SafeArrayDestroy(self.0);
            }
        }
    }
}
unsafe fn runtime_id(el: &IUIAutomationElement) -> Res<Vec<i32>> {
    let a = Array(unsafe { el.GetRuntimeId() }.map_err(err)?);
    require(!a.0.is_null(), "UIA: нет RuntimeId")?;
    require(
        unsafe { SafeArrayGetDim(a.0) } == 1,
        "UIA: RuntimeId не одномерен",
    )?;
    require(
        unsafe { SafeArrayGetVartype(a.0) }.map_err(err)? == VT_I4
            && unsafe { SafeArrayGetElemsize(a.0) } == std::mem::size_of::<i32>() as u32,
        "UIA: неверный тип RuntimeId",
    )?;
    let lo = unsafe { SafeArrayGetLBound(a.0, 1) }.map_err(err)?;
    let hi = unsafe { SafeArrayGetUBound(a.0, 1) }.map_err(err)?;
    let len = i64::from(hi) - i64::from(lo) + 1;
    require((1..=64).contains(&len), "UIA: неверный RuntimeId")?;
    let mut ids = Vec::with_capacity(len as usize);
    for i in lo..=hi {
        let mut v = 0i32;
        unsafe { SafeArrayGetElement(a.0, &i, (&mut v as *mut i32).cast()) }.map_err(err)?;
        ids.push(v);
    }
    Ok(ids)
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

unsafe fn automation() -> Res<(IUIAutomation2, Apartment)> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(err)?;
    let guard = Apartment;
    let ui: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.map_err(err)?;
    let ui: IUIAutomation2 = ui.cast().map_err(err)?;
    unsafe {
        ui.SetAutoSetFocus(BOOL(0)).map_err(err)?;
        ui.SetConnectionTimeout(150).map_err(err)?;
        ui.SetTransactionTimeout(150).map_err(err)?;
    }
    Ok((ui, guard))
}
struct Focus {
    el: IUIAutomationElement,
    id: Vec<i32>,
    pid: i32,
    pattern: IUIAutomationTextPattern,
    pattern2: Option<IUIAutomationTextPattern2>,
}
unsafe fn focused(ui: &IUIAutomation2, hwnd: isize, live: bool) -> Res<Focus> {
    require(foreground(hwnd), "UIA: фокус изменился")?;
    let el = unsafe { ui.GetFocusedElement() }.map_err(err)?;
    let root = unsafe { ui.ElementFromHandle(HWND(hwnd)) }.map_err(err)?;
    let walker = unsafe { ui.RawViewWalker() }.map_err(err)?;
    let mut p = el.clone();
    let mut found = false;
    for _ in 0..64 {
        if unsafe { ui.CompareElements(&p, &root) }
            .map_err(err)?
            .as_bool()
        {
            found = true;
            break;
        }
        p = unsafe { walker.GetParentElement(&p) }.map_err(err)?;
    }
    require(found, "UIA: элемент вне целевого окна")?;
    require(
        unsafe { el.CurrentHasKeyboardFocus() }
            .map_err(err)?
            .as_bool(),
        "UIA: нет фокуса",
    )?;
    require(
        unsafe { el.CurrentIsEnabled() }.map_err(err)?.as_bool(),
        "UIA: элемент отключён",
    )?;
    require(
        unsafe { el.CurrentIsKeyboardFocusable() }
            .map_err(err)?
            .as_bool(),
        "UIA: нет клавиатурного ввода",
    )?;
    require(
        unsafe { el.GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, BOOL(1)) }.map_err(err)?
            == VARIANT::from(false),
        "UIA: пароль",
    )?;
    // Only an explicitly editable focused control. A whole page/Document is
    // not trusted to expose the text of the active contenteditable.
    require(
        unsafe { el.CurrentControlType() }.map_err(err)? == UIA_EditControlTypeId,
        "UIA: не Edit",
    )?;
    let id = unsafe { runtime_id(&el) }?;
    let pid = unsafe { el.CurrentProcessId() }.map_err(err)?;
    require(pid > 0 && foreground(hwnd), "UIA: фокус изменился")?;
    let pattern2: Option<IUIAutomationTextPattern2> =
        unsafe { el.GetCurrentPattern(UIA_TextPattern2Id) }
            .ok()
            .and_then(|p| p.cast().ok());
    require(!live || pattern2.is_some(), "UIA: TextPattern2 не доступен")?;
    let pattern = match &pattern2 {
        Some(p) => p.cast::<IUIAutomationTextPattern>().map_err(err)?,
        None => unsafe { el.GetCurrentPattern(UIA_TextPatternId) }
            .map_err(err)?
            .cast()
            .map_err(err)?,
    };
    Ok(Focus {
        el,
        id,
        pid,
        pattern,
        pattern2,
    })
}
unsafe fn get_text(r: &IUIAutomationTextRange) -> Res<String> {
    let v = unsafe { r.GetText((MAX_TEXT + 1) as i32) }.map_err(err)?;
    require(v.as_wide().len() <= MAX_TEXT, "UIA: поле слишком длинное")?;
    String::from_utf16(v.as_wide()).map_err(|_| "UIA: неверный UTF-16".into())
}
unsafe fn equal_range(a: &IUIAutomationTextRange, b: &IUIAutomationTextRange) -> Res<bool> {
    Ok(unsafe {
        a.CompareEndpoints(
            TextPatternRangeEndpoint_Start,
            b,
            TextPatternRangeEndpoint_Start,
        )
    }
    .map_err(err)?
        == 0
        && unsafe {
            a.CompareEndpoints(
                TextPatternRangeEndpoint_End,
                b,
                TextPatternRangeEndpoint_End,
            )
        }
        .map_err(err)?
            == 0)
}
unsafe fn one_selection(f: &Focus) -> Res<IUIAutomationTextRange> {
    let arr = unsafe { f.pattern.GetSelection() }.map_err(err)?;
    require(
        unsafe { arr.Length() }.map_err(err)? == 1,
        "UIA: множественное выделение",
    )?;
    unsafe { arr.GetElement(0) }.map_err(err)
}
unsafe fn active_caret(f: &Focus) -> Res<IUIAutomationTextRange> {
    let sel = unsafe { one_selection(f) }?;
    require(
        unsafe {
            sel.CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                &sel,
                TextPatternRangeEndpoint_End,
            )
        }
        .map_err(err)?
            == 0,
        "UIA: выделение не пустое",
    )?;
    if let Some(p) = &f.pattern2 {
        let mut active = BOOL(0);
        let r = unsafe { p.GetCaretRange(&mut active) }.map_err(err)?;
        require(
            active.as_bool() && unsafe { equal_range(&r, &sel) }?,
            "UIA: каретка не активна",
        )?;
        Ok(r)
    } else {
        // Only a collapsed, focused selection is used by final_snapshot;
        // every live/selection path requires TextPattern2.
        Ok(sel)
    }
}
unsafe fn document(ui: &IUIAutomation2, f: &Focus) -> Res<IUIAutomationTextRange> {
    let doc = unsafe { f.pattern.DocumentRange() }.map_err(err)?;
    let enclosed = unsafe { doc.GetEnclosingElement() }.map_err(err)?;
    require(
        unsafe { ui.CompareElements(&enclosed, &f.el) }
            .map_err(err)?
            .as_bool(),
        "UIA: диапазон не ограничен полем",
    )?;
    // ReadOnly must be positively false (not missing, mixed, or unknown).
    // If ValuePattern exists, demand agreement with TextPattern too.
    if let Ok(p) = unsafe { f.el.GetCurrentPattern(UIA_ValuePatternId) } {
        if let Ok(v) = p.cast::<IUIAutomationValuePattern>() {
            require(
                !unsafe { v.CurrentIsReadOnly() }.map_err(err)?.as_bool(),
                "UIA: только чтение",
            )?;
            let text = unsafe { get_text(&doc) }?;
            let value = unsafe { v.CurrentValue() }.map_err(err)?;
            require(
                value.as_wide().len() <= MAX_TEXT,
                "UIA: поле слишком длинное",
            )?;
            require(
                String::from_utf16(value.as_wide()).ok().as_ref() == Some(&text),
                "UIA: ValuePattern расходится с TextPattern",
            )?;
            return Ok(doc);
        }
    }
    let readonly = unsafe { doc.GetAttributeValue(UIA_IsReadOnlyAttributeId) }.map_err(err)?;
    require(
        readonly == VARIANT::from(false),
        "UIA: редактируемость не подтверждена",
    )?;
    Ok(doc)
}
unsafe fn text_parts(
    doc: &IUIAutomationTextRange,
    r: &IUIAutomationTextRange,
) -> Res<(String, String, String)> {
    require(
        unsafe {
            doc.CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                r,
                TextPatternRangeEndpoint_Start,
            )
        }
        .map_err(err)?
            <= 0
            && unsafe {
                doc.CompareEndpoints(
                    TextPatternRangeEndpoint_End,
                    r,
                    TextPatternRangeEndpoint_End,
                )
            }
            .map_err(err)?
                >= 0,
        "UIA: диапазон вне поля",
    )?;
    let start = unsafe { doc.Clone() }.map_err(err)?;
    let end = unsafe { doc.Clone() }.map_err(err)?;
    unsafe {
        start
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                r,
                TextPatternRangeEndpoint_Start,
            )
            .map_err(err)?;
        end.MoveEndpointByRange(
            TextPatternRangeEndpoint_Start,
            r,
            TextPatternRangeEndpoint_End,
        )
        .map_err(err)?;
    }
    let before = unsafe { get_text(&start) }?;
    let mid = unsafe { get_text(r) }?;
    let after = unsafe { get_text(&end) }?;
    let full = unsafe { get_text(doc) }?;
    require(
        format!("{before}{mid}{after}") == full,
        "UIA: неполный или нестабильный текст",
    )?;
    Ok((before, mid, after))
}
unsafe fn snap(ui: &IUIAutomation2, hwnd: isize, live: bool) -> Res<Snapshot> {
    let f = unsafe { focused(ui, hwnd, live) }?;
    let doc = unsafe { document(ui, &f) }?;
    let r = unsafe { active_caret(&f) }?;
    let (before, mid, after) = unsafe { text_parts(&doc, &r) }?;
    require(mid.is_empty(), "UIA: выделение не пустое")?;
    let f2 = unsafe { focused(ui, hwnd, live) }?;
    require(
        f.id == f2.id
            && f.pid == f2.pid
            && unsafe { ui.CompareElements(&f.el, &f2.el) }
                .map_err(err)?
                .as_bool(),
        "UIA: элемент изменился",
    )?;
    let doc2 = unsafe { document(ui, &f2) }?;
    let r2 = unsafe { active_caret(&f2) }?;
    require(
        unsafe { text_parts(&doc2, &r2) }? == (before.clone(), String::new(), after.clone())
            && foreground(hwnd),
        "UIA: поле изменилось",
    )?;
    Ok(Snapshot {
        runtime_id: f.id,
        process_id: f.pid,
        text: format!("{before}{after}"),
        before,
        after,
    })
}
unsafe fn select(
    ui: &IUIAutomation2,
    hwnd: isize,
    base: &Snapshot,
    count: usize,
    deadline: Instant,
) -> Res<()> {
    require(count > 0 && count <= MAX_TEXT, "UIA: неверная длина хвоста")?;
    require(
        unsafe { snap(ui, hwnd, true) }? == *base,
        "UIA: поле изменилось",
    )?;
    let f = unsafe { focused(ui, hwnd, true) }?;
    require(
        f.id == base.runtime_id && f.pid == base.process_id,
        "UIA: элемент изменился",
    )?;
    let doc = unsafe { document(ui, &f) }?;
    let caret = unsafe { active_caret(&f) }?;
    let (before, mid, after) = unsafe { text_parts(&doc, &caret) }?;
    require(
        before == base.before && mid.is_empty() && after == base.after,
        "UIA: каретка изменилась",
    )?;
    let units: Vec<u16> = base.before.encode_utf16().collect();
    require(count <= units.len(), "UIA: хвост вне текста")?;
    let left =
        String::from_utf16(&units[..units.len() - count]).map_err(|_| "UIA: разорванный UTF-16")?;
    let suffix =
        String::from_utf16(&units[units.len() - count..]).map_err(|_| "UIA: разорванный UTF-16")?;
    let range = unsafe { caret.Clone() }.map_err(err)?;
    // UIA Character units can differ from UTF-16. Verify exact resulting
    // range before invoking Select rather than trust the moved count.
    let chars = suffix.chars().count() as i32;
    unsafe { range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -chars) }
        .map_err(err)?;
    let expected = (left, suffix, base.after.clone());
    require(
        unsafe { text_parts(&doc, &range) }? == expected,
        "UIA: границы хвоста неоднозначны",
    )?;
    let f2 = unsafe { focused(ui, hwnd, true) }?;
    require(
        f2.id == f.id
            && f2.pid == f.pid
            && unsafe { ui.CompareElements(&f.el, &f2.el) }
                .map_err(err)?
                .as_bool(),
        "UIA: фокус изменился",
    )?;
    let caret2 = unsafe { active_caret(&f2) }?;
    let doc2 = unsafe { document(ui, &f2) }?;
    require(
        unsafe { text_parts(&doc2, &caret2) }?
            == (base.before.clone(), String::new(), base.after.clone())
            && unsafe { text_parts(&doc2, &range) }? == expected
            && foreground(hwnd)
            && Instant::now() < deadline,
        "UIA: поле изменилось или операция просрочена",
    )?;
    // Do not invoke SetFocus. On failure after Select the caller invalidates
    // live state and avoids auto final insert. No mutation retry.
    unsafe { range.Select() }.map_err(err)?;
    let f3 = unsafe { focused(ui, hwnd, true) }?;
    require(
        f3.id == f.id && f3.pid == f.pid,
        "UIA: фокус изменился после выделения",
    )?;
    let doc3 = unsafe { document(ui, &f3) }?;
    let sel = unsafe { one_selection(&f3) }?;
    require(
        unsafe { text_parts(&doc3, &sel) }? == expected && foreground(hwnd),
        "UIA: выделение не подтверждено",
    )
}
enum Work {
    Read(isize, bool, Instant, mpsc::Sender<Res<Snapshot>>),
    Select(isize, Snapshot, usize, Instant, mpsc::Sender<Res<()>>),
}
static WORKER: OnceLock<SyncSender<Work>> = OnceLock::new();
fn worker() -> &'static SyncSender<Work> {
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(0);
        std::thread::spawn(move || {
            // One MTA per dedicated worker, no cross-thread COM handles.
            let ui = unsafe { automation() };
            for work in rx {
                match work {
                    Work::Read(hwnd, live, deadline, tx) => {
                        let res = match &ui {
                            Ok((ui, _)) if Instant::now() < deadline => unsafe {
                                snap(ui, hwnd, live)
                            },
                            _ => Err("UIA: недоступно".into()),
                        };
                        let _ = tx.send(res);
                    }
                    Work::Select(hwnd, base, count, deadline, tx) => {
                        let res = match &ui {
                            Ok((ui, _)) if Instant::now() < deadline => unsafe {
                                select(ui, hwnd, &base, count, deadline)
                            },
                            _ => Err("UIA: недоступно".into()),
                        };
                        let _ = tx.send(res);
                    }
                }
            }
        });
        tx
    })
}
pub fn snapshot(expected_hwnd: isize) -> Res<Snapshot> {
    read_snapshot(expected_hwnd, true)
}
pub fn final_snapshot(expected_hwnd: isize) -> Res<Snapshot> {
    read_snapshot(expected_hwnd, false)
}
fn read_snapshot(expected_hwnd: isize, live: bool) -> Res<Snapshot> {
    let (tx, rx) = mpsc::channel();
    let deadline = Instant::now() + READ_TIMEOUT;
    // Allow worker startup a short bounded interval. A stalled provider does
    // not cause additional workers or accumulation of queued requests.
    let mut work = Work::Read(expected_hwnd, live, deadline, tx);
    loop {
        match worker().try_send(work) {
            Ok(()) => break,
            Err(TrySendError::Full(w)) if Instant::now() < deadline => {
                work = w;
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => return Err("UIA: провайдер занят".into()),
        }
    }
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| "UIA: время чтения истекло".to_string())?
}
pub fn select_suffix(hwnd: isize, base: &Snapshot, count: usize) -> Res<()> {
    let (tx, rx) = mpsc::channel();
    let deadline = Instant::now() + READ_TIMEOUT;
    // No queue. Wait for mutation confirmation; never detach/timeout a pending
    // Select call (would permit a stale selection to arrive after final input).
    let until = Instant::now() + Duration::from_millis(45);
    let mut work = Work::Select(hwnd, base.clone(), count, deadline, tx);
    loop {
        match worker().try_send(work) {
            Ok(()) => break,
            Err(TrySendError::Full(w)) if Instant::now() < until => {
                work = w;
                std::thread::sleep(Duration::from_millis(2));
            }
            _ => return Err("UIA: провайдер занят".into()),
        }
    }
    rx.recv()
        .map_err(|_| "UIA: выделение неизвестно".to_string())?
}
