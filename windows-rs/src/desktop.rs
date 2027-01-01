#[path = "desktop_ui.rs"]
mod desktop_ui;
use nata_windows::overview::Outcome;
#[path = "desktop_update.rs"]
mod update_screen;
use crate::{
    platform::{self as os, Provider, Target, TrayEvent},
    recorder::{self, Recorder},
};
use anyhow::{Context, Result, anyhow};
use eframe::egui::{self, ViewportCommand};
use nata_windows::{
    core::{self, Backend, Polish, Settings},
    engine, pipeline, post, punct, queue, service,
};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroize;
#[derive(Clone)]
struct Paths {
    config: PathBuf,
    models: PathBuf,
    rules: PathBuf,
    log: PathBuf,
}
impl Paths {
    fn new() -> Result<Self> {
        let a = PathBuf::from(env::var_os("APPDATA").context("Нет APPDATA")?).join("Nata");
        let l =
            PathBuf::from(env::var_os("LOCALAPPDATA").context("Нет LOCALAPPDATA")?).join("Nata");
        Ok(Self {
            config: a.join("config.json"),
            rules: a.join("polish-rules.tsv"),
            models: l.join("models"),
            log: l.join("dictate.log"),
        })
    }
}
fn log(p: &Path, event: &str) {
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    if fs::metadata(p).is_ok_and(|m| m.len() > 256 * 1024) {
        let old = p.with_extension("log.1");
        let _ = fs::remove_file(&old);
        let _ = fs::rename(p, old);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(
            f,
            "{} {event}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        );
    }
}
#[derive(Default)]
struct Status {
    reopen: bool,
    open_update: bool,
    available: Option<nata_windows::updater::Release>,
    level: f32,
    elapsed: u64,
    checking: bool,
    check: String,
    phase: String,
    last: String,
    last_meta: String,
    note: String,
    stream_text: String,
}
type State = Arc<Mutex<Status>>;
type Config = Arc<RwLock<Settings>>;
fn note(s: &State, ctx: &egui::Context, msg: impl Into<String>) {
    s.lock().unwrap().note = msg.into();
    ctx.request_repaint();
}
pub fn run() -> Result<()> {
    let hide = env::args().skip(1).any(|s| s == "--tray");
    let Some(_instance) = os::Instance::desktop(hide)? else {
        return Ok(());
    };
    let p = Paths::new()?;
    let settings = Settings::load(&p.config)?;
    // Захватываем последнее внешнее окно ещё до показа окна Nata: кнопка
    // микрофона мышью должна вставлять текст туда, где пользователь был до
    // клика, а не в само окно настроек.
    let last_target = os::start_last_target_tracker();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Voxline · Диктовка")
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!(
                "../assets/mic.png"
            ))?)
            .with_inner_size([810., 655.])
            .with_min_inner_size([460., 360.])
            .with_visible(!hide),
        ..Default::default()
    };
    eframe::run_native(
        "Voxline · Диктовка",
        options,
        Box::new(move |cc| {
            os::remember_root(cc)?;
            Ok(Box::new(App::new(&cc.egui_ctx, p, settings, last_target)?))
        }),
    )
    .map_err(|e| anyhow!("{e}"))
}
struct App {
    p: Paths,
    edit: Settings,
    active: Config,
    state: State,
    tray: Arc<os::Tray>,
    quit: Arc<AtomicBool>,
    tab: usize,
    msg: String,
    devices: Vec<String>,
    loaded_devices: bool,
    tsv: String,
    a: String,
    b: String,
    or_key: String,
    ai_key: String,
    or_ok: bool,
    ai_ok: bool,
    auto: bool,
    installing: Arc<AtomicBool>,
    learning: Arc<AtomicBool>,
    suggestions: Arc<Mutex<Option<String>>>,
    busy: Arc<AtomicBool>,
    toggle_tx: mpsc::Sender<TrayEvent>,
    history: String,
    jobs: Vec<PathBuf>,
    worker: Option<thread::JoinHandle<()>>,
    update_page: update_screen::UpdatePage,
    edit_polish_sync: Polish,
    edit_backend_sync: Backend,
}
impl Drop for App {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        self.tray.exit();
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
        self.or_key.zeroize();
        self.ai_key.zeroize();
    }
}
impl App {
    fn new(
        ctx: &egui::Context,
        p: Paths,
        s: Settings,
        last_target: Arc<Mutex<Option<Target>>>,
    ) -> Result<Self> {
        desktop_ui::configure(ctx);
        let (active, state) = (
            Arc::new(RwLock::new(s.clone())),
            Arc::new(Mutex::new(Status {
                phase: "Готова".into(),
                last_meta: Self::summary(&p),
                ..Default::default()
            })),
        );
        let (tx, rx) = mpsc::channel();
        let toggle_tx = tx.clone();
        let (vs, vc) = (state.clone(), active.clone());
        let tray = Arc::new(os::tray(s.hotkey.clone(), tx, move || {
            // Never delay WM_HOTKEY while another thread saves settings.
            let (enabled, pinned) = {
                let c = vc.try_read().ok()?;
                (c.widget_enabled, c.widget_pinned)
            };
            if !enabled {
                return Some((false, false, "", String::new()));
            }
            let st = vs.try_lock().ok()?;
            Some(nata_windows::indicator::snapshot(
                enabled,
                pinned,
                &st.phase,
                &st.stream_text,
            ))
        })?);
        let pos = s.floating_position;
        tray.set_usage(
            s.tray_click_dictates,
            s.floating_mic,
            pos.map(|v| v[0]),
            pos.map(|v| v[1]),
        );
        let quit = Arc::new(AtomicBool::new(false));
        let (qt, st, ac, ct, path, tr) = (
            quit.clone(),
            state.clone(),
            active.clone(),
            ctx.clone(),
            p.clone(),
            tray.clone(),
        );
        let (rt, rr) = mpsc::channel();
        let bootstrap = cfg!(feature = "bundled") && s.backend == Backend::TinyAsr;
        let busy = Arc::new(AtomicBool::new(bootstrap));
        let installing = Arc::new(AtomicBool::new(bootstrap));
        if bootstrap {
            let (models, st, ct, busy, flag) = (
                p.models.clone(),
                state.clone(),
                ctx.clone(),
                busy.clone(),
                installing.clone(),
            );
            thread::spawn(move || {
                let result = engine::install(&models, |name| {
                    note(&st, &ct, format!("Подготовка TinyASR: {name}"))
                });
                let msg = match result {
                    Ok(()) => "TinyASR готов к работе без интернета.".into(),
                    Err(e) => format!(
                        "Не удалось подготовить TinyASR: {e:#}. Проверьте доступ к папке моделей и нажмите «Настроить автоматически»."
                    ),
                };
                flag.store(false, Ordering::Release);
                busy.store(false, Ordering::Release);
                note(&st, &ct, msg);
            });
        }
        let busy_rt = busy.clone();
        let busy_events = busy.clone();
        let overlay_config = active.clone();
        let overlay_path = p.config.clone();
        let last_for_toggle = last_target.clone();
        thread::spawn(move || {
            while let Ok(ev) = rx.recv() {
                match ev {
                    TrayEvent::Toggle(t, at) => {
                        if !busy_events.load(Ordering::Acquire)
                            || st.lock().unwrap().phase == "Идёт запись"
                        {
                            let _ = rt.send((t, at, false));
                        }
                    }
                    TrayEvent::MouseToggle => {
                        let t =
                            os::target().or_else(|| last_for_toggle.lock().ok().and_then(|g| *g));
                        if !busy_events.load(Ordering::Acquire)
                            || st.lock().unwrap().phase == "Идёт запись"
                        {
                            let _ = rt.send((t, Instant::now(), true));
                        }
                    }
                    TrayEvent::Notice(s) => note(&st, &ct, s),
                    TrayEvent::FloatingMoved(x, y) => {
                        let outcome = {
                            let mut c = overlay_config.write().unwrap();
                            let mut next = c.clone();
                            next.floating_position = Some([x, y]);
                            next.save(&overlay_path).map(|()| *c = next)
                        };
                        if let Err(e) = outcome {
                            note(&st, &ct, format!("Позиция кнопки не сохранена: {e}"));
                        }
                    }
                    TrayEvent::ToggleWidget => {
                        let outcome = {
                            let mut c = overlay_config.write().unwrap();
                            let mut next = c.clone();
                            next.widget_enabled = !next.widget_enabled;
                            if next.widget_enabled {
                                next.widget_pinned = true;
                            }
                            next.save(&overlay_path).map(|()| *c = next)
                        };
                        if let Err(e) = outcome {
                            note(&st, &ct, format!("Виджет: {e}"));
                        }
                        ct.request_repaint();
                    }
                    TrayEvent::Show | TrayEvent::ShowUpdate => {
                        if qt.load(Ordering::Acquire) {
                            break;
                        }
                        {
                            let mut status = st.lock().unwrap();
                            status.reopen = true;
                            status.open_update |= matches!(ev, TrayEvent::ShowUpdate);
                        }
                        os::show_main_window();
                        ct.send_viewport_cmd(ViewportCommand::Visible(true));
                        ct.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ct.send_viewport_cmd(ViewportCommand::Focus);
                        ct.request_repaint();
                    }
                    TrayEvent::Quit => {
                        qt.store(true, Ordering::SeqCst);
                        os::show_main_window();
                        ct.send_viewport_cmd(ViewportCommand::Visible(true));
                        ct.send_viewport_cmd(ViewportCommand::Close);
                        ct.request_repaint();
                        break;
                    }
                }
            }
        });
        let (st, ct, qt) = (state.clone(), ctx.clone(), quit.clone());
        let worker = thread::spawn(move || work(rr, tr, st, ct, qt, ac, path, busy_rt));
        let tsv = match fs::read_to_string(&p.rules) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let update_page = update_screen::UpdatePage::watch(
            ctx.clone(),
            state.clone(),
            tray.clone(),
            p.log.with_file_name("last-update-notice"),
        );
        Ok(Self {
            p,
            update_page,
            edit_polish_sync: s.polish,
            edit_backend_sync: s.backend,
            edit: s,
            jobs: vec![],
            worker: Some(worker),
            active,
            state,
            tray,
            quit,
            tab: 0,
            msg: String::new(),
            devices: vec![],
            loaded_devices: false,
            tsv,
            a: String::new(),
            b: String::new(),
            or_key: String::new(),
            ai_key: String::new(),
            auto: os::autostart_status(),
            or_ok: os::read_key(Provider::Router).is_ok(),
            ai_ok: os::read_key(Provider::Google).is_ok(),
            installing,
            learning: Arc::new(AtomicBool::new(false)),
            suggestions: Arc::new(Mutex::new(None)),
            busy,
            toggle_tx,
            history: String::new(),
        })
    }
    fn result(&mut self, r: Result<()>, ok: &str) {
        self.msg = match r {
            Ok(()) => ok.to_owned(),
            Err(e) => format!("Ошибка: {e:#}"),
        }
    }
    fn save(&mut self) -> Result<()> {
        self.edit.validate()?;
        let mut ac = self.active.write().unwrap();
        // Drag positions arrive on the tray thread; an old edit buffer must not overwrite them.
        self.edit.floating_position = ac.floating_position;
        let old = ac.hotkey.clone();
        self.tray.bind(&self.edit.hotkey)?;
        if let Err(e) = self.edit.save(&self.p.config) {
            let _ = self.tray.bind(&old);
            return Err(e);
        }
        *ac = self.edit.clone();
        let pos = ac.floating_position;
        self.tray.set_usage(
            ac.tray_click_dictates,
            ac.floating_mic,
            pos.map(|v| v[0]),
            pos.map(|v| v[1]),
        );
        Ok(())
    }
    fn summary(p: &Paths) -> String {
        match nata_windows::overview::Summary::load(&p.log.with_file_name("last-run.json")) {
            Ok(Some(s)) => s.text(),
            Ok(None) => "Сводки ещё нет. Сделайте первую диктовку.".into(),
            Err(_) => "Не удалось прочитать локальную сводку.".into(),
        }
    }
    fn auto_setup(&self, ctx: &egui::Context) {
        if self.installing.swap(true, Ordering::AcqRel) {
            return;
        }
        if self.busy.swap(true, Ordering::AcqRel) {
            self.installing.store(false, Ordering::Release);
            note(
                &self.state,
                ctx,
                "Дождитесь окончания записи или другого действия.",
            );
            return;
        }
        let busy_guard = self.busy.clone();
        let (p, ct, st, flag, ac) = (
            self.p.clone(),
            ctx.clone(),
            self.state.clone(),
            self.installing.clone(),
            self.active.clone(),
        );
        thread::spawn(move || {
            note(&st, &ct, "Проверяем модели и настройки…");
            let result = (|| -> Result<Settings> {
                let before = ac.read().unwrap().clone();
                // Credential Manager status only; secret is dropped immediately and never logged.
                let has_router = os::read_key(Provider::Router).is_ok();
                #[cfg(feature = "bundled")]
                engine::install(&p.models, |name| {
                    note(&st, &ct, format!("Восстанавливаю {name}…"))
                })?;
                let mut available = nata_windows::overview::probe(
                    &before,
                    &p.models,
                    p.config.parent().context("Нет папки настроек")?,
                    has_router,
                );
                if !(available.tiny || available.giga || available.whisper || available.router) {
                    engine::install(&p.models, |name| {
                        note(&st, &ct, format!("Загрузка TinyASR: {name}"))
                    })?;
                    available.tiny = engine::verified(&p.models);
                }
                if available.tiny {
                    engine::Engine::load(&p.models, before.threads)?;
                }
                let mut guard = ac.write().unwrap();
                anyhow::ensure!(
                    *guard == before,
                    "Настройки изменились во время проверки. Повторите настройку."
                );
                let next = nata_windows::overview::choose(&guard, available)?;
                next.save(&p.config)?;
                *guard = next.clone();
                Ok(next)
            })();
            busy_guard.store(false, Ordering::Release);
            flag.store(false, Ordering::Release);
            let msg = match result {
                Ok(s) => format!(
                    "{}. {}",
                    nata_windows::overview::route(s.backend, s.polish),
                    if s.backend == Backend::OpenRouter {
                        "Ключ найден; доступность облачной модели не проверялась. При диктовке аудио будет отправлено в OpenRouter."
                    } else {
                        "Можно диктовать локально."
                    }
                ),
                Err(e) => format!("Автонастройка: {e:#}"),
            };
            note(&st, &ct, msg);
        });
    }
    fn install(&self, ctx: &egui::Context) {
        if self.installing.swap(true, Ordering::AcqRel) {
            return;
        }
        if self.busy.swap(true, Ordering::AcqRel) {
            self.installing.store(false, Ordering::Release);
            note(
                &self.state,
                ctx,
                "Дождитесь окончания записи или другого действия.",
            );
            return;
        }
        let busy_guard = self.busy.clone();
        let (p, ct, st, flag, ac) = (
            self.p.clone(),
            ctx.clone(),
            self.state.clone(),
            self.installing.clone(),
            self.active.clone(),
        );
        thread::spawn(move || {
            let r = (|| -> Result<()> {
                nata_windows::overview::install_local(
                    &p.models,
                    |name| {
                        note(&st, &ct, format!("Установка: {name}"));
                    },
                    || {
                        let mut cfg = ac.write().unwrap();
                        let mut next = cfg.clone();
                        next.backend = Backend::TinyAsr;
                        next.polish = Polish::Small;
                        next.save(&p.config)?;
                        *cfg = next;
                        Ok(())
                    },
                )
            })();
            busy_guard.store(false, Ordering::Release);
            flag.store(false, Ordering::Release);
            note(
                &st,
                &ct,
                match r {
                    Ok(()) => {
                        "TinyASR + RUPunct Small установлены и выбраны. Можно диктовать.".into()
                    }
                    Err(e) => format!("Установка не завершена: {e:#}"),
                },
            );
        });
    }
    fn tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.tab {
            0 => {
                self.home(ui, ctx);
                ui.collapsing("Сохранённые записи и восстановление", |ui|{
                    ui.label("Записи остаются на этом ПК. Повтор использует сохранённый бэкенд, включая облачный, если он был выбран.");
                    if ui.button("Обновить список").clicked() {
                        match queue::all(self.p.log.parent().unwrap()) {Ok(rows)=>self.jobs=rows.into_iter().map(|j|j.dir).collect(),Err(e)=>self.msg=e.to_string()}
                    }
                    for path in self.jobs.clone(){
                        ui.horizontal_wrapped(|ui|{
                            ui.label(path.file_name().unwrap_or_default().to_string_lossy().as_ref());
                            let done=path.join("result.txt").is_file();
                            if ui.add_enabled(!self.busy.load(Ordering::Acquire) && self.state.lock().unwrap().phase=="Готова",egui::Button::new(if done{"Показать текст"}else{"Повторить"})).clicked()
                                && !self.busy.swap(true,Ordering::AcqRel) {
                                let(p,ac,st,ct,busy)=(self.p.clone(),self.active.clone(),self.state.clone(),ctx.clone(),self.busy.clone());
                                thread::spawn(move||{
                                    let r=(||->Result<String>{
                                        let j=queue::claim(&path)?;
                                        if j.completed(){return j.read_result()}
                                        let wav=j.recover()?;
                                        let (t,_)=process_job(&p,&j,&wav,&ac)?;
                                        Ok(t)
                                    })();
                                    {let mut guard=st.lock().unwrap();match r{Ok(t)=>{guard.last=t;guard.last_meta="Восстановленная запись".into();guard.note="Результат сохранён; можно скопировать. Автовставки нет.".into()}, Err(e)=>guard.note=format!("Повтор: {e:#}")}}
                                    busy.store(false,Ordering::Release);ct.request_repaint();
                                });
                            }
                        });
                    }
                    ui.label(format!("Папка failed: {}", self.p.log.parent().unwrap().join("failed").display()));
                });
            }
            1 => {
                ui.heading("Распознавание");
                ui.label("Куда отправлять звук");
                for (b, n) in [
                    (
                        Backend::TinyAsr,
                        "TinyASR • внутри программы, без Python и сети",
                    ),
                    (Backend::GigaAm, "GigaAM • ваш сервер 127.0.0.1:19001"),
                    (Backend::Whisper, "whisper.cpp • локально"),
                    (Backend::OpenRouter, "OpenRouter • запись уйдёт в облако"),
                ] {
                    ui.radio_value(&mut self.edit.backend, b, n);
                }
                ui.separator();
                if self.edit.backend == Backend::TinyAsr {
                    ui.label(if engine::ready(&self.p.models) {
                        "Модели на диске (SHA-256 проверяется при загрузке)"
                    } else {
                        "Нужны модели TinyASR"
                    });
                    ui.add(
                        egui::Slider::new(&mut self.edit.threads, 1..=16).text("потоков TinyASR"),
                    );
                    if ui
                        .add_enabled(
                            !self.installing.load(Ordering::Acquire),
                            egui::Button::new("Установить TinyASR + RUPunct Small"),
                        )
                        .clicked()
                    {
                        self.install(ctx);
                    }
                }
                if self.edit.backend == Backend::OpenRouter {
                    ui.label("ID STT-модели OpenRouter");
                    ui.text_edit_singleline(&mut self.edit.openrouter_model);
                }
                if self.edit.backend == Backend::GigaAm {
                    ui.label("Сервер должен быть запущен отдельно. Порт не устанавливает GigaAM и не переходит незаметно в облако.");
                    if ui.button("Проверить /health").clicked() {
                        let (s, c) = (self.state.clone(), ctx.clone());
                        thread::spawn(move || {
                            note(
                                &s,
                                &c,
                                match service::health() {
                                    Ok(()) => "GigaAM: /health отвечает".into(),
                                    Err(e) => format!("GigaAM: {e:#}"),
                                },
                            );
                        });
                    }
                }
                ui.add(
                    egui::Slider::new(&mut self.edit.chunk_seconds, 5..=120)
                        .text("Длина отдельного STT-куска, с"),
                );
                ui.checkbox(
                    &mut self.edit.whisper_fallback,
                    "При сбое STT повторить через локальный whisper.cpp",
                );
                if self.edit.whisper_fallback || self.edit.backend == Backend::Whisper {
                    ui.label("Путь к whisper-cli.exe");
                    ui.text_edit_singleline(&mut self.edit.whisper_cli);
                    ui.label("Путь к файлу модели GGML");
                    ui.text_edit_singleline(&mut self.edit.whisper_model);
                    ui.checkbox(
                        &mut self.edit.whisper_filter,
                        "Применять WHISPER_FILTER к whisper.cpp",
                    );
                    ui.label("Путь к ffmpeg.exe (пусто — без фильтра)");
                    ui.text_edit_singleline(&mut self.edit.ffmpeg);
                }
                ui.label("Язык записи");
                ui.horizontal_wrapped(|ui| {
                    for l in ["ru", "en", "uk"] {
                        ui.selectable_value(&mut self.edit.language, l.into(), l);
                    }
                });
            }
            2 => {
                ui.heading("Звук");
                ui.label("WASAPI • каналы сводятся в моно, затем 16 кГц.");
                if ui.button("Обновить список микрофонов").clicked() {
                    match recorder::devices() {
                        Ok(d) => {
                            self.devices = d;
                            self.msg = "Список обновлён".into()
                        }
                        Err(e) => self.msg = e.to_string(),
                    }
                }
                egui::ComboBox::from_id_salt("mic")
                    .width(ui.available_width().min(460.))
                    .truncate()
                    .selected_text(if self.edit.device.is_empty() {
                        "Системный по умолчанию"
                    } else {
                        &self.edit.device
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.edit.device,
                            String::new(),
                            "Системный по умолчанию",
                        );
                        for d in &self.devices {
                            ui.selectable_value(&mut self.edit.device, d.clone(), d);
                        }
                    });
                egui::ComboBox::from_id_salt("fallback-mic")
                    .width(ui.available_width().min(460.))
                    .truncate()
                    .selected_text(if self.edit.fallback_device.is_empty() {
                        "Нет резервной дорожки"
                    } else {
                        &self.edit.fallback_device
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.edit.fallback_device,
                            String::new(),
                            "Нет резервной дорожки",
                        );
                        ui.selectable_value(
                            &mut self.edit.fallback_device,
                            "auto".into(),
                            "По умолчанию (если отличается)",
                        );
                        for d in &self.devices {
                            ui.selectable_value(&mut self.edit.fallback_device, d.clone(), d);
                        }
                    });
                ui.checkbox(
                    &mut self.edit.streaming,
                    "Вводить промежуточный текст TinyASR в исходное поле",
                );
                ui.label("Живой ввод повышает нагрузку на процессор. Во время записи не меняйте поле и курсор. Если вставить текст не получится, скопируйте его из обзора.");
                ui.checkbox(&mut self.edit.boost, "Усиливать тихую запись");
                ui.add(
                    egui::Slider::new(&mut self.edit.threshold_db, -80.0..=-5.)
                        .text("порог, дБ RMS"),
                );
                ui.add(
                    egui::Slider::new(&mut self.edit.target_db, -35.0..=-2.).text("цель, дБ RMS"),
                );
                ui.add(
                    egui::Slider::new(&mut self.edit.max_gain_db, 0.0..=30.)
                        .text("максимум усиления, дБ"),
                );
                ui.label("Запись на диск, без лимита 120 с. Для PCM16 требуется ≈115 МБ/ч на дорожку. При равных устройствах пишется одна.");
            }
            3 => {
                ui.heading("Чистка текста");
                for (v, t) in [
                    (Polish::Off, "Без чистки"),
                    (
                        Polish::Small,
                        "RUPunct Small • локальная пунктуация и регистр",
                    ),
                    (Polish::Rules, "Локальные правила"),
                    (
                        Polish::Gemini,
                        "Gemini: отправлять распознанный текст в Google",
                    ),
                ] {
                    ui.radio_value(&mut self.edit.polish, v, t);
                }
                if self.edit.polish == Polish::Small {
                    ui.label(if punct::ready(&self.p.models.join("rupunct")) {
                        "RUPunct: файлы на месте (полная проверка перед запуском)."
                    } else {
                        "Нужны файлы RUPunct. Установка в «Обзоре»."
                    });
                }
                ui.label("Модель Google AI Studio");
                ui.text_edit_singleline(&mut self.edit.gemini_model);
                ui.checkbox(
                    &mut self.edit.fillers,
                    "В режиме правил убирать слова-паразиты",
                );
                ui.checkbox(&mut self.edit.repeats, "Убирать соседние повторы");
                ui.collapsing("Автообучение из пар Gemini", |ui| {
                    ui.checkbox(
                        &mut self.edit.learn.enabled,
                        "Сохранять локально пары и отправлять их пакетами в Google (только Gemini)",
                    );
                    ui.add(
                        egui::Slider::new(&mut self.edit.learn.every, 2..=20).text("Пар в запросе"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.edit.learn.target, 1..=200).text("Цель правил"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.edit.learn.max_pairs)
                            .range(0..=1_000_000)
                            .prefix("Лимит пар (0 — нет): "),
                    );
                    ui.checkbox(
                        &mut self.edit.learn.auto_switch,
                        "Перейти на локальные правила по достижении цели или лимита",
                    );
                });
                ui.collapsing("Мои правила TSV",|ui|{ui.label("Одна строка: образец → Tab → замена; /regex/ поддерживается, замена буквальная. Порядок: TSV, филлеры, повторы, пунктуация.");ui.add(egui::TextEdit::multiline(&mut self.tsv).code_editor().desired_rows(5));if ui.button("Проверить и сохранить TSV").clicked(){let r=core::rules("пример",&self.tsv,&self.edit).and_then(|_|core::atomic(&self.p.rules,self.tsv.as_bytes()));self.result(r,"Правила сохранены");}});
                ui.collapsing("Предложить правило через Gemini",|ui|{ui.label("Поля ниже отправляются Google только по кнопке. Ничего не применяется автоматически.");ui.label("Распознано");ui.text_edit_multiline(&mut self.a);ui.label("Должно быть");ui.text_edit_multiline(&mut self.b);
 if ui.add_enabled(!self.learning.load(Ordering::Acquire),egui::Button::new("Отправить пару в Google")).clicked(){self.learning.store(true,Ordering::Release);let(a,b,m,st,ct,flag,q)=(self.a.clone(),self.b.clone(),self.edit.gemini_model.clone(),self.state.clone(),ctx.clone(),self.learning.clone(),self.suggestions.clone());thread::spawn(move||{let r=os::read_key(Provider::Google).and_then(|k|service::suggest(&k,&m,&a,&b));match r{Ok(t)=>{*q.lock().unwrap()=Some(t);note(&st,&ct,"Предложение готово; проверьте его перед добавлением.")},Err(e)=>note(&st,&ct,e.to_string())}flag.store(false,Ordering::Release);});}
 let proposal=self.suggestions.lock().unwrap().clone();if let Some(t)=proposal{ui.code(&t);if ui.button("Добавить в черновик TSV (без сохранения)").clicked(){self.tsv.push('\n');self.tsv.push_str(&t);*self.suggestions.lock().unwrap()=None;}}});
            }
            4 => {
                ui.heading("API-ключи");
                ui.label("Только Диспетчер учётных данных Windows текущего пользователя. Ни argv, ни config.json, ни журнал не содержат ключей.");
                for (p, name, url, k, exists) in [
                    (
                        Provider::Router,
                        "OpenRouter",
                        "https://openrouter.ai/settings/keys",
                        &mut self.or_key,
                        &mut self.or_ok,
                    ),
                    (
                        Provider::Google,
                        "Google AI Studio",
                        "https://aistudio.google.com/apikey",
                        &mut self.ai_key,
                        &mut self.ai_ok,
                    ),
                ] {
                    ui.separator();
                    ui.strong(name);
                    ui.label(if *exists {
                        "Сохранён"
                    } else {
                        "Не задан"
                    });
                    ui.hyperlink_to("Получить ключ", url);
                    ui.add(egui::TextEdit::singleline(k).password(true));
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(!k.is_empty(), egui::Button::new("Сохранить ключ"))
                            .clicked()
                        {
                            match os::write_key(p, k) {
                                Ok(()) => {
                                    k.zeroize();
                                    *exists = true;
                                    self.msg = "Ключ сохранён".into()
                                }
                                Err(e) => self.msg = e.to_string(),
                            }
                        }
                        if ui
                            .add_enabled(*exists, egui::Button::new("Удалить сохранённый ключ"))
                            .clicked()
                        {
                            match os::delete_key(p) {
                                Ok(()) => {
                                    *exists = false;
                                    k.zeroize();
                                    self.msg = "Ключ удалён".into()
                                }
                                Err(e) => self.msg = e.to_string(),
                            }
                        }
                    });
                }
            }
            5 => {
                ui.heading("Управление");
                self.mouse(ui);
                ui.strong("Горячая клавиша");
                ui.label("Ctrl/Alt/Shift/Win + A–Z, цифра или F1–F24, например Ctrl+U или Ctrl+Alt+U. Занятая комбинация не заменит рабочую.");
                ui.text_edit_singleline(&mut self.edit.hotkey);
                if let Err(e) = core::parse_hotkey(&self.edit.hotkey) {
                    ui.colored_label(egui::Color32::LIGHT_RED, format!("{e}"));
                }
                let mut v = self.auto;
                if ui
                    .checkbox(&mut v, "Открывать Voxline в трее при входе в Windows")
                    .changed()
                {
                    let r = os::autostart(v);
                    if r.is_ok() {
                        self.auto = v;
                    }
                    self.result(r, "Автозапуск обновлён");
                }
                ui.separator();
                ui.label(
                    "Крестик скрывает настройки. Для завершения выберите «Выход» в меню трея.",
                );
            }
            7 => self.update_tab(ui, ctx),
            _ => self.diagnostics(ui, ctx),
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_update(ctx);
        let (reopen, updates) = {
            let mut s = self.state.lock().unwrap();
            (
                std::mem::take(&mut s.reopen),
                std::mem::take(&mut s.open_update),
            )
        };
        if updates {
            self.tab = 7;
        }
        let (saved_backend, saved_polish) = {
            let a = self.active.read().unwrap();
            self.edit.widget_enabled = a.widget_enabled;
            self.edit.widget_pinned = a.widget_pinned;
            (a.backend, a.polish)
        };
        if saved_backend != self.edit_backend_sync {
            if self.edit.backend == self.edit_backend_sync {
                self.edit.backend = saved_backend;
            }
            self.edit_backend_sync = saved_backend;
        }
        if saved_polish != self.edit_polish_sync {
            if self.edit.polish == self.edit_polish_sync {
                self.edit.polish = saved_polish;
            }
            self.edit_polish_sync = saved_polish;
        }
        if self.tab == 2 && !self.loaded_devices {
            self.loaded_devices = true;
            match recorder::devices() {
                Ok(d) => self.devices = d,
                Err(e) => self.msg = format!("Ошибка микрофона: {e:#}"),
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !reopen {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
        }
        if reopen && !self.quit.load(Ordering::Acquire) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        self.draw(ctx);
    }
}
fn set_start_failed(p: &Paths, state: &State, settings: &Settings, outcome: Outcome) {
    log(&p.log, &format!("start_error: {}", outcome.label()));
    let v = nata_windows::overview::Summary::new(settings, 0, outcome);
    if v.save(&p.log.with_file_name("last-run.json")).is_err() {
        log(&p.log, "summary_save_failed");
    }
    if let Ok(mut st) = state.lock() {
        st.last.clear();
        st.last_meta = v.text();
    }
}
fn work(
    rx: mpsc::Receiver<(Option<Target>, Instant, bool)>,
    tray: Arc<os::Tray>,
    state: State,
    ctx: egui::Context,
    quit: Arc<AtomicBool>,
    ac: Config,
    p: Paths,
    busy: Arc<AtomicBool>,
) {
    let mut rec: Option<(
        Recorder,
        Instant,
        Option<Target>,
        Settings,
        queue::Job,
        bool,
    )> = None;

    let mut stream_tx: Option<std::sync::mpsc::SyncSender<engine::StreamMsg>> = None;
    let mut live: Option<crate::live_input::LiveInput> = None;
    // A one-slot mailbox per recording. A late decoder callback can only touch
    // its retired slot: neither an old hypothesis nor an error may type after STOP.
    let mut inbox: Option<Arc<Mutex<Option<engine::PreviewEvent>>>> = None;
    let mut desired: Option<String> = None;
    let mut last_warning = String::new();
    let mut pending_diff = false;
    while !quit.load(Ordering::Acquire) {
        let ev = rx.recv_timeout(Duration::from_millis(100));
        let pressed = match ev {
            // Do not discard a real STOP just because the provider was slow.
            // A stale event from before this session may never stop the next one.
            Ok((t, at, mouse))
                if rec.as_ref().map_or_else(
                    || at.elapsed() < Duration::from_secs(1),
                    |(_, start, _, _, _, _)| at >= *start,
                ) =>
            {
                Some((t, mouse))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => None,
        };
        if rec.is_none() {
            if let Some((target, mouse)) = pressed {
                if busy.swap(true, Ordering::AcqRel) {
                    continue;
                }
                let s = ac.read().unwrap().clone();
                if s.backend == Backend::TinyAsr && !s.whisper_fallback && !engine::ready(&p.models)
                {
                    set_start_failed(&p, &state, &s, Outcome::MissingModels);
                    busy.store(false, Ordering::Release);
                    note(&state, &ctx, Outcome::MissingModels.label());
                    os::show_main_window();
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    continue;
                }
                let root = p.log.parent().unwrap();
                let job = match queue::begin(root, &s) {
                    Ok(j) => j,
                    Err(e) => {
                        busy.store(false, Ordering::Release);
                        set_start_failed(&p, &state, &s, Outcome::Storage);
                        note(&state, &ctx, e.to_string());
                        continue;
                    }
                };
                match Recorder::start(&s.device, &s.fallback_device, &job.dir) {
                    Ok(r) => {
                        {
                            let mut st = state.lock().unwrap();
                            st.level = 0.;
                            st.elapsed = 0;
                            st.note.clear();
                        }
                        if let Some(w) = r.warning() {
                            note(&state, &ctx, w.to_owned())
                        }
                        rec = Some((r, Instant::now(), target, s.clone(), job, mouse));
                        state.lock().unwrap().phase = "Идёт запись".into();
                        state.lock().unwrap().stream_text.clear();
                        // Кнопка мыши в окне Nata: возвращаем фокус в целевое
                        // окно сразу после старта (и до LiveInput::new, чтобы
                        // стриминг смог захватить поле). Горячий хоткей сюда
                        // не попадает — там фокус уже в целевом поле.
                        if mouse {
                            if let Some(tgt) = target {
                                if !os::focus_target(tgt) {
                                    log(&p.log, "mouse_focus_restore_failed");
                                }
                            }
                        }
                        if s.streaming && s.backend == Backend::TinyAsr {
                            // Audio is already on disk while querying accessibility providers.
                            live = Some(crate::live_input::LiveInput::new(target));
                            desired = None;
                            pending_diff = false;
                            last_warning.clear();
                            let slot = Arc::new(Mutex::new(None));
                            inbox = Some(slot.clone());
                            let cb = move |ev| {
                                *slot.lock().unwrap() = Some(ev);
                            };
                            match engine::spawn_stream(&p.models, s.language.clone(), s.threads, cb)
                            {
                                Ok(tx) => stream_tx = Some(tx),
                                Err(e) => note(&state, &ctx, format!("Стриминг: {e:#}")),
                            }
                        }
                        tray.tip("Voxline • идёт запись");
                        ctx.request_repaint();
                        log(&p.log, "record_start");
                    }
                    Err(e) => {
                        busy.store(false, Ordering::Release);
                        set_start_failed(&p, &state, &s, Outcome::Microphone);
                        if !job.dir.join("primary.wav").exists() {
                            let _ = job.remove();
                        }
                        note(&state, &ctx, format!("Микрофон: {e:#}"));
                    }
                }
            }
            continue;
        }
        if pressed.is_none() {
            if let Some((r, start, ..)) = rec.as_ref() {
                let mut st = state.lock().unwrap();
                st.elapsed = start.elapsed().as_secs();
                st.level = r.level();
                ctx.request_repaint();
            }
            if let (Some(tx), Some((r, _, _, _, _, _))) = (stream_tx.as_ref(), rec.as_mut()) {
                let chunk = r.drain_live(4000);
                if !chunk.is_empty() {
                    let _ = tx.try_send(engine::StreamMsg::Audio(chunk));
                }
            }
            let event = inbox.as_ref().and_then(|v| v.lock().unwrap().take());
            match event {
                Some(engine::PreviewEvent::Partial(text)) => {
                    if desired.as_ref() != Some(&text) {
                        state.lock().unwrap().stream_text = text.clone();
                        desired = Some(text);
                        pending_diff = true;
                        ctx.request_repaint();
                    }
                }
                Some(engine::PreviewEvent::Failed(msg)) => {
                    desired = None;
                    note(
                        &state,
                        &ctx,
                        format!("Стриминг: {msg}. Запись продолжается."),
                    );
                }
                _ => {}
            }
            if let (true, Some(input), Some(text)) = (pending_diff, &mut live, &desired) {
                if let Err(e) = input.update(text) {
                    let msg = e.to_string();
                    if last_warning != msg {
                        note(&state, &ctx, &msg);
                        last_warning = msg;
                    }
                } else {
                    pending_diff = false;
                    if !last_warning.is_empty() {
                        last_warning.clear();
                        note(&state, &ctx, "Живой ввод возобновлён.");
                    }
                }
            }
            continue;
        }
        if let Some(tx) = stream_tx.take() {
            let _ = tx.try_send(engine::StreamMsg::Stop);
        }
        inbox.take();
        desired = None;
        busy.store(true, Ordering::Release);
        let (r, start, t, s, job, mouse) = rec.take().unwrap();
        let seconds = start.elapsed().as_secs_f32();
        tray.tip("Voxline • распознавание");
        state.lock().unwrap().phase = "Распознавание".into();
        ctx.request_repaint();
        state.lock().unwrap().stream_text.clear();
        if mouse {
            if let Some(tgt) = t {
                if !os::focus_target(tgt) {
                    log(&p.log, "mouse_focus_restore_failed");
                }
            }
        }
        let audio = r.finish();
        let mut current_input = live.take();
        let mut failure = Outcome::Audio;
        let r = (|| -> Result<(String, String)> {
            let path = audio?.select()?;
            failure = Outcome::Recognition;
            let (text, warn) = process_job(&p, &job, &path, &ac)?;
            Ok((text, warn))
        })();
        if quit.load(Ordering::Acquire) {
            break;
        }
        match r {
            Ok((text, warn)) => {
                let inserted = match &mut current_input {
                    Some(input) => input.finish(&text),
                    None => os::type_text(t, &text),
                };
                let retained = job.dir.join("result.txt");
                let cleanup = if inserted.is_ok() {
                    job.remove()
                        .err()
                        .map(|e| format!(" Очистка: {e}"))
                        .unwrap_or_default()
                } else {
                    format!(" Текст сохранён: {}", retained.display())
                };
                let outcome = if inserted.is_ok() {
                    nata_windows::overview::Outcome::Inserted
                } else {
                    nata_windows::overview::Outcome::Retained
                };
                let summary =
                    nata_windows::overview::Summary::new(&s, (seconds * 1000.) as u64, outcome);
                if summary
                    .save(&p.log.with_file_name("last-run.json"))
                    .is_err()
                {
                    log(&p.log, "summary_save_failed");
                }
                let mut st = state.lock().unwrap();
                st.last = text;
                st.last_meta = summary.text();
                st.note = format!(
                    "{warn}{}{cleanup}",
                    match inserted {
                        Ok(()) => "Текст введён.".into(),
                        Err(e) => e.to_string(),
                    }
                );
                log(&p.log, "transcription_ready");
            }
            Err(e) => {
                if let Some(reason) = e.downcast_ref::<Outcome>() {
                    failure = *reason;
                }
                let summary =
                    nata_windows::overview::Summary::new(&s, (seconds * 1000.) as u64, failure);
                if summary
                    .save(&p.log.with_file_name("last-run.json"))
                    .is_err()
                {
                    log(&p.log, "summary_save_failed");
                }
                {
                    let mut st = state.lock().unwrap();
                    st.last.clear();
                    st.last_meta = summary.text();
                }
                note(&state, &ctx, format!("Диктовка: {e:#}"));
                log(&p.log, &format!("transcription_error: {}", failure.label()));
            }
        }
        state.lock().unwrap().phase = "Готова".into();
        tray.tip("Voxline • готов к записи");
        busy.store(false, Ordering::Release);
        ctx.request_repaint();
    }
    // Normal tray shutdown during a recording: never let the decoder type later.
    drop(stream_tx.take());
    if let Some(input) = live.as_mut() {
        let _ = input.clear();
    }
}

fn process_job(
    p: &Paths,
    j: &queue::Job,
    path: &Path,
    active: &Config,
) -> Result<(String, String)> {
    let s = &j.settings;
    let r = if s.backend == Backend::OpenRouter {
        os::read_key(Provider::Router).ok()
    } else {
        None
    };
    let raw = pipeline::transcribe(path, s, &p.models, r.as_ref().map(|k| k.as_str()))?;
    let g = if s.polish == Polish::Gemini {
        os::read_key(Provider::Google).ok()
    } else {
        None
    };
    let (text, mut warn, switch) = post::process(
        &raw,
        s,
        p.config.parent().unwrap(),
        p.log.parent().unwrap(),
        g.as_ref().map(|k| k.as_str()),
    );
    j.finish(&text).context(Outcome::Storage)?;
    if switch {
        let mut ac = active.write().unwrap();
        if ac.polish == Polish::Gemini && ac.learn == s.learn {
            let mut next = ac.clone();
            next.polish = Polish::Rules;
            match next.save(&p.config) {
                Ok(()) => {
                    *ac = next;
                    warn += "Переключено на локальные правила. "
                }
                Err(e) => warn += &format!("Не удалось сохранить режим: {e}. "),
            }
        }
    }
    Ok((text, warn))
}
