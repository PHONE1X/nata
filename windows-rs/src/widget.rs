//! Clickable Windows status overlay. Lives on the existing tray
//! message-pump thread; no dependency on the main viewport and, in particular, no focus transfer.
use std::{
    marker::PhantomData,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const WIDTH: i32 = 360;
const SHORT: i32 = 42;
const TALL: i32 = 116;
const MARGIN: i32 = 24;
const ALPHA: u8 = 236;
const BG: u32 = 0x00291F19; // COLORREF: BGR
const BODY: u32 = 0x00E8E8E8;
const TITLE: u32 = 0x00D6E462;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn label(s: &str, limit: usize) -> Vec<u16> {
    // Limit the paint cost and avoid control characters in user-provided text.
    let mut cleaned: String = s
        .chars()
        .take(limit)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if s.chars().nth(limit).is_some() {
        cleaned.push('…');
    }
    wide(&cleaned)
}

struct Labels {
    title: Vec<u16>,
    text: Vec<u16>,
    pressed: bool,
    clicked: bool,
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // WM_NCCREATE stores a pointer to a Box owned by Widget. No message frees
    // this pointer; Drop destroys the HWND before freeing the Box.
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = &*(lp as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                return 1;
            }
            WM_NCHITTEST => return HTCLIENT as LRESULT,
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CANCELMODE => {
                let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Labels;
                if let Some(data) = p.as_mut() {
                    if msg == WM_LBUTTONUP && data.pressed {
                        data.clicked = true;
                    }
                    data.pressed = msg == WM_LBUTTONDOWN;
                }
                return 0;
            }
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => return 1, // paint fills the entire client area
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    let mut area: RECT = zeroed();
                    GetClientRect(hwnd, &mut area);
                    let brush = CreateSolidBrush(BG);
                    if !brush.is_null() {
                        FillRect(dc, &area, brush);
                        DeleteObject(brush);
                    }
                    let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Labels;
                    if let Some(data) = data.as_ref() {
                        let font = GetStockObject(DEFAULT_GUI_FONT);
                        let old = SelectObject(dc, font);
                        SetBkMode(dc, TRANSPARENT as i32);
                        SetTextColor(dc, TITLE);
                        let mut title_area = RECT {
                            left: 13,
                            top: 10,
                            right: area.right - 13,
                            bottom: 34,
                        };
                        DrawTextW(
                            dc,
                            data.title.as_ptr(),
                            -1,
                            &mut title_area,
                            DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        if data.text.len() > 1 {
                            SetTextColor(dc, BODY);
                            let mut body_area = RECT {
                                left: 13,
                                top: 36,
                                right: area.right - 13,
                                bottom: area.bottom - 8,
                            };
                            DrawTextW(
                                dc,
                                data.text.as_ptr(),
                                -1,
                                &mut body_area,
                                DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                        }
                        if !old.is_null() {
                            SelectObject(dc, old);
                        }
                    }
                }
                EndPaint(hwnd, &ps);
                return 0;
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

pub struct Widget {
    hwnd: HWND,
    labels: *mut Labels,
    visible: bool,
    position: Option<(i32, i32, i32, i32)>,
    // HWND must be manipulated on the thread that created it.
    _same_thread: PhantomData<Rc<()>>,
}

impl Widget {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let instance = GetModuleHandleW(null());
            if instance.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let class_name = wide("NataStatusNonActivatingOverlayV1");
            let mut wc: WNDCLASSW = zeroed();
            wc.lpfnWndProc = Some(wnd_proc);
            wc.hCursor = LoadCursorW(null_mut(), IDC_HAND);
            wc.hInstance = instance;
            wc.lpszClassName = class_name.as_ptr();
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let labels = Box::into_raw(Box::new(Labels {
                title: wide("Готово"),
                text: vec![0],
                pressed: false,
                clicked: false,
            }));
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                class_name.as_ptr(),
                wide("ДиктоКлик: диктовка").as_ptr(),
                WS_POPUP,
                0,
                0,
                WIDTH,
                SHORT,
                null_mut(),
                null_mut(),
                instance,
                labels.cast(),
            );
            if hwnd.is_null() {
                let error = std::io::Error::last_os_error().to_string();
                drop(Box::from_raw(labels));
                return Err(error);
            }
            if SetLayeredWindowAttributes(hwnd, 0, ALPHA, LWA_ALPHA) == 0 {
                let error = std::io::Error::last_os_error().to_string();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DestroyWindow(hwnd);
                drop(Box::from_raw(labels));
                return Err(error);
            }
            Ok(Self {
                hwnd,
                labels,
                visible: false,
                position: None,
                _same_thread: PhantomData,
            })
        }
    }

    pub fn clicked(&mut self) -> bool {
        unsafe { std::mem::take(&mut (*self.labels).clicked) && self.visible }
    }
    pub fn update(&mut self, visible: bool, title: &str, text: &str) {
        unsafe {
            if !visible {
                if self.visible {
                    ShowWindow(self.hwnd, SW_HIDE);
                    self.visible = false;
                    (*self.labels).pressed = false;
                    (*self.labels).clicked = false;
                    self.position = None;
                }
                return;
            }

            let next_title = label(
                match title {
                    "Готово" => "ДиктоКлик    ·    Начать диктовку",
                    "● Запись" => "Идёт запись    ·    Остановить и вставить",
                    _ => title,
                },
                80,
            );
            let next_text = label(text, 220);
            // End the mutable borrow before Win32 calls that may synchronously paint.
            let (changed, has_text) = {
                let labels = &mut *self.labels;
                let changed = labels.title != next_title || labels.text != next_text;
                if changed {
                    labels.title = next_title;
                    labels.text = next_text;
                }
                (changed, labels.text.len() > 1)
            };

            // Place in the working area of the foreground monitor; do not
            // steal focus (even if it belongs to a different process).
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                // A monitor can vanish during display reconfiguration.
                if self.visible {
                    ShowWindow(self.hwnd, SW_HIDE);
                    self.visible = false;
                }
                self.position = None;
                return;
            }
            let r = info.rcWork;
            let width = WIDTH.min(r.right.saturating_sub(r.left)).max(1);
            let height = (if has_text { TALL } else { SHORT })
                .min(r.bottom.saturating_sub(r.top))
                .max(1);
            let x = (r.right - width - MARGIN).max(r.left);
            let y = (r.top + MARGIN).min(r.bottom - height);
            let next = (x, y, width, height);
            if !self.visible || self.position != Some(next) {
                if SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                ) == 0
                {
                    self.position = None;
                    self.visible = false;
                    ShowWindow(self.hwnd, SW_HIDE);
                    return;
                }
                self.position = Some(next);
                self.visible = true;
            }
            if changed {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }
}

impl Drop for Widget {
    fn drop(&mut self) {
        unsafe {
            // Clear userdata first even in case the destructor unexpectedly
            // fails; the window must never dereference a released Box.
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.labels));
        }
    }
}

/// Separate draggable non-activating microphone button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MicPhase {
    Ready,
    Recording,
    Processing,
}
struct MicData {
    phase: MicPhase,
    drag: Option<(POINT, RECT, bool)>,
    released: bool,
}
pub enum FloatingAction {
    Click,
    Moved(i32, i32),
}
const MIC_W: i32 = 180;
const MIC_H: i32 = 50;
unsafe extern "system" fn mic_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MicData;
        match msg {
            WM_NCCREATE => {
                let cs = &*(lp as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                return 1;
            }
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => return 1,
            WM_LBUTTONDOWN => {
                let mut point: POINT = zeroed();
                let mut rect: RECT = zeroed();
                if GetCursorPos(&mut point) != 0 && GetWindowRect(hwnd, &mut rect) != 0 {
                    if let Some(d) = data.as_mut() {
                        d.drag = Some((point, rect, false));
                        d.released = false;
                    }
                }
                return 0;
            }
            WM_LBUTTONUP => {
                if let Some(d) = data.as_mut() {
                    d.released = true;
                }
                return 0;
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    let mut area: RECT = zeroed();
                    GetClientRect(hwnd, &mut area);
                    let phase = data.as_ref().map(|d| d.phase).unwrap_or(MicPhase::Ready);
                    let (bg, title) = match phase {
                        MicPhase::Ready => (0x00D6E462, "● Диктовать"),
                        MicPhase::Recording => (0x007A83FF, "■ Стоп"),
                        MicPhase::Processing => (0x00605032, "… Распознавание"),
                    };
                    let brush = CreateSolidBrush(bg);
                    if !brush.is_null() {
                        FillRect(dc, &area, brush);
                        DeleteObject(brush);
                    }
                    let font = GetStockObject(DEFAULT_GUI_FONT);
                    let old = SelectObject(dc, font);
                    SetBkMode(dc, TRANSPARENT as i32);
                    SetTextColor(
                        dc,
                        if phase == MicPhase::Processing {
                            0x00ffffff
                        } else {
                            0x002E2110
                        },
                    );
                    DrawTextW(
                        dc,
                        wide(title).as_ptr(),
                        -1,
                        &mut area,
                        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
                    );
                    if !old.is_null() {
                        SelectObject(dc, old);
                    }
                }
                EndPaint(hwnd, &ps);
                return 0;
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
pub struct Floating {
    hwnd: HWND,
    data: *mut MicData,
    _same_thread: PhantomData<Rc<()>>,
}
impl Floating {
    pub fn new(pos: Option<(i32, i32)>) -> Result<Self, String> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("NataMicNonActivatingV1");
            let mut wc: WNDCLASSW = zeroed();
            wc.lpfnWndProc = Some(mic_proc);
            wc.hCursor = LoadCursorW(null_mut(), IDC_HAND);
            wc.lpszClassName = class.as_ptr();
            wc.hInstance = instance;
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let data = Box::into_raw(Box::new(MicData {
                phase: MicPhase::Ready,
                drag: None,
                released: false,
            }));
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                class.as_ptr(),
                wide("ДиктоКлик: микрофон").as_ptr(),
                WS_POPUP,
                0,
                0,
                MIC_W,
                MIC_H,
                null_mut(),
                null_mut(),
                instance,
                data.cast(),
            );
            if hwnd.is_null() {
                drop(Box::from_raw(data));
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut this = Self {
                hwnd,
                data,
                _same_thread: PhantomData,
            };
            if SetLayeredWindowAttributes(hwnd, 0, 244, LWA_ALPHA) == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            this.reposition(pos)?;
            Ok(this)
        }
    }
    fn place(&self, x: i32, y: i32) -> Result<(), String> {
        unsafe {
            let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(m, &mut info) == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let r = info.rcWork;
            let (x, y) = nata_windows::indicator::clamp_position(
                x,
                y,
                MIC_W,
                MIC_H,
                [r.left, r.top, r.right, r.bottom],
            );
            if SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                MIC_W,
                MIC_H,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            ) == 0
                || IsWindowVisible(self.hwnd) == 0
            {
                return Err(format!(
                    "Не удалось показать кнопку: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        }
    }
    pub fn reposition(&mut self, pos: Option<(i32, i32)>) -> Result<(), String> {
        let default = unsafe {
            let m = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(m, &mut info) == 0 {
                (24, 24)
            } else {
                (
                    info.rcWork.right - MIC_W - 24,
                    info.rcWork.bottom - MIC_H - 24,
                )
            }
        };
        let (x, y) = pos.unwrap_or(default);
        self.place(x, y)
    }
    pub fn phase(&mut self, tip: &str) {
        let phase = if tip.contains("запись") {
            MicPhase::Recording
        } else if tip.contains("распознавание") {
            MicPhase::Processing
        } else {
            MicPhase::Ready
        };
        unsafe {
            if (*self.data).phase != phase {
                (*self.data).phase = phase;
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }
    /// Poll global mouse release while dragging; background windows do not own
    /// reliable capture across other apps. No SetFocus or foreground activation.
    pub fn poll(&mut self) -> Option<FloatingAction> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
        unsafe {
            let (initial, rect, mut moved) = (*self.data).drag?;
            let mut now: POINT = zeroed();
            if GetCursorPos(&mut now) == 0 {
                return None;
            }
            let dx = now.x.saturating_sub(initial.x);
            let dy = now.y.saturating_sub(initial.y);
            moved |= dx.unsigned_abs() > 4 || dy.unsigned_abs() > 4;
            if moved {
                let _ = self.place(rect.left.saturating_add(dx), rect.top.saturating_add(dy));
            }
            let released = (*self.data).released || GetAsyncKeyState(VK_LBUTTON as i32) >= 0;
            if !released {
                (*self.data).drag = Some((initial, rect, moved));
                return None;
            }
            (*self.data).drag = None;
            (*self.data).released = false;
            if moved {
                let mut r: RECT = zeroed();
                if GetWindowRect(self.hwnd, &mut r) != 0 {
                    return Some(FloatingAction::Moved(r.left, r.top));
                }
            } else if (*self.data).phase != MicPhase::Processing {
                return Some(FloatingAction::Click);
            }
            None
        }
    }
}
impl Drop for Floating {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.data));
        }
    }
}
