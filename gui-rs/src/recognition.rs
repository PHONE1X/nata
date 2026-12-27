use crate::{caps, config, runtime, ui};
use gtk::glib;
use gtk::prelude::*;
use std::sync::mpsc;

const DEFAULT_MODEL: &str = "ggml-large-v3-turbo.bin";
const DEFAULT_DIR: &str = "~/.local/share/whisper-dictate/models";
const CLOUD_MODEL: &str = "openai/gpt-4o-mini-transcribe";
const OFFICIAL_URL: &str = "https://openrouter.ai/api/v1/audio/transcriptions";
const MODELS: &[&str] = &[
    DEFAULT_MODEL,
    "ggml-large-v3-turbo-q5_0.bin",
    "ggml-large-v3.bin",
    "ggml-medium.bin",
    "ggml-small.bin",
    "ggml-base.bin",
    "ggml-silero-v5.1.2.bin",
];
const BACKENDS: &[&str] = &["auto", "vulkan", "cpu", "hip", "cuda"];

fn kv(key: &str, value: &str) -> (String, String) {
    (key.into(), value.into())
}
fn base(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn local_tail(url: &str) -> Option<&str> {
    for prefix in ["http://127.0.0.1:19001", "http://127.0.0.1:19002"] {
        if let Some(tail) = url.strip_prefix(prefix) {
            if valid_tail(tail) {
                return Some(tail);
            }
        }
    }
    None
}

fn valid_tail(tail: &str) -> bool {
    (tail.is_empty() || tail.starts_with('/'))
        && !tail.contains(['?', '#', '\\', '@', '%'])
        && !tail.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn choose_path(group: &gtk::Box, target: &gtk::Entry, folder: bool) {
    let pick = ui::action(
        group,
        if folder {
            "Выбрать папку…"
        } else {
            "Выбрать файл…"
        },
    );
    let target = target.clone();
    pick.connect_clicked(move |_| {
        let parent = target.root().and_then(|w| w.downcast::<gtk::Window>().ok());
        let dialog = gtk::FileChooserNative::new(
            Some(if folder {
                "Папка моделей"
            } else {
                "Файл whisper"
            }),
            parent.as_ref(),
            if folder {
                gtk::FileChooserAction::SelectFolder
            } else {
                gtk::FileChooserAction::Open
            },
            Some("Выбрать"),
            Some("Отмена"),
        );
        let value = target.clone();
        dialog.connect_response(move |d, response| {
            if response == gtk::ResponseType::Accept {
                if let Some(path) = d.file().and_then(|f| f.path()) {
                    value.set_text(&path.to_string_lossy());
                }
            }
            d.destroy();
        });
        dialog.show();
    });
}

fn server(page: &gtk::Box, name: &str, port: u16, current: &str) {
    let host = base(port);
    let g = ui::group(page, name);
    ui::note(&g, &host);
    let out = ui::output(&g);
    for (title, verb) in [
        ("Статус службы", "status"),
        ("Запустить", "start"),
        ("Остановить", "stop"),
    ] {
        let b = ui::action(&g, title);
        let label = out.clone();
        b.connect_clicked(move |b| ui::job(b, &label, move || runtime::unit(port, verb)));
    }
    let b = ui::action(&g, "Проверка /health");
    let label = out.clone();
    b.connect_clicked(move |b| ui::job(b, &label, move || runtime::health(port)));

    let tail = local_tail(current).filter(|s| !s.is_empty() && *s != "/")
        .unwrap_or("/v1/audio/transcriptions");
    let full = format!("{host}{tail}");
    let url = ui::entry(&g, "CLOUD_URL (точный адрес сервера)", &full);
    ui::note(&g, "Сохраняется только CLOUD_URL. Путь указан явно: не подставляем /v1 или иной маршрут автоматически. Проверка /health не подтверждает совместимость распознавания. Движок вашей версии должен сам поддерживать этот адрес; сохранение не включает службу и не меняет STT.");
    let consent = gtk::CheckButton::with_label("Подтверждаю адрес и понимаю ограничения");
    g.append(&consent);
    if !caps::has("CLOUD_URL") {
        ui::note(&g, "Поддержка CLOUD_URL в установленном движке не обнаружена. Можно записать адрес для совместимой версии, но текущее распознавание может остаться облачным.");
    }
    ui::note(&g, "При использовании облачного STT движок может передать токен OpenRouter локальному серверу, если его реализация не исключает это. Интерфейс не отправляет токен при проверке или сохранении.");
    let save = ui::action(&g, "Использовать адрес этого сервера");
    save.set_sensitive(false);
    let button = save.clone();
    consent.connect_toggled(move |check| button.set_sensitive(check.is_active()));
    let output = out.clone();
    save.connect_clicked(move |b| {
        if !consent.is_active() { output.set_text("Сначала подтвердите адрес и ограничения."); return; }
        let value = url.text().trim().to_owned();
        if !matches!(value.strip_prefix(&host), Some(tail) if valid_tail(tail)) {
            output.set_text("Разрешён только точный loopback-адрес этого сервера без параметров и учётных данных.");
            return;
        }
        let unsupported = !caps::has("CLOUD_URL");
        ui::job(b, &output, move || {
            let saved = ui::save(vec![kv("CLOUD_URL", &value)])?;
            Ok(format!("{saved} {}", if unsupported {
                "Поддержка движком не подтверждена; STT не изменён."
            } else {
                "STT не изменён. Проверьте конфигурацию движка."
            }))
        });
    });
}

fn local_whisper(page: &gtk::Box, stt: &str) {
    let g = ui::group(page, "whisper.cpp • локально");
    ui::note(&g, "Выбор whisper.cpp не включает серверы выше. Локальные модели также могут использоваться для резерва при ошибке облака.");
    let backend = config::get("WHISPER_BACKEND", "auto");
    let accel =
        gtk::DropDown::from_strings(&["Авто", "Vulkan", "CPU", "ROCm (AMD)", "CUDA (NVIDIA)"]);
    accel.set_selected(BACKENDS.iter().position(|v| *v == backend).unwrap_or(0) as u32);
    g.append(&accel);
    let out = ui::output(&g);
    ui::setup_button(&g, &out, "Обнаружить GPU и рекомендуемый backend", &["gpu"]);
    ui::setup_button(&g, &out, "Статус ускорителей", &["accel", "status"]);
    ui::note(
        &g,
        "Нужный пакет ускорителя устанавливается отдельно; CPU доступен без него.",
    );

    let dir = config::get("MODEL_DIR", DEFAULT_DIR);
    let path = ui::entry(&g, "Папка моделей", &dir);
    choose_path(&g, &path, true);
    let old_model = config::get("MODEL", DEFAULT_MODEL);
    ui::note(
        &g,
        "Выберите установленный ggml-файл либо впишите свой абсолютный путь.",
    );
    let model = ui::entry(&g, "MODEL", &old_model);
    choose_path(&g, &model, false);
    let choices = &MODELS[..MODELS.len() - 1];
    let choice = gtk::DropDown::from_strings(choices);
    if let Some(idx) = choices.iter().position(|v| *v == old_model) {
        choice.set_selected(idx as u32);
    } else {
        choice.set_selected(gtk::INVALID_LIST_POSITION);
    }
    let entry = model.clone();
    choice.connect_selected_notify(move |s| {
        if let Some(item) = choices.get(s.selected() as usize) {
            entry.set_text(item);
        }
    });
    g.append(&choice);

    let apply = ui::action(&g, "Сохранить параметры whisper.cpp");
    let (a, m, d, label) = (accel.clone(), model.clone(), path.clone(), out.clone());
    apply.connect_clicked(move |b| {
        let (backend, file, dir) = (
            BACKENDS[a.selected() as usize],
            m.text().trim().to_owned(),
            d.text().trim().to_owned(),
        );
        if file.is_empty() || dir.is_empty() {
            label.set_text("Укажите модель и папку.");
            return;
        }
        ui::job(b, &label, move || {
            ui::save(vec![
                kv("WHISPER_BACKEND", backend),
                kv("MODEL_DIR", &dir),
                kv("MODEL", &file),
            ])
        });
    });

    let download = gtk::DropDown::from_strings(MODELS);
    g.append(&download);
    let b = ui::action(&g, "Скачать выбранную модель (в сохранённую папку)");
    let label = out.clone();
    b.connect_clicked(move |b| {
        let Some(name) = MODELS.get(download.selected() as usize).copied() else {
            return;
        };
        ui::job(b, &label, move || {
            runtime::setup(&["whisper-models", "download", name])
        });
    });
    ui::setup_button(
        &g,
        &out,
        "Статус моделей и VAD",
        &["whisper-models", "status"],
    );

    let switch = ui::action(&g, "Выбрать локальный whisper.cpp");
    if stt == "local" {
        switch.set_tooltip_text(Some("Локальный STT указан в конфигурации"));
    }
    let label = out.clone();
    switch.connect_clicked(move |b| {
        // Legacy Fish interprets a loopback URL before STT. Selecting whisper
        // must retire the old server URL; STT=local prevents cloud requests.
        ui::job(b, &label, move || ui::save(vec![
            kv("STT", "local"), kv("CLOUD_URL", OFFICIAL_URL), kv("LOCAL_STT", "on"),
        ]));
    });
}

fn cloud(page: &gtk::Box, stt: &str, current_url: &str) {
    let g = ui::group(page, "OpenRouter");
    ui::note(&g, "Для облачной транскрипции аудио отправляется в OpenRouter. Нужен ключ и достаточный баланс. Запрос списка моделей не загружает аудио.");
    let model = ui::entry(
        &g,
        "Модель",
        stt.strip_prefix("openrouter:").unwrap_or(CLOUD_MODEL),
    );
    let choices = gtk::DropDown::from_strings(&[]);
    g.append(&choices);
    let refresh = ui::action(&g, "Загрузить / обновить список моделей");
    let out = ui::output(&g);
    let items = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let ids = items.clone();
    let entry = model.clone();
    choices.connect_selected_notify(move |d| {
        if let Some(id) = ids.borrow().get(d.selected() as usize) {
            entry.set_text(id);
        }
    });

    let (out1, choices1, model1) = (out.clone(), choices.clone(), model.clone());
    refresh.connect_clicked(move |b| {
        b.set_sensitive(false);
        out1.set_text("Получаем список…");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(runtime::setup(&["stt-models", "--refresh"]));
        });
        let (button, label, list, sink, entry) = (
            b.clone(),
            out1.clone(),
            choices1.clone(),
            items.clone(),
            model1.clone(),
        );
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            match rx.try_recv() {
                Ok(Ok(reply)) => {
                    let old = entry.text().to_string();
                    let pairs: Vec<_> = reply
                        .lines()
                        .filter_map(|line| {
                            let mut parts = line.split('\t');
                            let id = parts.next()?.trim();
                            let name = parts.next()?;
                            let price = parts.next().unwrap_or("");
                            if id.is_empty() {
                                return None;
                            }
                            Some((id.to_owned(), format!("{name} · {id} {price}")))
                        })
                        .collect();
                    if pairs.is_empty() {
                        label.set_text("Список пуст; прежний выбор сохранён.");
                    } else {
                        sink.borrow_mut().clear();
                        let sl = gtk::StringList::new(
                            &pairs.iter().map(|p| p.1.as_str()).collect::<Vec<_>>(),
                        );
                        list.set_model(Some(&sl));
                        *sink.borrow_mut() = pairs.into_iter().map(|p| p.0).collect();
                        let pos = sink
                            .borrow()
                            .iter()
                            .position(|id| id == &old)
                            .map(|p| p as u32)
                            .unwrap_or(gtk::INVALID_LIST_POSITION);
                        list.set_selected(pos);
                        entry.set_text(&old);
                        label.set_text(
                            "Список обновлён (setup может вернуть кэш или резервный список).",
                        );
                    }
                }
                Ok(Err(err)) => label.set_text(&err),
                Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => label.set_text("Загрузка прервана."),
            }
            button.set_sensitive(true);
            glib::ControlFlow::Break
        });
    });
    let url = ui::entry(
        &g,
        "Доверенный URL для OpenRouter",
        if current_url == OFFICIAL_URL {
            current_url
        } else {
            OFFICIAL_URL
        },
    );
    ui::note(&g, "Для переключения с loopback разрешён только официальный HTTPS endpoint OpenRouter. Сохранение записывает официальный CLOUD_URL, чтобы прежний локальный адрес не остался выбранным.");
    let consent = gtk::CheckButton::with_label("Разрешаю передачу речи в OpenRouter");
    g.append(&consent);
    let apply = ui::action(&g, "Выбрать OpenRouter и сохранить модель");
    apply.set_sensitive(false);
    let button = apply.clone();
    consent.connect_toggled(move |c| button.set_sensitive(c.is_active()));
    let label = out.clone();
    apply.connect_clicked(move |b| {
        if !consent.is_active() {
            label.set_text("Сначала подтвердите передачу речи.");
            return;
        }
        let name = model.text().trim().to_owned();
        if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
            label.set_text("Укажите корректный идентификатор модели.");
            return;
        }
        if url.text().trim() != OFFICIAL_URL {
            label.set_text("Для OpenRouter допустим только официальный HTTPS endpoint.");
            return;
        }
        // Explicit cloud selection must not leave a previously saved loopback
        // override active, even if the current engine cannot use CLOUD_URL.
        let changes = vec![
            kv("STT", &format!("openrouter:{name}")),
            kv("CLOUD_URL", OFFICIAL_URL),
        ];
        ui::job(b, &label, move || ui::save(changes));
    });
}

pub fn build() -> gtk::Box {
    let page = ui::page(
        "Распознавание",
        "Локальные серверы, whisper.cpp и OpenRouter.",
    );
    let stt = config::get("STT", "");
    let url = config::get("CLOUD_URL", "");
    let overview = ui::group(&page, "Текущая конфигурация");
    let state = ui::note(&overview, &summary(&stt, &url));
    let refresh = ui::action(&overview, "Обновить состояние конфигурации");
    refresh.connect_clicked(move |b| {
        ui::job(b, &state, || {
            Ok(summary(
                &config::get("STT", ""),
                &config::get("CLOUD_URL", ""),
            ))
        });
    });
    let install_group = ui::group(&page, "Локальный TinyASR с нуля");
    ui::note(&install_group, "Скачает исходники TinyASR и русскую модель (~40 МБ), соберёт libtinyasr.so (нужен установленный Rust/cargo, git, ffmpeg) и запустит пользовательский сервис tinyasr-stt на :19002. Занимает 1–3 минуты, интернет нужен только для скачивания. Ключи не требуются.");
    let install_out = ui::output(&install_group);
    ui::setup_button(&install_group, &install_out, "Установить и запустить локальный TinyASR", &["tinyasr", "install"]);
    ui::note(&install_group, "После установки выбери адрес TinyASR ниже (или нажми «Настроить всё автоматически» на Обзоре). Установка в ~/.local/share/whisper-dictate/tinyasr и юнит ~/.config/systemd/user/tinyasr-stt.service; удалить: whisper-dictate-setup tinyasr uninstall.");
    server(&page, "GigaAM v3", 19001, &url);
    server(&page, "TinyASR", 19002, &url);
    local_whisper(&page, &stt);
    cloud(&page, &stt, &url);
    page
}

fn summary(stt: &str, url: &str) -> String {
    format!(
        "STT: {} · CLOUD_URL: {}",
        if stt.is_empty() {
            "не задан в файле (кейринг или значение движка)"
        } else {
            stt
        },
        if url.is_empty() {
            "не задан"
        } else if local_tail(url).is_some() || url == OFFICIAL_URL {
            url
        } else {
            "другой адрес (скрыт)"
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_loopback_and_path() {
        assert_eq!(local_tail("http://127.0.0.1:19001"), Some(""));
        assert_eq!(
            local_tail("http://127.0.0.1:19002/custom/path"),
            Some("/custom/path")
        );
        assert_eq!(local_tail("http://127.0.0.1:190011"), None);
        assert_eq!(local_tail("http://127.0.0.1:19001@evil.test"), None);
        assert_eq!(
            local_tail("http://127.0.0.1:19001/path?api_key=secret"),
            None
        );
        assert_eq!(local_tail("https://127.0.0.1:19001"), None);
    }
}
