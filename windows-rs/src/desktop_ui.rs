//! Windows layout in logical points. Navigation and transport don't depend on the page height.
use super::*;
use egui::{Color32 as Color, FontId, Frame, RichText, Ui, vec2};
use nata_windows::overview::route;

const INK: Color = Color::from_rgb(16, 29, 42);
const RAIL: Color = Color::from_rgb(18, 24, 34);
const PAPER: Color = Color::from_rgb(26, 34, 46);
const MINT: Color = Color::from_rgb(98, 228, 214);
const CORAL: Color = Color::from_rgb(255, 143, 132);
const SOFT: Color = Color::from_rgb(177, 197, 217);
const SECTIONS: [&str; 8] = [
    "Обзор",
    "Речь",
    "Звук",
    "Текст",
    "Ключи",
    "Управление",
    "Проверка",
    "Обновление",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapped_windows_keep_every_section_and_transport_visible() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Settings::default();
        let mut app = App {
            p: Paths {
                config: dir.path().join("config.json"),
                models: dir.path().join("models"),
                rules: dir.path().join("rules"),
                log: dir.path().join("test.log"),
            },
            edit: cfg.clone(),
            active: Arc::new(RwLock::new(cfg.clone())),
            state: Default::default(),
            tray: Arc::new(os::Tray::disconnected()),
            quit: Default::default(),
            tab: 0,
            msg: String::new(),
            devices: vec![],
            loaded_devices: false,
            tsv: String::new(),
            a: String::new(),
            b: String::new(),
            or_key: String::new(),
            ai_key: String::new(),
            or_ok: false,
            ai_ok: false,
            auto: false,
            installing: Default::default(),
            learning: Default::default(),
            suggestions: Default::default(),
            busy: Default::default(),
            toggle_tx: mpsc::channel().0,
            history: String::new(),
            jobs: vec![],
            worker: None,
            update_page: Default::default(),
            edit_polish_sync: cfg.polish,
            edit_backend_sync: cfg.backend,
        };
        for (physical_w, physical_h, scale) in [
            (460., 360., 1.),
            (683., 628., 1.25),
            (960., 960., 1.5),
            (960., 960., 2.),
            (810., 655., 1.),
        ] {
            let ctx = egui::Context::default();
            configure(&ctx);
            let viewport =
                egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(physical_w, physical_h) / scale);
            for i in 0..SECTIONS.len() {
                app.tab = i;
                let phase = if i % 2 == 0 {
                    "Готова"
                } else {
                    "Идёт запись"
                };
                app.state.lock().unwrap().phase = phase.into();
                let mut input = egui::RawInput {
                    system_theme: Some(egui::Theme::Light),
                    screen_rect: Some(viewport),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let _ = ctx.run(input.clone(), |ctx| app.draw(ctx));
                let frame = ctx.run(input, |ctx| app.draw(ctx));
                assert!(ctx.style().visuals.dark_mode);
                assert_eq!(ctx.style().visuals.panel_fill, PAPER);
                let mut seen = Vec::new();
                for shape in &frame.shapes {
                    if let egui::Shape::Text(t) = &shape.shape {
                        let text = t.galley.text();
                        let rect = egui::Rect::from_min_size(t.pos, t.galley.size());
                        if SECTIONS.contains(&text) && rect.left() < 125.
                            || text == "Сохранить"
                            || text == nata_windows::indicator::mic_button(phase).0
                        {
                            assert!(
                                shape
                                    .clip_rect
                                    .intersect(viewport)
                                    .expand(1.)
                                    .contains_rect(rect),
                                "{text} at {rect:?}, clip {:?} in {viewport:?}",
                                shape.clip_rect
                            );
                            seen.push(text);
                        }
                    }
                }
                for text in SECTIONS
                    .into_iter()
                    .chain(["Сохранить", nata_windows::indicator::mic_button(phase).0])
                {
                    assert!(
                        seen.contains(&text),
                        "{text} missing on page {i} at {viewport:?}: {seen:?}"
                    );
                }
            }
        }
    }
}

pub(super) fn configure(ctx: &egui::Context) {
    // The panels have fixed dark backgrounds. Never switch text to a light-theme
    // palette when Windows reports its system preference after the first frame.
    ctx.set_theme(egui::Theme::Dark);
    let mic = eframe::icon_data::from_png_bytes(include_bytes!("../assets/mic.png"))
        .expect("bundled Voxline icon");
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [mic.width as usize, mic.height as usize],
        &mic.rgba,
    );
    let texture = ctx.load_texture("voxline", pixels, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("voxline-brand"), texture));
    let mut fonts = egui::FontDefinitions::default();
    if let Some(data) = env::var_os("WINDIR")
        .and_then(|root| fs::read(PathBuf::from(root).join("Fonts/segoeui.ttf")).ok())
    {
        fonts
            .font_data
            .insert("Segoe UI".into(), egui::FontData::from_owned(data).into());
        fonts
            .families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "Segoe UI".into());
    }
    ctx.set_fonts(fonts);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PAPER;
    v.window_fill = PAPER;
    v.extreme_bg_color = RAIL;
    v.hyperlink_color = MINT;
    v.selection.bg_fill = Color::from_rgb(36, 90, 98);
    v.selection.stroke.color = MINT;
    v.widgets.noninteractive.bg_stroke.color = Color::from_rgb(53, 66, 84);
    v.widgets.noninteractive.fg_stroke.color = Color::from_rgb(218, 229, 242);
    v.widgets.inactive.fg_stroke.color = Color::from_rgb(232, 240, 251);
    v.widgets.inactive.weak_bg_fill = Color::from_rgb(48, 63, 82);
    v.widgets.hovered.weak_bg_fill = Color::from_rgb(62, 82, 103);
    v.widgets.hovered.bg_stroke.color = MINT;
    ctx.all_styles_mut(|s| {
        s.visuals = v.clone();
        s.spacing.item_spacing = vec2(9., 8.);
        s.spacing.interact_size.y = 31.;
        s.spacing.button_padding = vec2(11., 6.);
        s.wrap_mode = Some(egui::TextWrapMode::Wrap);
        for (style, size) in [
            (egui::TextStyle::Heading, 23.),
            (egui::TextStyle::Body, 15.),
            (egui::TextStyle::Button, 15.),
            (egui::TextStyle::Small, 13.),
        ] {
            s.text_styles.insert(style, FontId::proportional(size));
        }
    });
}

fn logo(ctx: &egui::Context, size: f32) -> egui::Image<'static> {
    let texture = ctx
        .data(|d| d.get_temp::<egui::TextureHandle>(egui::Id::new("voxline-brand")))
        .expect("configured UI");
    egui::Image::new((texture.id(), vec2(size, size)))
}

fn navigation(ctx: &egui::Context, tab: &mut usize) -> egui::Rect {
    let compact = ctx.screen_rect().width() < 640.;
    let low = ctx.screen_rect().height() < 490.;
    egui::SidePanel::left("sections")
        .resizable(false)
        .exact_width(if compact { 126. } else { 167. })
        .frame(Frame::new().fill(RAIL).inner_margin(8))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = if low { 2. } else { 5. };
            ui.add_space(if low { 3. } else { 12. });
            ui.horizontal(|ui| {
                ui.add(logo(ctx, if compact || low { 23. } else { 30. }));
                ui.label(
                    RichText::new("Voxline")
                        .strong()
                        .size(if compact { 16. } else { 18. }),
                );
            });
            ui.add_space(if low { 5. } else { 15. });
            egui::ScrollArea::vertical().id_salt("rail").show(ui, |ui| {
                for (i, title) in SECTIONS.iter().enumerate() {
                    if i == 6 && !low {
                        ui.add_space(6.);
                        ui.separator();
                        ui.add_space(6.);
                    }
                    let selected = *tab == i;
                    let text = RichText::new(*title)
                        .size(if compact { 14. } else { 15. })
                        .color(if selected { MINT } else { SOFT });
                    let res = ui.add_sized(
                        [ui.available_width(), if low { 31. } else { 37. }],
                        egui::Button::new(text)
                            .frame(selected)
                            .fill(if selected {
                                Color::from_rgb(30, 57, 67)
                            } else {
                                Color::TRANSPARENT
                            })
                            .stroke(egui::Stroke::NONE),
                    );
                    if selected {
                        ui.painter().rect_filled(
                            egui::Rect::from_center_size(
                                res.rect.left_center() + vec2(2., 0.),
                                vec2(3., 19.),
                            ),
                            2.,
                            MINT,
                        );
                    }
                    if res.clicked() {
                        *tab = i;
                    }
                }
            });
        })
        .response
        .rect
}

fn transport(ui: &mut Ui, phase: &str, hotkey: &str, locked: bool, can_save: bool) -> (bool, bool) {
    let (label, can_click) = nata_windows::indicator::mic_button(phase);
    let color = if phase == "Идёт запись" {
        CORAL
    } else {
        MINT
    };
    ui.horizontal(|ui| {
        let w = ui.available_width();
        let show_key = w >= 465.;
        let text = RichText::new(label)
            .size(if w < 350. { 14. } else { 16. })
            .strong()
            .color(INK);
        let button = if can_click && phase != "Идёт запись" && w >= 335. {
            egui::Button::image_and_text(logo(ui.ctx(), 24.), text)
        } else {
            egui::Button::new(text)
        };
        let rec = ui
            .add_enabled(
                can_click && !locked,
                button
                    .fill(color)
                    .corner_radius(8.)
                    .min_size(vec2((w - 116.).clamp(120., 228.), 42.)),
            )
            .on_hover_text("Вернуть фокус в предыдущее окно и переключить запись");
        if show_key {
            ui.add_sized(
                [w - 360., 28.],
                egui::Label::new(RichText::new(hotkey).size(13.).color(SOFT)).truncate(),
            );
        }
        let save = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled(
                can_save,
                egui::Button::new("Сохранить").min_size(vec2(99., 39.)),
            )
            .on_hover_text("Сохранить настройки")
            .clicked()
        });
        (rec.clicked(), save.inner)
    })
    .inner
}

impl App {
    pub(super) fn draw(&mut self, ctx: &egui::Context) {
        let saved = self.active.read().unwrap().clone();
        let installing = self.installing.load(Ordering::Acquire);
        let busy = self.busy.load(Ordering::Acquire);
        let (phase, note, level, elapsed) = {
            let s = self.state.lock().unwrap();
            (s.phase.clone(), s.note.clone(), s.level, s.elapsed)
        };
        navigation(ctx, &mut self.tab);
        let margin = if ctx.screen_rect().width() < 640. {
            10
        } else {
            19
        };
        egui::TopBottomPanel::bottom("control")
            .frame(
                Frame::new()
                    .fill(RAIL)
                    .inner_margin(egui::Margin::symmetric(margin, 10)),
            )
            .show(ctx, |ui| {
                if phase == "Идёт запись" {
                    ui.horizontal(|ui| {
                        ui.colored_label(CORAL, format!("{:02}:{:02}", elapsed / 60, elapsed % 60));
                        let (r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 16.),
                            egui::Sense::hover(),
                        );
                        let n = 32;
                        let step = r.width() / n as f32;
                        for i in 0..n {
                            let at = r.left_center() + vec2((i as f32 + 0.5) * step, 0.);
                            let size =
                                vec2((step - 2.).max(1.), if i % 4 == 0 { 16. } else { 10. });
                            ui.painter().rect_filled(
                                egui::Rect::from_center_size(at, size),
                                2.,
                                if (i as f32) < level * n as f32 {
                                    MINT
                                } else {
                                    Color::from_rgb(58, 72, 90)
                                },
                            );
                        }
                    });
                }
                let (toggle, save) = transport(
                    ui,
                    &phase,
                    &saved.hotkey,
                    installing || (busy && phase != "Идёт запись"),
                    !busy && !installing,
                );
                if toggle {
                    let _ = self.toggle_tx.send(TrayEvent::MouseToggle);
                }
                if save {
                    let result = self.save();
                    self.result(result, "Настройки сохранены");
                }
                if !self.msg.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(&self.msg).size(13.).color(
                            if self.msg.starts_with("Ошибка") {
                                CORAL
                            } else {
                                SOFT
                            },
                        ))
                        .truncate(),
                    )
                    .on_hover_text(&self.msg);
                }
            });
        egui::CentralPanel::default()
            .frame(Frame::new().fill(PAPER).inner_margin(margin))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("page", self.tab))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = ui.available_width().min(780.);
                        ui.set_max_width(width);
                        ui.spacing_mut().text_edit_width = (width - 12.).min(480.);
                        ui.spacing_mut().slider_width = (width * 0.34).min(178.);
                        self.update_banner(ui);
                        if !note.is_empty() && (self.tab != 0 || installing) {
                            ui.colored_label(if installing { MINT } else { SOFT }, &note);
                        }
                        self.tab(ui, ctx);
                    });
            });
    }

    pub(super) fn home(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let active = self.active.read().unwrap().clone();
        let installing = self.installing.load(Ordering::Acquire);
        let enabled = !installing && !self.busy.load(Ordering::Acquire);
        let needs = active.backend == Backend::TinyAsr && !engine::ready(&self.p.models);
        let st = self.state.lock().unwrap();
        ui.heading("Обзор");
        ui.add_space(3.);
        let (color, title) = match st.phase.as_str() {
            "Идёт запись" => (CORAL, "Идёт запись"),
            "Распознавание" => (MINT, "Распознавание…"),
            _ if installing => (MINT, "Подготовка компонентов…"),
            _ if needs => (CORAL, "Нужно установить TinyASR"),
            _ => (MINT, "Диктовка"),
        };
        ui.label(RichText::new(title).color(color).size(18.).strong());
        ui.label(route(active.backend, active.polish));
        ui.colored_label(
            SOFT,
            format!(
                "Микрофон: {}",
                if active.device.is_empty() {
                    "системный"
                } else {
                    &active.device
                }
            ),
        );
        if !st.note.is_empty() && !installing {
            ui.label(&st.note);
        }
        if !st.stream_text.is_empty() {
            ui.label(&st.stream_text);
        }
        drop(st);
        if !needs {
            ui.label(format!(
                "Поставьте курсор в поле ввода. {} — начать запись, ещё раз — вставить текст.",
                active.hotkey
            ));
        }
        let mut changed = ui
            .checkbox(
                &mut self.edit.tray_click_dictates,
                "Левый клик в трее — запись и остановка",
            )
            .changed();
        changed |= ui
            .checkbox(&mut self.edit.floating_mic, "Микрофон поверх окон")
            .changed();
        if changed {
            self.mouse_settings(false);
        }
        ui.add_space(5.);
        ui.separator();
        ui.strong("Настройка диктовки");
        ui.label(if cfg!(feature="bundled") {"TinyASR уже в программе. Автонастройка проверит файлы и включит локальную диктовку."}else{"Без готового движка автонастройка скачает TinyASR. При наличии только ключа OpenRouter выберет облачное распознавание."});
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(enabled, egui::Button::new("Настроить автоматически"))
                .clicked()
            {
                self.auto_setup(ctx);
            }
            if ui.button("Проверить звук и модели").clicked() {
                self.tab = 6;
                self.check(ctx);
            }
        });
        ui.collapsing("Дополнительная пунктуация и ключи",|ui| {
            ui.label("RUPunct Small улучшает пунктуацию. Для установки нужен интернет. Распознавание работает и без этого пакета.");
            if ui.add_enabled(enabled,egui::Button::new("Установить TinyASR + RUPunct Small")).clicked() {self.install(ctx);}
            ui.hyperlink_to("Получить ключ OpenRouter", "https://openrouter.ai/settings/keys");
            ui.hyperlink_to("Получить ключ Google AI Studio", "https://aistudio.google.com/apikey");
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong("Последняя диктовка");
            if ui.small_button("Обновить сводку").clicked() {
                self.state.lock().unwrap().last_meta = Self::summary(&self.p);
            }
        });
        let st = self.state.lock().unwrap();
        ui.colored_label(SOFT, &st.last_meta);
        if !st.last.is_empty() {
            if ui.button("Скопировать результат").clicked() {
                ctx.copy_text(st.last.clone());
            }
            ui.label(&st.last);
        }
    }

    fn mouse_settings(&mut self, reset: bool) {
        let mut active = self.active.write().unwrap();
        let mut next = active.clone();
        next.apply_mouse(&self.edit, reset);
        match next.save(&self.p.config) {
            Ok(()) => {
                *active = next;
                let p = active.floating_position;
                self.tray.set_usage(
                    active.tray_click_dictates,
                    active.floating_mic,
                    p.map(|v| v[0]),
                    p.map(|v| v[1]),
                );
                self.msg = if reset {
                    "Кнопка возвращена в правый нижний угол"
                } else {
                    "Управление мышью сохранено"
                }
                .into();
            }
            Err(e) => self.msg = format!("Ошибка сохранения: {e:#}"),
        }
        self.edit.apply_mouse(&active, false);
        self.edit.floating_position = active.floating_position;
    }
    pub(super) fn mouse(&mut self, ui: &mut Ui) {
        ui.strong("Мышь и трей");
        ui.colored_label(SOFT,"Эти переключатели работают сразу. Правый клик на микрофоне рядом с часами открывает меню. Если значка нет, раскройте скрытые значки Windows.");
        let mut changed = ui
            .checkbox(
                &mut self.edit.tray_click_dictates,
                "Левый клик в трее — запись и остановка",
            )
            .changed();
        changed |= ui
            .checkbox(
                &mut self.edit.floating_mic,
                "Плавающий микрофон поверх окон",
            )
            .changed();
        ui.label("Кнопку «Диктовать» можно перетащить мышью.");
        let reset = ui.button("Показать кнопку в правом нижнем углу").clicked();
        ui.separator();
        ui.strong("Виджет записи");
        if ui
            .checkbox(
                &mut self.edit.widget_enabled,
                "Показывать виджет во время записи",
            )
            .changed()
        {
            changed = true;
            if !self.edit.widget_enabled {
                self.edit.widget_pinned = false;
            }
        }
        if ui
            .checkbox(
                &mut self.edit.widget_pinned,
                "Оставлять виджет после диктовки",
            )
            .changed()
        {
            changed = true;
            if self.edit.widget_pinned {
                self.edit.widget_enabled = true;
            }
        }
        if changed || reset {
            self.mouse_settings(reset);
        }
        ui.label("Виджет появляется справа вверху. Нажмите на него для старта или остановки. Во время живого ввода текст виден при демонстрации экрана.");
        ui.separator();
    }
    pub(super) fn check(&self, ctx: &egui::Context) {
        {
            let mut s = self.state.lock().unwrap();
            if s.checking {
                return;
            }
            s.checking = true;
            s.check = "Проверяю устройство и загружаю модель…".into();
        }
        let (st, ct, p, cfg) = (
            self.state.clone(),
            ctx.clone(),
            self.p.clone(),
            self.active.read().unwrap().clone(),
        );
        thread::spawn(move || {
            let device=recorder::describe(&cfg.device).unwrap_or_else(|e|format!("Микрофон: {e:#}. Выберите другое устройство в разделе «Звук» и разрешите доступ к микрофону в Windows."));
            let engine = match engine::Engine::load(&p.models, cfg.threads) {
                Ok(_) => "TinyASR: проверен и загружен".into(),
                Err(e) => format!("TinyASR: {e:#}. Нажмите «Настроить автоматически»."),
            };
            let punct = if punct::verified(&p.models.join("rupunct")) {
                "файлы проверены"
            } else {
                "не установлен или повреждён (необязательно)"
            };
            let giga = if cfg.backend == Backend::GigaAm {
                if service::health().is_ok() {
                    "\nGigaAM: отвечает"
                } else {
                    "\nGigaAM: нет ответа"
                }
            } else {
                ""
            };
            let mut s = st.lock().unwrap();
            s.check = format!("{device}\n{engine}\nRUPunct: {punct}{giga}");
            s.checking = false;
            ct.request_repaint();
        });
    }
    pub(super) fn diagnostics(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.heading("Проверка");
        ui.label("Проверяет выбранное устройство и файлы моделей без записи голоса.");
        let checking = self.state.lock().unwrap().checking;
        if ui
            .add_enabled(!checking, egui::Button::new("Проверить микрофон и модели"))
            .clicked()
        {
            self.check(ctx);
        }
        let report = self.state.lock().unwrap().check.clone();
        if !report.is_empty() {
            ui.label(&report);
        }
        if ui.button("Выбрать микрофон").clicked() {
            self.tab = 2;
        }
        ui.separator();
        ui.strong("События");
        if ui.button("Последние 20 событий").clicked() {
            self.history = fs::read_to_string(&self.p.log)
                .map(|t| {
                    t.lines()
                        .rev()
                        .take(20)
                        .map(|s| {
                            s.replace("record_start", "Начало записи")
                                .replace("transcription_ready", "Текст получен")
                                .replace("transcription_error", "Ошибка диктовки")
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_else(|_| "Журнал пока пуст".into());
        }
        if !self.history.is_empty() {
            ui.monospace(&self.history);
        }
        ui.collapsing("Папки и файлы", |ui| {
            ui.label(format!(
                "Настройки: {}\nМодели: {}\nЖурнал: {}",
                self.p.config.display(),
                self.p.models.display(),
                self.p.log.display()
            ));
        });
    }
}
