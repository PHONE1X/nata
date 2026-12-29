use anyhow::{Context, Result, bail};
use std::{
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::Credentials::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, GetCurrentProcessId},
    },
    UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
use zeroize::Zeroizing;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn show_main_window() {
    unsafe {
        let w = FindWindowW(null(), wide("Nata · Диктовка").as_ptr());
        if !w.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            if pid == GetCurrentProcessId() {
                ShowWindow(w, SW_RESTORE);
                ShowWindow(w, SW_SHOW);
                SetForegroundWindow(w);
            }
        }
    }
}
pub fn alert(s: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(s).as_ptr(),
            wide("Nata").as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
pub struct Instance(HANDLE);
impl Instance {
    pub fn new() -> Result<Self> {
        unsafe {
            let h = CreateMutexW(
                null(),
                0,
                wide("Local\\NataWindowsDictation_27DA5F7A").as_ptr(),
            );
            if h.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                bail!("Nata уже запущена. Откройте настройки через значок в трее.")
            }
            Ok(Self(h))
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Provider {
    Router,
    Google,
}
impl Provider {
    fn id(self) -> &'static str {
        match self {
            Self::Router => "Nata/OpenRouter",
            Self::Google => "Nata/GoogleAIStudio",
        }
    }
}
pub fn write_key(p: Provider, key: &str) -> Result<()> {
    if key.trim().is_empty()
        || key.len() > 2000
        || key
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        bail!("Некорректный ключ")
    }
    let mut target = wide(p.id());
    let mut c: CREDENTIALW = unsafe { zeroed() };
    c.Type = CRED_TYPE_GENERIC;
    c.Persist = CRED_PERSIST_LOCAL_MACHINE;
    c.TargetName = target.as_mut_ptr();
    c.CredentialBlob = key.as_ptr() as *mut u8;
    c.CredentialBlobSize = key.len() as u32;
    if unsafe { CredWriteW(&c, 0) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
pub fn read_key(p: Provider) -> Result<Zeroizing<String>> {
    unsafe {
        let mut c = null_mut();
        if CredReadW(wide(p.id()).as_ptr(), CRED_TYPE_GENERIC, 0, &mut c) == 0 {
            bail!("Ключ {:?} не найден в диспетчере учётных данных Windows", p)
        }
        let result = if (*c).CredentialBlob.is_null() || (*c).CredentialBlobSize == 0 {
            Err(anyhow::anyhow!("Пустой ключ"))
        } else {
            std::str::from_utf8(std::slice::from_raw_parts(
                (*c).CredentialBlob,
                (*c).CredentialBlobSize as usize,
            ))
            .map(|k| Zeroizing::new(k.to_owned()))
            .map_err(Into::into)
        };
        CredFree(c.cast());
        result
    }
}
pub fn delete_key(p: Provider) -> Result<()> {
    unsafe {
        if CredDeleteW(wide(p.id()).as_ptr(), CRED_TYPE_GENERIC, 0) == 0
            && GetLastError() != ERROR_NOT_FOUND
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub fn autostart_status() -> bool {
    use winreg::{RegKey, enums::*};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>("NataDictation"))
        .is_ok()
}
pub fn autostart(on: bool) -> Result<()> {
    use winreg::{RegKey, enums::*};
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
    if on {
        let exe = std::env::current_exe()?;
        let p = exe.to_str().context("Путь к EXE не Unicode")?;
        k.set_value("NataDictation", &format!("\"{p}\" --tray"))?
    } else if let Err(e) = k.delete_value("NataDictation") {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e.into());
        }
    }
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    win: isize,
    focus: isize,
    pid: u32,
}
impl Target {
    pub(crate) fn hwnd(self) -> isize {
        self.win
    }
    pub(crate) fn matches_focus(self, win: HWND, focus: HWND, pid: u32) -> bool {
        self.win == win as isize && self.focus == focus as isize && self.pid == pid
    }
}
pub fn target() -> Option<Target> {
    unsafe {
        let win = GetForegroundWindow();
        if win.is_null() {
            return None;
        }
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(win, &mut pid);
        if tid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let mut info: GUITHREADINFO = zeroed();
        info.cbSize = size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut info) == 0 || info.hwndFocus.is_null() {
            return None;
        }
        // A native Edit/RichEdit password or read-only field is never an auto-input target.
        // Browser widgets may share one HWND; this does not detect browser password fields.
        let mut cls = [0u16; 64];
        let n = GetClassNameW(info.hwndFocus, cls.as_mut_ptr(), cls.len() as i32);
        if n > 0 {
            let name = String::from_utf16_lossy(&cls[..n as usize]).to_ascii_lowercase();
            if (name == "edit" || name.starts_with("richedit"))
                && (GetWindowLongPtrW(info.hwndFocus, GWL_STYLE) & (0x20 | 0x800)) != 0
            {
                return None;
            }
        }
        Some(Target {
            win: win as isize,
            focus: info.hwndFocus as isize,
            pid,
        })
    }
}
/// Запоминает последнее внешнее активное окно (не Nata). Нужно кнопке
/// микрофона в окне настроек и меню трея: сам клик делает активной Nata, а
/// диктовать нужно в окно, которое было на переднем плане до клика.
pub fn start_last_target_tracker() -> Arc<Mutex<Option<Target>>> {
    let initial = target();
    let shared = Arc::new(Mutex::new(initial));
    let out = shared.clone();
    thread::spawn(move || loop {
        if let Some(t) = target() {
            if let Ok(mut g) = out.lock() {
                *g = Some(t);
            }
        }
        thread::sleep(Duration::from_millis(100));
    });
    shared
}

/// Возвращает фокус в сохранённое целевое окно после клика мышью по Nata.
/// Только для явного mouse-переключения; горячая клавиша по-прежнему не
/// переключает окна. true — окно активно и фокус восстановлен.
pub fn focus_target(t: Target) -> bool {
    unsafe {
        let w = t.win as HWND;
        if IsWindow(w) == 0 {
            return false;
        }
        if IsIconic(w) != 0 {
            ShowWindow(w, SW_RESTORE);
        }
        SetForegroundWindow(w);
    }
    let until = Instant::now() + Duration::from_millis(900);
    while Instant::now() < until {
        if target() == Some(t) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    target() == Some(t)
}

pub fn type_text(expected: Option<Target>, text: &str) -> Result<()> {
    let t = expected.context("Исходное поле недоступно; текст остался в «Обзоре»")?;
    let until = Instant::now() + Duration::from_secs(2);
    while unsafe {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .iter()
            .any(|k| GetAsyncKeyState(*k as i32) < 0)
    } {
        if Instant::now() > until {
            bail!("Модификатор удерживается: вставка отменена")
        }
        thread::sleep(Duration::from_millis(25))
    }
    // No clipboard, no virtual Enter/Tab and no switching the foreground window.
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let utf: Vec<_> = clean.encode_utf16().collect();
    for part in utf.chunks(64) {
        if target() != Some(t) {
            bail!("Фокус изменился: автоматический ввод остановлен. Полный текст в «Обзоре».")
        }
        let mut ins = Vec::with_capacity(part.len() * 2);
        for &u in part {
            for flag in [0, KEYEVENTF_KEYUP] {
                ins.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: u,
                            dwFlags: KEYEVENTF_UNICODE | flag,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
        }
        if unsafe { SendInput(ins.len() as u32, ins.as_ptr(), size_of::<INPUT>() as i32) }
            != ins.len() as u32
        {
            bail!(
                "Windows не приняла весь текст (возможно, повышенные права/UIPI). Текст есть в «Обзоре»."
            )
        }
    }
    Ok(())
}
pub enum TrayEvent {
    Toggle(Option<Target>, Instant),
    /// Кнопка микрофона мышью: цель ищется как текущее внешнее окно или
    /// последнее внешнее окно до фокуса Nata.
    MouseToggle,
    Show,
    ToggleWidget,
    Quit,
    Notice(String),
}
enum Command {
    Tip(String),
    Bind(String, Sender<Result<(), String>>),
    Exit,
}
pub struct Tray(Sender<Command>);
impl Tray {
    pub fn tip(&self, s: &str) {
        let _ = self.0.send(Command::Tip(s.into()));
    }
    pub fn bind(&self, s: &str) -> Result<()> {
        let (a, b) = mpsc::channel();
        self.0.send(Command::Bind(s.into(), a))?;
        b.recv_timeout(Duration::from_secs(2))?
            .map_err(anyhow::Error::msg)
    }
    pub fn exit(&self) {
        let _ = self.0.send(Command::Exit);
    }
}
unsafe extern "system" fn wnd(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(w, m, a, b) }
}
unsafe fn icon(w: HWND, s: &str, record: bool) -> NOTIFYICONDATAW {
    unsafe {
        let mut n: NOTIFYICONDATAW = zeroed();
        n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = w;
        n.uID = 1;
        n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        n.uCallbackMessage = WM_APP + 10;
        n.hIcon = LoadIconW(
            null_mut(),
            if record { IDI_WARNING } else { IDI_APPLICATION },
        );
        let text: Vec<u16> = s.encode_utf16().take(126).collect();
        n.szTip[..text.len()].copy_from_slice(&text);
        n
    }
}
unsafe fn bind(w: HWND, id: i32, key: &str) -> Result<()> {
    let (m, k) = nata_windows::core::parse_hotkey(key)?;
    if unsafe { RegisterHotKey(w, id, m | MOD_NOREPEAT, k) } == 0 {
        bail!(
            "Хоткей {key} недоступен: {}",
            std::io::Error::last_os_error()
        )
    }
    Ok(())
}
// Render on the tray message-pump thread, independent of the hidden eframe viewport.
pub type OverlaySnapshot = (bool, bool, &'static str, String);
pub fn tray(
    key: String,
    events: Sender<TrayEvent>,
    overlay: impl Fn() -> Option<OverlaySnapshot> + Send + 'static,
) -> Result<Tray> {
    let (tx, rx) = mpsc::channel();
    let (started, ack) = mpsc::channel();
    thread::spawn(move || {
        let r = unsafe { pump(key, rx, &events, &started, overlay) };
        if let Err(e) = r {
            let msg = format!("Трей: {e:#}");
            let _ = started.send(Err(msg.clone()));
            let _ = events.send(TrayEvent::Notice(msg));
        }
    });
    ack.recv_timeout(Duration::from_secs(4))?
        .map_err(anyhow::Error::msg)?;
    Ok(Tray(tx))
}
unsafe fn pump(
    mut key: String,
    rx: Receiver<Command>,
    events: &Sender<TrayEvent>,
    started: &Sender<Result<(), String>>,
    overlay: impl Fn() -> Option<OverlaySnapshot>,
) -> Result<()> {
    unsafe {
        let cname = wide("NataNotificationHost");
        let h = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.hInstance = h;
        wc.lpszClassName = cname.as_ptr();
        wc.lpfnWndProc = Some(wnd);
        if RegisterClassW(&wc) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let w = CreateWindowExW(
            0,
            cname.as_ptr(),
            cname.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            h,
            null(),
        );
        if w.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut tip = String::from("Nata • готова");
        let mut n = icon(w, &tip, false);
        if Shell_NotifyIconW(NIM_ADD, &n) == 0 {
            DestroyWindow(w);
            bail!("Не удалось создать значок уведомлений")
        }
        let img = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let mut id = 1;
        let mut bound = match bind(w, id, &key) {
            Ok(()) => true,
            Err(e) => {
                let _ = events.send(TrayEvent::Notice(e.to_string()));
                false
            }
        };
        let _ = started.send(Ok(()));
        let mut indicator: Option<crate::widget::Widget> = None;
        let mut indicator_failed = false;
        let mut widget_enabled = false;
        let mut previous: Option<OverlaySnapshot> = None;
        'main: loop {
            if let Some(snap) = overlay() {
                widget_enabled = snap.0;
                if !snap.0 {
                    indicator.take();
                    indicator_failed = false;
                } else if snap.1 && indicator.is_none() && !indicator_failed {
                    match crate::widget::Widget::new() {
                        Ok(w) => indicator = Some(w),
                        Err(e) => {
                            indicator_failed = true;
                            let _ =
                                events.send(TrayEvent::Notice(format!("Виджет недоступен: {e}")));
                        }
                    }
                }
                if previous.as_ref() != Some(&snap) {
                    if let Some(w) = indicator.as_mut() {
                        w.update(snap.1, snap.2, &snap.3);
                    }
                    previous = Some(snap);
                }
            }
            loop {
                match rx.try_recv() {
                    Ok(Command::Exit) | Err(mpsc::TryRecvError::Disconnected) => break 'main,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Ok(Command::Tip(s)) => {
                        tip = s;
                        n = icon(w, &tip, tip.contains("запись"));
                        Shell_NotifyIconW(NIM_MODIFY, &n);
                    }
                    Ok(Command::Bind(new, reply)) => {
                        if new.eq_ignore_ascii_case(&key) && bound {
                            let _ = reply.send(Ok(()));
                            continue;
                        }
                        let next = 3 - id;
                        let res = bind(w, next, &new);
                        if res.is_ok() {
                            if bound {
                                UnregisterHotKey(w, id);
                            }
                            id = next;
                            bound = true;
                            key = new;
                        }
                        let _ = reply.send(res.map_err(|e| e.to_string()));
                    }
                }
            }
            let mut msg: MSG = zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_HOTKEY && msg.wParam == id as usize {
                    let _ = events.send(TrayEvent::Toggle(target(), Instant::now()));
                } else if img != 0 && msg.message == img {
                    Shell_NotifyIconW(NIM_ADD, &n);
                } else if msg.message == WM_APP + 10 {
                    match msg.lParam as u32 {
                        WM_LBUTTONUP => {
                            let _ = events.send(TrayEvent::Show);
                        }
                        WM_RBUTTONUP => {
                            let menu = CreatePopupMenu();
                            if !menu.is_null() {
                                AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    4,
                                    wide("Начать / остановить диктовку").as_ptr(),
                                );
                                AppendMenuW(menu, MF_STRING, 1, wide("Настройки Nata").as_ptr());
                                AppendMenuW(
                                    menu,
                                    MF_STRING | if widget_enabled { MF_CHECKED } else { 0 },
                                    3,
                                    wide("Показывать виджет").as_ptr(),
                                );
                                AppendMenuW(menu, MF_STRING, 2, wide("Выход").as_ptr());
                                let mut p: POINT = zeroed();
                                GetCursorPos(&mut p);
                                SetForegroundWindow(w);
                                let opt = TrackPopupMenu(
                                    menu,
                                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                                    p.x,
                                    p.y,
                                    0,
                                    w,
                                    null(),
                                );
                                DestroyMenu(menu);
                                if opt == 4 {
                                    let _ = events.send(TrayEvent::MouseToggle);
                                }
                                if opt == 1 {
                                    let _ = events.send(TrayEvent::Show);
                                }
                                if opt == 3 {
                                    let _ = events.send(TrayEvent::ToggleWidget);
                                }
                                if opt == 2 {
                                    let _ = events.send(TrayEvent::Quit);
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            // Wake on messages immediately; config changes wait at most 50 ms.
            MsgWaitForMultipleObjectsEx(0, null(), 50, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        if bound {
            UnregisterHotKey(w, id);
        }
        Shell_NotifyIconW(NIM_DELETE, &n);
        DestroyWindow(w);
        UnregisterClassW(cname.as_ptr(), h);
        Ok(())
    }
}
