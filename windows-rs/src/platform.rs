use anyhow::{Context, Result, bail};
use std::{
    cell::RefCell,
    io::Write,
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
        Threading::{
            CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, GetCurrentProcessId, OpenEventW,
            SetEvent, WaitForSingleObject,
        },
    },
    UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
use zeroize::Zeroizing;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
const HOST: &str = "VoxlineNotificationHost_27DA5F7A";
const ACTIVATE: &str = "Local\\Voxline_Show_27DA5F7A";
static ROOT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

pub fn remember_root(window: &impl raw_window_handle::HasWindowHandle) -> Result<()> {
    let handle = window
        .window_handle()
        .map_err(|_| anyhow::anyhow!("Windows не передала дескриптор окна Voxline"))?;
    if let raw_window_handle::RawWindowHandle::Win32(w) = handle.as_raw() {
        ROOT.store(w.hwnd.get(), std::sync::atomic::Ordering::Release);
        return Ok(());
    }
    bail!("Нет окна Win32")
}
// Repaint alone is insufficient: winit may suspend painting while the root is hidden.
pub fn show_main_window() {
    unsafe {
        let w = ROOT.load(std::sync::atomic::Ordering::Acquire) as HWND;
        if !w.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            if pid == GetCurrentProcessId() {
                ShowWindowAsync(
                    w,
                    if IsIconic(w) != 0 {
                        SW_RESTORE
                    } else {
                        SW_SHOW
                    },
                );
                SetForegroundWindow(w);
                PostMessageW(w, WM_NULL, 0, 0);
            }
        }
    }
}
pub fn alert(s: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(s).as_ptr(),
            wide("Voxline").as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
pub struct Instance(HANDLE);
impl Instance {
    pub fn new() -> Result<Self> {
        Self::claim()?.context("Закройте Voxline перед повторной обработкой записей.")
    }
    fn claim() -> Result<Option<Self>> {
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
                return Ok(None);
            }
            Ok(Some(Self(h)))
        }
    }
    pub fn desktop(hidden: bool) -> Result<Option<Self>> {
        // Keep the command-line queue lock separate: it must never activate the GUI.
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let instance = Self::claim()?;
            if instance.is_some() || hidden {
                return Ok(instance);
            }
            if Activation::request(ACTIVATE)? {
                return Ok(None);
            }
            if Instant::now() >= until {
                bail!(
                    "Нет ответа от окна Voxline. Если выполняется восстановление записей, дождитесь его окончания."
                );
            }
            thread::sleep(Duration::from_millis(60));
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

// Private, auto-reset, per-session event. A launch during GUI startup stays pending
// until the tray pump consumes it. It carries no text, paths or executable commands.
struct Activation(HANDLE);
impl Activation {
    fn listen(name: &str) -> Result<Self> {
        let h = unsafe { CreateEventW(null(), 0, 0, wide(name).as_ptr()) };
        if h.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self(h))
    }
    fn request(name: &str) -> Result<bool> {
        unsafe {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, wide(name).as_ptr());
            if h.is_null() {
                return Ok(false);
            }
            let event = Self(h);
            let host = FindWindowW(wide(HOST).as_ptr(), null());
            let mut pid = 0;
            if !host.is_null() && GetWindowThreadProcessId(host, &mut pid) != 0 && pid != 0 {
                AllowSetForegroundWindow(pid);
            }
            if SetEvent(event.0) == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(true)
        }
    }
    fn pending(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}
impl Drop for Activation {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod activation_tests {
    use super::*;
    #[test]
    #[ignore = "Only run in isolated Wine or Windows test profile with VOXLINE_TEST_EXE set"]
    fn real_secondary_process() {
        let exe = std::env::var_os("VOXLINE_TEST_EXE").unwrap();
        let _guard = Instance::new().unwrap();
        let event = Activation::listen(ACTIVATE).unwrap();
        for hidden in [false, true, false, false] {
            let mut child = std::process::Command::new(&exe);
            if hidden {
                child.arg("--tray");
            }
            assert!(child.status().unwrap().success());
            assert_eq!(event.pending(), !hidden);
            assert!(!event.pending());
        }
    }
    #[test]
    fn secondary_launch_wakes_once() {
        let name = format!("Local\\Voxline_Test_{}", std::process::id());
        assert!(!Activation::request(&name).unwrap());
        let owner = Activation::listen(&name).unwrap();
        for _ in 0..3 {
            assert!(Activation::request(&name).unwrap());
            assert!(owner.pending());
            assert!(!owner.pending());
        }
        drop(owner);
        assert!(!Activation::request(&name).unwrap());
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
        // Explorer's tray and overflow windows are not dictation targets.
        let mut shell_class = [0u16; 128];
        let class_len = GetClassNameW(win, shell_class.as_mut_ptr(), shell_class.len() as i32);
        if class_len > 0
            && matches!(
                String::from_utf16_lossy(&shell_class[..class_len as usize]).as_str(),
                "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "Progman"
                    | "WorkerW"
            )
        {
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
    thread::spawn(move || {
        loop {
            if let Some(t) = target() {
                if let Ok(mut g) = out.lock() {
                    *g = Some(t);
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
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
    ShowUpdate,
    ToggleWidget,
    FloatingMoved(i32, i32),
    Quit,
    Notice(String),
}
enum Command {
    Tip(String),
    Update(String, Sender<bool>),
    Usage(bool, bool, Option<i32>, Option<i32>),
    Bind(String, Sender<Result<(), String>>),
    Exit,
}
pub struct Tray(Sender<Command>);
impl Tray {
    pub fn notify_update(&self, version: &str) -> bool {
        let (tx, rx) = mpsc::channel();
        self.0.send(Command::Update(version.into(), tx)).is_ok()
            // Only the background checker waits here. A popup menu can keep the
            // tray thread busy; don't mark a queued notification as failed.
            && rx.recv().unwrap_or(false)
    }
    #[cfg(test)]
    pub fn disconnected() -> Self {
        Self(mpsc::channel().0)
    }
    pub fn tip(&self, s: &str) {
        let _ = self.0.send(Command::Tip(s.into()));
    }
    pub fn set_usage(
        &self,
        tray_toggle: bool,
        floating_enabled: bool,
        x: Option<i32>,
        y: Option<i32>,
    ) {
        let _ = self
            .0
            .send(Command::Usage(tray_toggle, floating_enabled, x, y));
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
thread_local! {
    static TRAY_MESSAGES: RefCell<Vec<(u32, WPARAM, LPARAM, Instant)>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_MSG: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
fn tray_log(msg: &str) {
    let Some(dir) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir).join("Nata");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("dictate.log"))
    {
        // Numeric Shell status/events only, never titles, user text, or credentials.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(f, "{stamp} tray: {msg}");
    }
}
unsafe extern "system" fn wnd(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    // Shell may send callbacks directly with SendMessage; processing only PeekMessage
    // drops those. Keep native callbacks in the wndproc and drain after DispatchMessage.
    if m == WM_APP + 10
        || m == WM_HOTKEY
        || m == WM_DISPLAYCHANGE
        || TASKBAR_MSG.with(|v| v.get() != 0 && v.get() == m)
    {
        TRAY_MESSAGES.with(|q| {
            if let Ok(mut q) = q.try_borrow_mut() {
                if q.len() < 128 {
                    q.push((m, a, b, Instant::now()));
                }
            }
        });
        return 0;
    }
    unsafe { DefWindowProcW(w, m, a, b) }
}
unsafe fn add_icon(n: &mut NOTIFYICONDATAW) -> Option<bool> {
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, n) == 0 {
            tray_log("NIM_ADD failed");
            return None;
        }
        n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let version4 = Shell_NotifyIconW(NIM_SETVERSION, n) != 0;
        if !version4 {
            n.Anonymous.uVersion = 0;
        }
        tray_log(if version4 {
            "NIM_ADD + version4"
        } else {
            "NIM_ADD legacy"
        });
        Some(version4)
    }
}
unsafe fn icon(w: HWND, s: &str, record: bool) -> NOTIFYICONDATAW {
    unsafe {
        let mut n: NOTIFYICONDATAW = zeroed();
        n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = w;
        n.uID = 1;
        n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
        n.uCallbackMessage = WM_APP + 10;
        n.hIcon = LoadImageW(
            GetModuleHandleW(null()),
            (if record { 102usize } else { 101usize }) as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if n.hIcon.is_null() {
            tray_log("icon resource unavailable");
            n.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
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
        let cname = wide(HOST);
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
        let activation = Activation::listen(ACTIVATE)?;
        let mut tip = String::from("Voxline • готов к записи");
        let mut n = icon(w, &tip, false);
        let img = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        TASKBAR_MSG.with(|v| v.set(img));
        let mut version4 = add_icon(&mut n);
        if version4.is_none() {
            let _ = events.send(TrayEvent::Notice(
                "Windows не добавила микрофон в трей. Повторяем регистрацию…".into(),
            ));
        }
        let mut retry_at = Instant::now() + Duration::from_secs(2);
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
        let mut tray_toggle = true;
        let mut floating_enabled = false;
        let mut floating_pos = None;
        let mut floating: Option<crate::widget::Floating> = None;
        let mut floating_failed = false;
        let mut last_action = None::<(nata_windows::indicator::TrayAction, Instant)>;
        'main: loop {
            if activation.pending() {
                let _ = events.send(TrayEvent::Show);
            }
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
                if let Some(w) = indicator.as_mut() {
                    w.update(snap.1, snap.2, &snap.3);
                    if w.clicked() && !tip.contains("распознавание") {
                        let _ = events.send(TrayEvent::MouseToggle);
                    }
                }
            }
            if version4.is_none() && Instant::now() >= retry_at {
                version4 = add_icon(&mut n);
                retry_at = Instant::now() + Duration::from_secs(2);
            }
            if floating_enabled && floating.is_none() && !floating_failed {
                match crate::widget::Floating::new(floating_pos) {
                    Ok(v) => floating = Some(v),
                    Err(e) => {
                        floating_failed = true;
                        let _ = events.send(TrayEvent::Notice(format!("Кнопка микрофона: {e}")));
                    }
                }
            }
            if let Some(f) = floating.as_mut() {
                f.phase(&tip);
                if let Some(action) = f.poll() {
                    match action {
                        crate::widget::FloatingAction::Click => {
                            let _ = events.send(TrayEvent::MouseToggle);
                        }
                        crate::widget::FloatingAction::Moved(x, y) => {
                            floating_pos = Some((x, y));
                            let _ = events.send(TrayEvent::FloatingMoved(x, y));
                        }
                    }
                }
            }
            loop {
                match rx.try_recv() {
                    Ok(Command::Exit) | Err(mpsc::TryRecvError::Disconnected) => break 'main,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Ok(Command::Update(version, reply)) => {
                        let mut notice: NOTIFYICONDATAW = zeroed();
                        notice.cbSize = n.cbSize;
                        notice.hWnd = w;
                        notice.uID = n.uID;
                        notice.uFlags = NIF_INFO;
                        notice.dwInfoFlags = NIIF_INFO;
                        let title = wide("Обновление Voxline");
                        notice.szInfoTitle[..title.len()].copy_from_slice(&title);
                        for (dst, src) in notice.szInfo.iter_mut().take(255).zip(
                            format!(
                                "Доступна версия {version}. Нажмите, чтобы открыть обновление."
                            )
                            .encode_utf16(),
                        ) {
                            *dst = src;
                        }
                        let sent =
                            version4.is_some() && Shell_NotifyIconW(NIM_MODIFY, &notice) != 0;
                        let _ = reply.send(sent);
                    }
                    Ok(Command::Tip(s)) => {
                        tip = s;
                        n = icon(w, &tip, tip.contains("запись"));
                        if version4.is_some() && Shell_NotifyIconW(NIM_MODIFY, &n) == 0 {
                            version4 = None;
                            retry_at = Instant::now() + Duration::from_secs(2);
                        }
                    }
                    Ok(Command::Usage(t, e, x, y)) => {
                        tray_toggle = t;
                        floating_failed = false;
                        floating_enabled = e;
                        let pos = x.zip(y);
                        floating_pos = pos;
                        if !e {
                            floating.take();
                        } else if let Some(f) = floating.as_mut() {
                            if let Err(e) = f.reposition(pos) {
                                let _ = events.send(TrayEvent::Notice(e));
                            }
                        }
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
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let pending = TRAY_MESSAGES.with(|q| std::mem::take(&mut *q.borrow_mut()));
            for (message, wp, lp, at) in pending {
                use nata_windows::indicator::{TrayAction, tray_action};
                if message == WM_HOTKEY && wp == id as usize {
                    let _ = events.send(TrayEvent::Toggle(target(), Instant::now()));
                } else if message == WM_DISPLAYCHANGE {
                    floating.take();
                    floating_failed = false;
                } else if img != 0 && message == img {
                    tray_log("TaskbarCreated");
                    version4 = add_icon(&mut n);
                    retry_at = Instant::now() + Duration::from_secs(2);
                } else if message == WM_APP + 10 {
                    let Some(v4) = version4 else { continue };
                    let Some(action) = tray_action(v4, wp, lp) else {
                        continue;
                    };
                    tray_log(&format!("callback {:#x}", lp as u32));
                    if last_action.is_some_and(|(old, previous)| {
                        old == action
                            && at.saturating_duration_since(previous) < Duration::from_millis(220)
                    }) {
                        continue;
                    }
                    last_action = Some((action, at));
                    match action {
                        TrayAction::Update => {
                            let _ = events.send(TrayEvent::ShowUpdate);
                        }
                        TrayAction::Select => {
                            let _ = events.send(if tray_toggle {
                                TrayEvent::MouseToggle
                            } else {
                                TrayEvent::Show
                            });
                        }
                        TrayAction::Menu => {
                            let menu = CreatePopupMenu();
                            if menu.is_null() {
                                continue;
                            }
                            AppendMenuW(
                                menu,
                                MF_STRING,
                                4,
                                wide("Начать / остановить диктовку").as_ptr(),
                            );
                            AppendMenuW(
                                menu,
                                MF_STRING,
                                1,
                                wide("Открыть настройки Voxline").as_ptr(),
                            );
                            AppendMenuW(menu, MF_STRING, 5, wide("Обновление…").as_ptr());
                            AppendMenuW(
                                menu,
                                MF_STRING | if widget_enabled { MF_CHECKED } else { 0 },
                                3,
                                wide(if widget_enabled {
                                    "Скрыть виджет"
                                } else {
                                    "Показать и закрепить виджет"
                                })
                                .as_ptr(),
                            );
                            AppendMenuW(menu, MF_STRING, 2, wide("Выход").as_ptr());
                            let mut p: POINT = zeroed();
                            if v4 && lp as u32 & 0xffff == WM_CONTEXTMENU {
                                p.x = wp as u16 as i16 as i32;
                                p.y = (wp >> 16) as u16 as i16 as i32;
                            } else {
                                GetCursorPos(&mut p);
                            }
                            let before = GetForegroundWindow();
                            SetForegroundWindow(w);
                            let opt = TrackPopupMenu(
                                menu,
                                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                                p.x,
                                p.y,
                                0,
                                w,
                                null(),
                            );
                            PostMessageW(w, WM_NULL, 0, 0);
                            DestroyMenu(menu);
                            if opt != 1
                                && GetForegroundWindow() == w
                                && !before.is_null()
                                && IsWindow(before) != 0
                            {
                                SetForegroundWindow(before);
                            }
                            tray_log(&format!("menu result {opt}"));
                            match opt {
                                5 => {
                                    let _ = events.send(TrayEvent::ShowUpdate);
                                }
                                4 => {
                                    let _ = events.send(TrayEvent::MouseToggle);
                                }
                                1 => {
                                    let _ = events.send(TrayEvent::Show);
                                }
                                3 => {
                                    let _ = events.send(TrayEvent::ToggleWidget);
                                }
                                2 => {
                                    let _ = events.send(TrayEvent::Quit);
                                }
                                _ => {}
                            }
                        }
                    }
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
