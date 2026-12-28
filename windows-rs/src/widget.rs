//! Noninteractive Windows status overlay. Lives on the existing tray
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
const BG: u32 = 0x00242120; // COLORREF: BGR
const BODY: u32 = 0x00E8E8E8;
const TITLE: u32 = 0x00CDE9A4;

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
            WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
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
            wc.hInstance = instance;
            wc.lpszClassName = class_name.as_ptr();
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let labels = Box::into_raw(Box::new(Labels {
                title: wide("Готово"),
                text: vec![0],
            }));
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                class_name.as_ptr(),
                wide("Nata: состояние").as_ptr(),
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

    pub fn update(&mut self, visible: bool, title: &str, text: &str) {
        unsafe {
            if !visible {
                if self.visible {
                    ShowWindow(self.hwnd, SW_HIDE);
                    self.visible = false;
                    self.position = None;
                }
                return;
            }

            let next_title = label(title, 80);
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
