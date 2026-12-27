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
use std::collections::BTreeMap;

fn last_message(raw: &str) -> String {
    let fields: BTreeMap<_, _> = raw.lines().filter_map(|s| s.split_once('\t')).collect();
    if fields.contains_key("empty") {
        return "Ещё нет завершённых записей в журнале Nata.".into();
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
        ("text", "Сводка Nata"),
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
fn overview() -> gtk::Box {
    let p = ui::page(
        "Обзор",
        "Nata · голосовая диктовка для Wayland. Открытие настроек не включает микрофон.",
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
        let b = ui::action(&g, "Сохранить в Nata");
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
                if let Some(path)=target{match keyfile::provision(&path,&v){Ok(())=>Ok(format!("{msg}. Отдельный файл чистки создан (0600).")),Err(err)=>Err(format!("Ключ в Nata сохранён. Отдельный файл: {err}"))}}else{Ok(msg)}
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
    ui::setup_button(&g, &r, "Удалить привязку Nata", &["bind", "remove"]);
    ui::note(
        &g,
        "Не используется --force. Уже занятое сочетание GUI не перехватывает.",
    );
    page
}
fn checks() -> gtk::Box {
    let page=ui::page("Проверка","Рекомендации и последние события. Журнал показывается только по запросу и остаётся на устройстве.");
    let g = ui::group(&page, "Состояние установки");
    let r = ui::output(&g);
    ui::setup_button(&g, &r, "Самопроверка Nata", &["status"]);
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
fn window(app: &adw::Application) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Настройки Nata")
        .default_width(930)
        .default_height(700)
        .build();
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let head = adw::HeaderBar::new();
    let title = adw::WindowTitle::new("Nata", "Голосовая диктовка");
    head.set_title_widget(Some(&title));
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
    win.set_content(Some(&outer));
    win.present();
}
fn main() -> glib::ExitCode {
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(|a| a.to_str())
    {
        Some("--version") => {
            println!("whisper-dictate-gui {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("whisper-dictate-gui [--help|--version]\nБез аргументов: открыть настройки Nata. Эти два флага не запускают GTK, микрофон или сервисы.");
            return glib::ExitCode::SUCCESS;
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
        assert!(s.contains("Сводка Nata: Сводка"));
        assert!(!s.contains("Результат: Сводка"))
    }
    #[test]
    fn handles_empty_last() {
        assert!(super::last_message("empty\t1").contains("нет завершённых"))
    }
}
