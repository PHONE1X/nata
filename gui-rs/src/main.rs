mod audio;
mod caps;
mod config;
mod keyfile;
mod polish;
mod recognition;
mod runtime;
mod ui;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn last_message(raw: &str) -> String {
    let fields: BTreeMap<_, _> = raw.lines().filter_map(|s| s.split_once('\t')).collect();
    if fields.contains_key("empty") {
        return "Ещё нет завершённых записей в журнале Voxline.".into();
    }
    if fields.is_empty() {
        return raw.to_owned();
    }
    let mut parts = Vec::new();
    for (key, caption) in [
        ("when", "Время"),
        ("stt", "Распознавание"),
        ("mode", "Режим"),
        ("model", "Модель"),
        ("total", "Длительность, с"),
        ("status", "Статус"),
        ("reason", "Причина"),
        ("transcript", "Результат"),
        ("recognized", "Результат"),
        ("text", "Сводка Voxline"),
    ] {
        if let Some(value) = fields.get(key).filter(|v| !v.is_empty()) {
            parts.push(format!("{caption}: {value}"))
        }
    }
    if parts.is_empty() {
        raw.to_owned()
    } else {
        parts.join("\n")
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn expand_home(value: &str) -> PathBuf {
    if let Some(tail) = value.strip_prefix("~/") {
        return home_dir().join(tail);
    }
    PathBuf::from(value)
}

fn polish_key_present() -> bool {
    let p = expand_home(&config::get(
        "POLISH_KEY_FILE",
        "~/.config/opencode/keys/google-aistudio.key",
    ));
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

fn key_slot_present(slot: &str) -> bool {
    runtime::key_status()
        .map(|s| s.contains(&format!("{slot}: сохранён")))
        .unwrap_or(false)
}

fn gemini_key_present() -> bool {
    polish_key_present() || key_slot_present("gemini")
}

fn local_whisper_ready() -> bool {
    let model = config::get("MODEL", "ggml-large-v3-turbo.bin");
    let dir = expand_home(&config::get("MODEL_DIR", "~/.local/share/whisper-dictate/models"));
    let p = if Path::new(&model).is_absolute() {
        PathBuf::from(model)
    } else {
        dir.join(model)
    };
    p.is_file()
}

fn rupunct_ready() -> bool {
    let d = home_dir().join(".local/share/whisper-dictate/rupunct");
    d.join("venv/bin/python").is_file()
        && d.join("polish-rupunct.py").is_file()
        && d.join("rupunct_small_int8.onnx").is_file()
}

/// Однокнопочная настройка: выбирает рабочий STT (локальный сервер → OpenRouter
/// по ключу → локальный whisper) и чистку (Gemini по ключу → локальные правила).
fn quick_setup(also_bind: bool, local_only: bool) -> Result<String, String> {
    let mut changes: Vec<(String, String)> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    if runtime::health(19002).is_ok() {
        changes.push((
            "CLOUD_URL".into(),
            "http://127.0.0.1:19002/v1/audio/transcriptions".into(),
        ));
        lines.push("STT: TinyASR — локальный сервер :19002 (быстро, без облака)".into());
    } else if local_only {
        return Err("TinyASR на :19002 не подтвердил готовность. Конфигурация не изменена; облако не выбрано.".into());
    } else if runtime::health(19001).is_ok() {
        changes.push((
            "CLOUD_URL".into(),
            "http://127.0.0.1:19001/v1/audio/transcriptions".into(),
        ));
        lines.push("STT: GigaAM v3 — локальный сервер :19001 (без облака)".into());
    } else if key_slot_present("openrouter") {
        changes.push((
            "CLOUD_URL".into(),
            "https://openrouter.ai/api/v1/audio/transcriptions".into(),
        ));
        changes.push((
            "STT".into(),
            "openrouter:openai/gpt-4o-mini-transcribe".into(),
        ));
        lines.push("STT: OpenRouter — openai/gpt-4o-mini-transcribe (облако, по ключу)".into());
    } else if local_whisper_ready() {
        changes.push(("STT".into(), "local".into()));
        lines.push("STT: локальный whisper.cpp (модель найдена)".into());
    } else {
        lines.push("STT: не выбран — нет локального сервера и ключа OpenRouter. Добавь ключ на странице «API-ключи» и нажми ещё раз.".into());
    }
    if local_only {
        let mode = if rupunct_ready() {
            "small"
        } else if config::get("POLISH", "off") == "rules" {
            "rules"
        } else {
            "off"
        };
        changes.push(("POLISH".into(), mode.into()));
        let what = if mode == "small" {
            "RUPunct Small — локальная пунктуация/регистр"
        } else if mode == "rules" {
            "локальные правила"
        } else {
            "без чистки"
        };
        lines.push(format!("Чистка: {what}; текст в Gemini не отправляется. Облачный режим можно включить отдельно."));
    } else if gemini_key_present() {
        changes.push(("POLISH".into(), "on".into()));
        lines.push("Чистка: Gemini (облако) — ключ Google найден".into());
    } else {
        changes.push(("POLISH".into(), "rules".into()));
        lines.push("Чистка: локальные правила — без ключей и без сети (Gemini можно включить позже, добавив ключ Google)".into());
    }
    let saved = ui::save(changes)?;
    lines.push(saved);
    if also_bind {
        match runtime::setup(&["bind", "apply", "--key", "SUPER + U"]) {
            Ok(t) if t.trim().is_empty() => lines.push("Горячая клавиша SUPER+U: привязана (или уже была).".into()),
            Ok(t) => lines.push(format!("Горячая клавиша SUPER+U: {t}")),
            Err(e) => lines.push(format!("Горячая клавиша SUPER+U: не удалось — {e}")),
        }
    }
    lines.push("Открой страницу заново, чтобы увидеть обновлённые значения.".into());
    Ok(lines.join("\n"))
}

fn overview() -> gtk::Box {
    let p = ui::page(
        "Обзор",
        "Voxline · голосовая диктовка для Wayland. Открытие настроек не включает микрофон.",
    );
    let g = ui::group(&p, "Последний запуск");
    let result = ui::output(&g);
    let b = ui::action(&g, "Обновить сводку");
    let r = result.clone();
    b.connect_clicked(move |b| {
        ui::job(b, &r, || {
            runtime::setup(&["last"]).map(|s| last_message(&s))
        })
    });
    // Safe: 'last' reads the application journal only. No recording, probes, or mutation.
    ui::job(&b, &result, || {
        runtime::setup(&["last"]).map(|s| last_message(&s))
    });
    let quick = ui::group(&p, "Быстрая настройка в один клик");
    ui::note(&quick, "Выбирает рабочий вариант сама: локальный сервер TinyASR/GigaAM, если он запущен; иначе OpenRouter (нужен ключ); иначе локальный whisper. Чистка: Gemini при наличии ключа Google, иначе локальные правила без сети. Ключи и серверы не устанавливает.");
    let bind_box = gtk::CheckButton::with_label("Также привязать горячую клавишу SUPER+U (Hyprland)");
    quick.append(&bind_box);
    let qout = ui::output(&quick);
    let qbtn = ui::action(&quick, "Настроить всё автоматически");
    let qbind = bind_box.clone();
    let qout_a = qout.clone();
    qbtn.connect_clicked(move |b| {
        let bind = qbind.is_active();
        let out_label = qout_a.clone();
        ui::job(b, &out_label, move || quick_setup(bind, false));
    });
    let inst = ui::action(&quick, "Установить и настроить всё локально: TinyASR + RUPunct Small (1 клик)");
    let ibind = bind_box.clone();
    let qout_b = qout.clone();
    inst.connect_clicked(move |b| {
        let bind = ibind.is_active();
        let out_label = qout_b.clone();
        ui::job(b, &out_label, move || {
            let mut msg = String::new();
            msg.push_str("Устанавливаю локальный TinyASR (~40 МБ, сборка Rust)…\n");
            msg.push_str(&runtime::setup(&["tinyasr", "install"])?);
            msg.push_str("\nУстанавливаю RUPunct Small (~30 МБ, onnxruntime+tokenizers в venv)…\n");
            msg.push_str(&runtime::setup(&["rupunct", "install"])?);
            msg.push('\n');
            msg.push_str(&quick_setup(bind, true)?);
            Ok(msg)
        });
    });
    for (url, label) in [
        ("https://openrouter.ai/settings/keys", "Получить ключ OpenRouter ↗"),
        ("https://aistudio.google.com/apikey", "Получить ключ Google AI Studio ↗"),
    ] {
        let l = gtk::LinkButton::with_label(url, label);
        l.set_halign(gtk::Align::Start);
        quick.append(&l);
    }
    ui::note(&quick, "Ключ OpenRouter нужен только если нет локального STT-сервера (облачное распознавание). Ключ Google AI Studio включает облачную чистку Gemini; без ключей работает локальная связка TinyASR + RUPunct Small (или правила).");
    let g = ui::group(&p, "Автонастройка");
    ui::note(&g,"План только читает сведения о системе. Применение может скачать модели, изменить распознавание и запросить установку ускорителя. После применения заново откройте настройки, чтобы перечитать изменённые значения.");
    let out = ui::output(&g);
    ui::setup_button(&g, &out, "Показать план", &["plan"]);
    let allow = gtk::CheckButton::with_label("Разрешаю автонастройке изменить конфигурацию");
    g.append(&allow);
    for (title, mode) in [
        ("Настроить локальный Whisper", "local"),
        ("Настроить OpenRouter", "cloud"),
    ] {
        let b = ui::action(&g, title);
        b.set_sensitive(false);
        let weak = b.downgrade();
        allow.connect_toggled(move |c| {
            if let Some(b) = weak.upgrade() {
                b.set_sensitive(c.is_active())
            }
        });
        let out = out.clone();
        let allow = allow.clone();
        b.connect_clicked(move |b| {
            if allow.is_active() {
                ui::job(b, &out, move || runtime::setup(&["auto", mode]));
            }
        });
    }
    p
}
fn keys() -> gtk::Box {
    let page = ui::page(
        "API-ключи",
        "Введённый ключ не показывается в журнале, конфиге или аргументах процессов.",
    );
    for (slot, title) in [
        ("openrouter", "OpenRouter · распознавание"),
        ("gemini", "Google AI Studio · Gemini"),
    ] {
        let g = ui::group(&page, title);
        let (url, link_label) = if slot == "openrouter" {
            ("https://openrouter.ai/settings/keys", "Получить ключ OpenRouter ↗")
        } else {
            ("https://aistudio.google.com/apikey", "Получить ключ Google AI Studio ↗")
        };
        let link = gtk::LinkButton::with_label(url, link_label);
        link.set_halign(gtk::Align::Start);
        g.append(&link);
        let e = gtk::PasswordEntry::new();
        e.set_show_peek_icon(false);
        e.set_placeholder_text(Some("Вставьте новый ключ"));
        e.set_hexpand(true);
        g.append(&e);
        let create = gtk::CheckButton::with_label(
            "Дополнительно создать файл ключа Google для чистки (только если отсутствует)",
        );
        if slot == "gemini" {
            g.append(&create);
            ui::note(&g,"Необязательно: создаёт ~/.config/opencode/keys/google-aistudio.key с правами 0600. Только при явном выборе, только стандартный путь. Существующий файл OpenCode останется без изменений.");
        }
        let b = ui::action(&g, "Сохранить в Voxline");
        let out = ui::output(&g);
        b.connect_clicked(move|b|{
            let v=zeroize::Zeroizing::new(e.text().to_string());e.set_text("");let also=slot=="gemini" && create.is_active();
            ui::job(b,&out,move||{
                let target=if also {
                    let p=keyfile::standard()?;
                    let configured=config::get("POLISH_KEY_FILE",p.to_str().ok_or("Путь не UTF-8")?);
                    if std::path::Path::new(&configured)!=p {return Err("Путь POLISH_KEY_FILE отличается от стандартного. Дополнительная запись отменена.".into())} Some(p)
                } else{None};
                let msg=runtime::set_key(slot,v.to_string())?;
                if let Some(path)=target{match keyfile::provision(&path,&v){Ok(())=>Ok(format!("{msg}. Отдельный файл чистки создан (0600).")),Err(err)=>Err(format!("Ключ в Voxline сохранён. Отдельный файл: {err}"))}}else{Ok(msg)}
            });
        });
    }
    let g = ui::group(&page, "Что настроено");
    let r = ui::output(&g);
    let b = ui::action(&g, "Проверить без показа значений");
    b.connect_clicked(move |b| ui::job(b, &r, runtime::key_status));
    ui::note(&g,"Кнопки сохраняют через whisper-dictate-setup key: libsecret или secrets.env. В версии, читающей POLISH_KEY_FILE, это отдельный источник. Наличие файла проверьте на странице «Чистка текста»: GUI не перезаписывает существующий ключ OpenCode. Создание отдельного файла только по вашему выбору.");
    page
}
fn hotkey() -> gtk::Box {
    let page = ui::page(
        "Горячая клавиша",
        "SUPER + U · начать или закончить диктовку. Проверка привязки не нажимает сочетание.",
    );
    let g = ui::group(&page, "Hyprland");
    let r = ui::output(&g);
    ui::setup_button(&g, &r, "Проверить привязку", &["bind", "status"]);
    ui::setup_button(
        &g,
        &r,
        "Привязать SUPER + U",
        &["bind", "apply", "--key", "SUPER + U"],
    );
    ui::setup_button(&g, &r, "Удалить привязку Voxline", &["bind", "remove"]);
    ui::note(
        &g,
        "Не используется --force. Уже занятое сочетание GUI не перехватывает.",
    );
    let g = ui::group(&page, "Кнопка микрофона в баре Quickshell (опционально)");
    ui::note(
        &g,
        "По умолчанию индикатор в баре появляется только во время записи/обработки — как раньше. Включите, чтобы кнопка микрофона была видна в баре всегда: диктовку можно запускать и останавливать мышью без горячей клавиши, клик по бару не забирает фокус у целевого окна.",
    );
    let on = config::get("QS_BAR_MIC", "off");
    let cb = gtk::CheckButton::with_label("Всегда показывать кнопку микрофона в баре");
    cb.set_active(matches!(on.trim().to_ascii_lowercase().as_str(), "on" | "1" | "true" | "yes"));
    g.append(&cb);
    let out = ui::output(&g);
    let btn = ui::action(&g, "Сохранить настройку кнопки бара");
    let cbc = cb.clone();
    let out_a = out.clone();
    btn.connect_clicked(move |b| {
        let val = if cbc.is_active() { "on" } else { "off" };
        let out_b = out_a.clone();
        ui::job(b, &out_b, move || {
            ui::save(vec![("QS_BAR_MIC".into(), val.into())])
        });
    });
    page
}
fn checks() -> gtk::Box {
    let page=ui::page("Проверка","Рекомендации и последние события. Журнал показывается только по запросу и остаётся на устройстве.");
    let g = ui::group(&page, "Состояние установки");
    let r = ui::output(&g);
    ui::setup_button(&g, &r, "Самопроверка Voxline", &["status"]);
    let g = ui::group(&page, "Журнал");
    let r = ui::output(&g);
    ui::action(&g, "Показать последние события")
        .connect_clicked(move |b| ui::job(b, &r, runtime::log_tail));
    let g = ui::group(&page, "Quickshell ii");
    let r = ui::output(&g);
    ui::setup_button(&g, &r, "Проверить интеграцию", &["qs", "ii", "status"]);
    ui::note(
        &g,
        "Существующий виджет и конфигурация Quickshell не меняются.",
    );
    page
}
/// Постоянная строка состояния с большой кнопкой микрофона: доступная
/// альтернатива горячей клавише для тех, кому трудно нажимать несколько
/// клавиш одновременно. Клик запускает `whisper-dictate --ui-toggle`.
fn dictation_bar() -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    bar.set_margin_top(8);
    bar.set_margin_bottom(8);
    bar.set_margin_start(14);
    bar.set_margin_end(14);

    let btn = gtk::Button::new();
    btn.set_size_request(250, 46);
    btn.add_css_class("voxline-record");
    btn.add_css_class("suggested-action");
    btn.set_tooltip_text(Some(
        "Начать или остановить диктовку мышью. При запуске из окна Voxline фокус вернётся в предыдущее окно.",
    ));
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.set_halign(gtk::Align::Center);
    let icon = gtk::Image::from_icon_name("audio-input-microphone-symbolic");
    icon.set_pixel_size(22);
    let label = gtk::Label::new(Some("Начать диктовку"));
    label.add_css_class("heading");
    content.append(&icon);
    content.append(&label);
    btn.set_child(Some(&content));
    btn.update_property(&[gtk::accessible::Property::Label("Начать диктовку")]);

    let status = gtk::Label::builder()
        .label("Готова. Кнопка или горячая клавиша — начать диктовку.")
        .xalign(0.)
        .hexpand(true)
        .wrap(true)
        .build();
    bar.append(&btn);
    bar.append(&status);

    let busy = Rc::new(Cell::new(false));
    {
        let btn = btn.clone();
        let label = label.clone();
        let icon = icon.clone();
        let status = status.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let st = runtime::dictation_state();
            if st.active {
                label.set_text("Остановить и вставить");
                icon.set_icon_name(Some("media-playback-stop-symbolic"));
                btn.remove_css_class("suggested-action");
                btn.add_css_class("destructive-action");
                btn.update_property(&[gtk::accessible::Property::Label("Остановить и вставить")]);
                let target = if st.target.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", st.target)
                };
                status.set_text(&format!(
                    "● Идёт запись{target} — нажмите кнопку ещё раз, чтобы остановить."
                ));
            } else if st.processing {
                label.set_text("Начать диктовку");
                icon.set_icon_name(Some("audio-input-microphone-symbolic"));
                btn.remove_css_class("destructive-action");
                btn.add_css_class("suggested-action");
                btn.update_property(&[gtk::accessible::Property::Label("Начать диктовку")]);
                status.set_text("Распознавание…");
            } else {
                label.set_text("Начать диктовку");
                icon.set_icon_name(Some("audio-input-microphone-symbolic"));
                btn.remove_css_class("destructive-action");
                btn.add_css_class("suggested-action");
                btn.update_property(&[gtk::accessible::Property::Label("Начать диктовку")]);
                status.set_text("Готова. Кнопка или горячая клавиша — начать диктовку.");
            }
            glib::ControlFlow::Continue
        });
    }
    {
        let status = status.clone();
        let busy = busy.clone();
        btn.connect_clicked(move |_| {
            if busy.get() {
                return;
            }
            busy.set(true);
            match runtime::toggle_dictation() {
                Ok(_) => status.set_text("Команда отправлена…"),
                Err(e) => status.set_text(&format!("Не удалось запустить диктовку: {e}")),
            }
            let busy = busy.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                busy.set(false);
            });
        });
    }
    bar
}

fn window(app: &adw::Application) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    let style = gtk::CssProvider::new();
    style.load_from_data("
        button.voxline-record.suggested-action { background-color: #62e4d6; color: #10212e; }
        button.voxline-record.destructive-action { background-color: #ff837a; color: #10212e; }
    ");
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Настройки Voxline")
        .icon_name("io.github.phone1x.Nata")
        .default_width(930)
        .default_height(700)
        .build();
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let head = adw::HeaderBar::new();
    let title = adw::WindowTitle::new("Voxline", "Голосовая диктовка");
    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 9);
    let svg = glib::Bytes::from_static(include_bytes!("../data/io.github.phone1x.Nata.svg"));
    if let Ok(texture) = gtk::gdk::Texture::from_bytes(&svg) {
        let icon = gtk::Image::from_paintable(Some(&texture));
        icon.set_pixel_size(32);
        brand.append(&icon);
    }
    brand.append(&title);
    head.set_title_widget(Some(&brand));
    let menu = gtk::Button::from_icon_name("sidebar-show-symbolic");
    menu.set_tooltip_text(Some("Разделы настроек"));
    head.pack_start(&menu);
    outer.append(&head);
    let stack = gtk::Stack::new();
    stack.set_vhomogeneous(false);
    stack.set_hhomogeneous(false);
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    for (id, title, form) in [
        ("overview", "Обзор", overview()),
        ("speech", "Распознавание", recognition::build()),
        ("audio", "Запись звука", audio::build()),
        ("polish", "Чистка текста", polish::build()),
        ("keys", "API-ключи", keys()),
        ("hotkey", "Горячая клавиша", hotkey()),
        ("checks", "Проверка", checks()),
    ] {
        let wrap = adw::Clamp::new();
        wrap.set_maximum_size(740);
        wrap.set_child(Some(&form));
        let sc = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&wrap)
            .build();
        stack.add_titled(&sc, Some(id), title);
    }
    // Window actions only: never reserve global combinations in Hyprland.
    for (i, id) in [
        "overview", "speech", "audio", "polish", "keys", "hotkey", "checks",
    ]
    .into_iter()
    .enumerate()
    {
        let a = gio::SimpleAction::new(id, None);
        let s = stack.downgrade();
        a.connect_activate(move |_, _| {
            if let Some(s) = s.upgrade() {
                s.set_visible_child_name(id)
            }
        });
        win.add_action(&a);
        let accel = format!("<Alt>{}", i + 1);
        app.set_accels_for_action(&format!("win.{id}"), &[&accel]);
    }
    let sidebar = gtk::StackSidebar::new();
    sidebar.set_stack(&stack);
    sidebar.set_width_request(176);
    let flap = adw::Flap::new();
    flap.set_vexpand(true);
    flap.set_hexpand(true);
    flap.set_fold_policy(adw::FlapFoldPolicy::Auto);
    flap.set_content(Some(&stack));
    flap.set_flap(Some(&sidebar));
    flap.set_separator(Some(&gtk::Separator::new(gtk::Orientation::Vertical)));
    flap.set_reveal_flap(true);
    menu.set_visible(false);
    let m = menu.clone();
    flap.connect_folded_notify(move |f| {
        m.set_visible(f.is_folded());
        f.set_reveal_flap(!f.is_folded());
    });
    let weak = flap.downgrade();
    menu.connect_clicked(move |_| {
        if let Some(f) = weak.upgrade() {
            f.set_reveal_flap(!f.reveals_flap());
        }
    });
    let weak = flap.downgrade();
    stack.connect_visible_child_notify(move |_| {
        if let Some(f) = weak.upgrade() {
            if f.is_folded() {
                f.set_reveal_flap(false)
            }
        }
    });
    outer.append(&flap);
    outer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    outer.append(&dictation_bar());
    win.set_content(Some(&outer));
    win.present();
}
fn preview_window(app: &adw::Application, path: String) {
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Voxline · живой текст")
        .default_width(760)
        .default_height(220)
        .build();
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 8);
    outer.set_margin_top(14);
    outer.set_margin_bottom(14);
    outer.set_margin_start(16);
    outer.set_margin_end(16);
    let head = gtk::Label::builder()
        .label("● Живой текст · TinyASR streaming (повышенная нагрузка на CPU)")
        .xalign(0.)
        .wrap(true)
        .build();
    head.add_css_class("heading");
    outer.append(&head);
    let text = gtk::Label::builder()
        .label("Слушаю…")
        .xalign(0.)
        .yalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    outer.append(&text);
    win.set_content(Some(&outer));
    win.present();
    let weak = win.downgrade();
    let text_lbl = text.clone();
    let mut closing = false;
    let win_close = win.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
        let Some(_w) = weak.upgrade() else { return glib::ControlFlow::Break };
        let data = std::fs::read_to_string(&path).unwrap_or_default();
        let mut it = data.splitn(2, '\n');
        let status = it.next().unwrap_or("").trim();
        let body = it.next().unwrap_or("").trim();
        match status {
            "recording" => {
                let shown = if body.chars().count() > 1300 {
                    format!("…{}", body.chars().rev().take(1300).collect::<String>().chars().rev().collect::<String>())
                } else { body.to_owned() };
                text_lbl.set_text(if shown.is_empty() { "Слушаю…" } else { &shown });
            }
            "done" => {
                text_lbl.set_text(if body.is_empty() { "Готово" } else { body });
                if !closing {
                    closing = true;
                    let w = win_close.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || { w.close(); });
                }
            }
            "error" => {
                text_lbl.set_text(if body.is_empty() { "Ошибка стриминга" } else { body });
                if !closing {
                    closing = true;
                    let w = win_close.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_millis(3500), move || { w.close(); });
                }
            }
            "cancelled" => { win_close.close(); return glib::ControlFlow::Break; }
            _ => {}
        }
        glib::ControlFlow::Continue
    });
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--version") => {
            println!("whisper-dictate-gui {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("whisper-dictate-gui [--help|--version]\nБез аргументов: открыть настройки Voxline. Эти два флага не запускают GTK, микрофон или сервисы.\n--preview FILE: окно живого предпросмотра (запускает Voxline при STREAMING=on).");
            return glib::ExitCode::SUCCESS;
        }
        Some("--preview") => {
            let Some(path) = args.get(2).cloned() else {
                eprintln!("--preview требует путь к state-файлу");
                return glib::ExitCode::FAILURE;
            };
            let app = adw::Application::builder()
                .application_id("io.github.phone1x.Nata.preview")
                .flags(gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.connect_activate(move |app| preview_window(app, path.clone()));
            return app.run_with_args::<&str>(&[]);
        }
        Some(_) => {
            eprintln!("Неизвестный аргумент. Используйте --help.");
            return glib::ExitCode::FAILURE;
        }
        None => {}
    }
    let app = adw::Application::builder()
        .application_id("io.github.phone1x.Nata")
        .flags(gio::ApplicationFlags::empty())
        .build();
    app.connect_activate(window);
    app.run()
}

#[cfg(test)]
mod tests {
    #[test]
    fn last_is_metadata_not_transcription() {
        let s = super::last_message("when\t01:00\nstt\tlocal\ntext\tСводка");
        assert!(s.contains("Сводка Voxline: Сводка"));
        assert!(!s.contains("Результат: Сводка"))
    }
    #[test]
    fn handles_empty_last() {
        assert!(super::last_message("empty\t1").contains("нет завершённых"))
    }
}
