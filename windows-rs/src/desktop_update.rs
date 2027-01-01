use super::*;
use nata_windows::{
    update_apply,
    updater::{self, Downloaded, Release},
};

enum Outcome {
    Check(Result<Release, String>),
    Download(Result<Downloaded, String>),
    Apply(Result<(), String>),
}
#[derive(Default)]
pub(super) struct UpdatePage {
    // Dropping the sender stops the background check, even when waiting six hours.
    _watch: Option<mpsc::Sender<()>>,
    result: Option<mpsc::Receiver<Outcome>>,
    release: Option<Release>,
    downloaded: Option<Downloaded>,
    allow_missing_hash: bool,
    note: String,
    prev: Option<String>,
    checked_prev: bool,
    applying: bool,
}
impl UpdatePage {
    pub(super) fn watch(
        ctx: egui::Context,
        state: State,
        tray: Arc<os::Tray>,
        marker: PathBuf,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<()>();
        thread::spawn(move || {
            let mut delay = Duration::from_secs(8);
            let mut notified = None;
            while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(delay) {
                let result = updater::check_latest(env!("CARGO_PKG_VERSION"));
                if rx.try_recv() != Err(mpsc::TryRecvError::Empty) {
                    break;
                }
                delay = Duration::from_secs(6 * 3600);
                let Ok(release) = result else {
                    delay = Duration::from_secs(1800);
                    continue;
                };
                if !release.available() {
                    continue;
                }
                state.lock().unwrap().available = Some(release.clone());
                ctx.request_repaint();
                if notified.as_ref() != Some(&release.tag)
                    && release.notify_once(&marker, |version| tray.notify_update(version))
                {
                    notified = Some(release.tag);
                }
            }
        });
        Self {
            _watch: Some(tx),
            ..Default::default()
        }
    }
}
impl App {
    pub(super) fn update_banner(&mut self, ui: &mut egui::Ui) {
        let page = &self.update_page;
        if self.tab != 7
            && let Some(r) = page.release.as_ref().filter(|r| r.available())
        {
            if ui
                .button(format!(
                    "Доступна Voxline {}  ·  Открыть обновление",
                    r.version
                ))
                .clicked()
            {
                self.tab = 7;
            }
        }
    }
    fn update_task(
        &mut self,
        ctx: &egui::Context,
        msg: &str,
        f: impl FnOnce() -> Outcome + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.update_page.result = Some(rx);
        self.update_page.note = msg.to_owned();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }
    pub(super) fn poll_update(&mut self, ctx: &egui::Context) {
        // Never replace an in-progress selection or a downloaded executable.
        if self.update_page.result.is_none() && self.update_page.downloaded.is_none() {
            if let Some(release) = self.state.lock().unwrap().available.take() {
                self.update_page.note = "Вышла новая версия Voxline.".into();
                self.update_page.release = Some(release);
            }
        }
        let Some(rx) = self.update_page.result.as_ref() else {
            return;
        };
        let msg = match rx.try_recv() {
            Ok(msg) => msg,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                if self.update_page.applying {
                    self.busy.store(false, Ordering::Release);
                    self.update_page.applying = false;
                }
                self.update_page.result = None;
                self.update_page.note = "Проверка обновления прервалась. Закройте и снова запустите Voxline, если она не отвечает.".into();
                return;
            }
        };
        let page = &mut self.update_page;
        page.result = None;
        page.applying = false;
        match msg {
            Outcome::Check(Ok(r)) => {
                page.note = if r.newer {
                    "Доступна новая версия."
                } else {
                    "Более новой стабильной версии нет."
                }
                .into();
                page.release = Some(r);
            }
            Outcome::Download(Ok(d)) => {
                page.allow_missing_hash = false;
                page.note=if d.installer{"Переносимого файла нет. Установщик сохранён. Voxline не будет запускать его или заменять им программу."}
                    else if d.verified{"Файл готов. SHA-256 совпал с опубликованным. Приложение ещё не изменено."}
                    else{"Файл загружен, но для него не опубликован проверочный SHA-256. Вычисленный хеш сам по себе не подтверждает происхождение."}.into();
                page.downloaded = Some(d);
            }
            Outcome::Apply(Ok(())) => {
                self.quit.store(true, Ordering::Release);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Outcome::Apply(Err(e)) => {
                self.busy.store(false, Ordering::Release);
                page.note =
                    format!("Замена не началась: {e}. Загруженный файл оставлен по пути ниже.");
            }
            Outcome::Check(Err(e)) | Outcome::Download(Err(e)) => page.note = e,
        }
    }
    pub(super) fn update_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let page = &mut self.update_page;
        if !page.checked_prev {
            page.checked_prev = true;
            page.prev = update_apply::status();
        }
        ui.heading("Обновление");
        ui.label(format!(
            "Установлена Voxline {}. Проверка при запуске и каждые 6 часов. Загрузка и установка — по вашему подтверждению.",
            env!("CARGO_PKG_VERSION")
        ));
        if let Some(msg) = &page.prev {
            ui.label(format!("Предыдущее обновление: {msg}"));
        }
        let idle = page.result.is_none();
        if ui
            .add_enabled(idle, egui::Button::new("Проверить обновления"))
            .clicked()
        {
            page.release = None;
            page.downloaded = None;
            page.allow_missing_hash = false;
            self.update_task(
                ctx,
                "Проверяю стабильный релиз PHONE1X/voxline…",
                || Outcome::Check(updater::check_latest(env!("CARGO_PKG_VERSION"))),
            );
            return;
        }
        let page = &mut self.update_page;
        ui.label(&page.note);
        let Some(r) = &page.release else { return };
        ui.separator();
        ui.strong(format!("{} · {}", r.tag, r.date));
        ui.label(&r.notes);
        ui.collapsing("Файлы релиза", |ui| {
            for a in &r.assets {
                ui.label(format!("{} ({} байт)", a.name, a.size));
            }
        });
        if let Some(a) = &r.selected {
            ui.label(format!("Выбран: {}", a.name));
        } else {
            ui.label("Исполняемых файлов Voxline для этой версии нет.");
            return;
        }
        if !r.newer {
            return;
        }
        if page.downloaded.is_none() {
            if ui
                .add_enabled(idle, egui::Button::new("Скачать и обновить…"))
                .on_hover_text(
                    "Сначала скачать и проверить. Применение только после подтверждения.",
                )
                .clicked()
            {
                let r = r.clone();
                let root = self
                    .p
                    .models
                    .parent()
                    .expect("models has parent")
                    .to_owned();
                self.update_task(
                    ctx,
                    "Скачиваю и проверяю файл…",
                    move || Outcome::Download(updater::download(&r, &root, false)),
                );
            }
            return;
        }
        let d = page.downloaded.as_ref().unwrap();
        ui.label(format!("Локальный файл: {}", d.path.display()));
        ui.monospace(format!("SHA-256: {}", d.sha256));
        if !d.verified {
            ui.colored_label(egui::Color32::YELLOW,"Нет опубликованной контрольной суммы. Рекомендуется отложить установку и запросить её у автора релиза.");
        }
        if d.installer {
            ui.label("Проверенный вами установщик можно запустить вручную из указанной папки.");
            return;
        }
        if !d.verified {
            ui.checkbox(
                &mut page.allow_missing_hash,
                "Понимаю риск: установить без сверки с опубликованным SHA-256",
            );
        }
        let can_apply = idle
            && (d.verified || page.allow_missing_hash)
            && !self.installing.load(Ordering::Acquire)
            && !self.learning.load(Ordering::Acquire)
            && !self.busy.load(Ordering::Acquire);
        if ui
            .add_enabled(
                can_apply,
                egui::Button::new("Применить и перезапустить Voxline"),
            )
            .clicked()
            && !self.busy.swap(true, Ordering::AcqRel)
        {
            let (path, sha) = (d.path.clone(), d.sha256.clone());
            page.applying = true;
            self.update_task(
                ctx,
                "Готовлю резервную копию и проверяю возможность замены…",
                move || Outcome::Apply(update_apply::launch(&path, &sha)),
            );
        }
        ui.small("Текущая версия останется рядом с EXE как .old. Не запускайте обновление во время записи.");
    }
}
