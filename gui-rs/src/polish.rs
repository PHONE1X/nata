//! Text post-processing is independent of speech recognition.
use crate::{caps, config, runtime, ui};
use gtk::prelude::*;
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Arc, Mutex},
};

type Fields = Vec<(String, String)>;

fn key_path(value: &str) -> Result<PathBuf, String> {
    const INVALID: &str =
        "Укажите абсолютный путь к файлу или путь начиная с ~/; не вводите сам ключ.";
    if value.chars().any(char::is_control) {
        return Err(INVALID.into());
    }
    if let Some(tail) = value.strip_prefix("~/") {
        if tail.is_empty() || tail.starts_with('/') {
            return Err(INVALID.into());
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("Домашний каталог не определён.")?;
        return Ok(home.join(tail));
    }
    let p = PathBuf::from(value);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(INVALID.into())
    }
}

fn check_key_file(value: &str) -> Result<String, String> {
    let path = key_path(value)?;
    let meta = std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "Файл ключа не найден.".to_owned(),
        std::io::ErrorKind::PermissionDenied => {
            "Не удалось получить сведения о файле: доступ запрещён.".to_owned()
        }
        _ => "Не удалось получить сведения о файле ключа.".to_owned(),
    })?;
    if meta.file_type().is_symlink() {
        return Err(
            "Путь указывает на символическую ссылку, а не непосредственно на файл ключа.".into(),
        );
    }
    if !meta.is_file() {
        return Err("Путь не указывает на обычный файл.".into());
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err("Права слишком широкие: доступ группы или других пользователей не допускается. Рекомендуются права 0600.".into());
    }
    if meta.len() == 0 {
        return Err("Файл ключа пуст.".into());
    }
    Ok("Файл найден, не пуст, права группы и других пользователей отсутствуют. Сам ключ не прочитан; его действительность не проверялась.".into())
}

fn valid_timeout(value: &str) -> bool {
    matches!(value.parse::<f64>(), Ok(n) if n.is_finite() && n > 0. && n <= 3600.)
}


fn expand_home(value: &str) -> PathBuf {
    if let Some(tail) = value.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return home.join(tail);
        }
    }
    PathBuf::from(value)
}

fn count_pair_lines(path: &PathBuf) -> usize {
    std::fs::read_to_string(path)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

fn count_tsv_rules(path: &PathBuf) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    if let Ok(s) = std::fs::read_to_string(path) {
        for line in s.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || !l.contains('\t') {
                continue;
            }
            if let Some((pat, _)) = l.split_once('\t') {
                if !pat.is_empty() {
                    seen.insert(pat.to_owned());
                }
            }
        }
    }
    seen.len()
}

fn processed_pairs(path: &PathBuf) -> usize {
    let Ok(s) = std::fs::read_to_string(path) else { return 0 };
    let Some(pos) = s.find("\"processed\"") else { return 0 };
    let tail = &s[pos + "\"processed\"".len()..];
    let digits: String = tail
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().unwrap_or(0)
}

fn learn_summary() -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let state_dir = home.join(".local/state/dictate");
    let mode = config::get("POLISH", "off");
    let learn = config::get("POLISH_LEARN", "off");
    let auto_switch = config::get("POLISH_AUTO_SWITCH", "off");
    let every = config::get("POLISH_LEARN_EVERY", "6");
    let target_s = config::get("POLISH_LEARN_TARGET", "15");
    let target: usize = target_s.parse().unwrap_or(15);
    let max_pairs = config::get("POLISH_LEARN_MAX_PAIRS", "30");
    let min_words = config::get("POLISH_MIN_WORDS", "5");
    let min_chars = config::get("POLISH_MIN_CHARS", "40");
    let auto_path = expand_home(&config::get(
        "POLISH_RULES_AUTO_FILE",
        "~/.config/whisper-dictate/polish-rules-auto.tsv",
    ));
    let user_path = expand_home(&config::get(
        "POLISH_RULES_FILE",
        "~/.config/whisper-dictate/polish-rules.tsv",
    ));
    let pairs = count_pair_lines(&state_dir.join("polish-pairs.jsonl"));
    let processed = processed_pairs(&state_dir.join("polish-learn.json"));
    let auto_rules = count_tsv_rules(&auto_path);
    let user_rules = count_tsv_rules(&user_path);
    let mode_txt = match mode.as_str() {
        "on" => "Gemini (облако)",
        "off" => "без чистки",
        "rules" => "локальные правила",
        "small" => "RUPunct Small (пунктуация/регистр, локально)",
        other => other,
    };
    let onoff = |v: &str| if matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true") { "вкл" } else { "выкл" };
    let mut out = format!(
        "Сейчас: {mode_txt} · обучение правил: {} · автопереключение: {} (каждые {every} пар, порог {target}, макс. пар {max_pairs}) · порог Gemini: {min_words} слов / {min_chars} симв. · пар: {pairs} (разобрано {processed}) · автоправил: {auto_rules} · ручных правил: {user_rules}",
        onoff(&learn),
        onoff(&auto_switch)
    );
    if mode == "rules" {
        out.push_str(" · Gemini для чистки не вызывается");
    } else if mode == "on" && onoff(&learn) == "вкл" {
        let left = target.saturating_sub(auto_rules);
        if onoff(&auto_switch) == "вкл" {
            out.push_str(&format!(" · автопереход на правила через {left} прав."));
        }
    } else if onoff(&learn) == "вкл" {
        out.push_str(" · обучение идёт только в режиме Gemini");
    }
    out
}

pub fn build() -> gtk::Box {
    let page = ui::page(
        "Обработка текста",
        "Что происходит с текстом после распознавания речи.",
    );
    let summary_group = ui::group(&page, "Статус чистки и обучения правил");
    let summary = ui::note(&summary_group, &learn_summary());
    let refresh = ui::action(&summary_group, "Обновить статус");
    let summary_for_btn = summary.clone();
    refresh.connect_clicked(move |_| summary_for_btn.set_text(&learn_summary()));
    ui::note(&summary_group, "Обучение: Gemini разбирает накопленные пары и сам заполняет файл автоправил. Когда правил станет достаточно, чистка переключается на локальные правила и перестаёт обращаться в облако. Пары — это текст твоих диктовок, они лежат локально в ~/.local/state/dictate/polish-pairs.jsonl.");
    let mode = ui::group(&page, "Режим обработки");
    let m0 = config::get("POLISH", "off");
    let raw = gtk::CheckButton::with_label("Исходный текст — без дополнительной обработки");
    let gemini = gtk::CheckButton::with_label("Gemini — облачная обработка текста");
    gemini.set_group(Some(&raw));
    let local = gtk::CheckButton::with_label("Локальные правила — локально, без сети");
    local.set_group(Some(&raw));
    let small = gtk::CheckButton::with_label("RUPunct Small — пунктуация и регистр (локально, ~29 МБ)");
    small.set_group(Some(&raw));
    mode.append(&raw);
    mode.append(&gemini);
    mode.append(&local);
    mode.append(&small);
    if m0 == "on" {
        gemini.set_active(true);
    } else if m0 == "off" {
        raw.set_active(true);
    } else if m0 == "rules" {
        local.set_active(true);
    } else if m0 == "small" {
        small.set_active(true);
    } else {
        ui::note(&mode, "В конфигурации задан неизвестный режим POLISH. Он сохранится без изменений, пока вы явно не выберете один из вариантов.");
    }
    ui::note(&mode, "Локальные правила: без сети и LLM — убирают слова-паразиты, повторы, лишние пробелы, ставят заглавные буквы; плюс ваши замены из файла правил (TSV: что_заменить<TAB>на_что). Качество экспериментальное.");
    ui::note(&mode, "RUPunct Small: локальная нейросеть только для пунктуации и регистра (BERT-small INT8 ~29 МБ, без сети, ~0.2–0.3 с). НЕ удаляет слова-паразиты и не исправляет ошибки слов — для этого нужны правила/Gemini; зато не теряет слова.");
    ui::note(&mode, "Выбор взаимоисключающий. Исходный текст отключает только постобработку: отдельно выбранное облачное распознавание может отправлять аудио. При Gemini распознанный текст передаётся Google, даже если само распознавание локальное. Проверьте конфиденциальность перед включением.");

    let rupunct_group = ui::group(&page, "RUPunct Small (пунктуация и регистр)");
    ui::note(&rupunct_group, "Локальная модель RUPunct/RUPunct_small (MIT, ONNX INT8 ~29 МБ) + tokenizer; ставится в ~/.local/share/whisper-dictate/rupunct с отдельным venv (onnxruntime + tokenizers, pip один раз, ~50 МБ). Работает как режим POLISH=small и не обращается в сеть.");
    let rupunct_out = ui::output(&rupunct_group);
    ui::setup_button(&rupunct_group, &rupunct_out, "Установить RUPunct Small (модель + venv)", &["rupunct", "install"]);
    ui::setup_button(&rupunct_group, &rupunct_out, "Проверить установку RUPunct", &["rupunct", "status"]);

    let threshold_group = ui::group(&page, "Когда вызывать Gemini");
    let min_words0 = config::get("POLISH_MIN_WORDS", "5");
    let min_chars0 = config::get("POLISH_MIN_CHARS", "40");
    let min_words = ui::entry(&threshold_group, "Минимум слов для Gemini (POLISH_MIN_WORDS)", &min_words0);
    let min_chars = ui::entry(&threshold_group, "Минимум символов для Gemini (POLISH_MIN_CHARS)", &min_chars0);
    ui::note(&threshold_group, "Если в тексте меньше слов или символов — Gemini не вызывается, текст идёт без облачной чистки (как есть). Подними пороги (например 20 слов / 150 символов), чтобы Gemini работал только на длинных диктовках и почти не добавлял задержку; 0 отключает соответствующий порог.");

    let rules_group = ui::group(&page, "Параметры локальных правил");
    let rules0 = config::get(
        "POLISH_RULES_FILE",
        "~/.config/whisper-dictate/polish-rules.tsv",
    );
    let rules_path = ui::entry(&rules_group, "Файл правил (POLISH_RULES_FILE)", &rules0);
    ui::note(&rules_group, "Файл TSV: по строке «что заменить<TAB>на что»; /…/ — регулярное выражение. Пустой или отсутствующий файл — работают только встроенные правила.");

    let learn_group = ui::group(&page, "Обучение правил через Gemini");
    let learn0 = config::get("POLISH_LEARN", "off");
    let auto_switch0 = config::get("POLISH_AUTO_SWITCH", "off");
    let every0 = config::get("POLISH_LEARN_EVERY", "6");
    let target0 = config::get("POLISH_LEARN_TARGET", "15");
    let max_pairs0 = config::get("POLISH_LEARN_MAX_PAIRS", "30");
    let auto_file0 = config::get(
        "POLISH_RULES_AUTO_FILE",
        "~/.config/whisper-dictate/polish-rules-auto.tsv",
    );
    let learn = gtk::CheckButton::with_label("Собирать пары «сырой → Gemini» и учить локальные правила");
    learn.set_active(learn0.eq_ignore_ascii_case("on") || learn0 == "1");
    learn_group.append(&learn);
    let auto_switch = gtk::CheckButton::with_label("Автоматически переключиться на локальные правила после N правил");
    auto_switch.set_active(auto_switch0.eq_ignore_ascii_case("on") || auto_switch0 == "1");
    learn_group.append(&auto_switch);
    let every = ui::entry(&learn_group, "Пар на один запрос к Gemini (POLISH_LEARN_EVERY)", &every0);
    let target = ui::entry(&learn_group, "Сколько правил до автопереключения (POLISH_LEARN_TARGET)", &target0);
    let max_pairs = ui::entry(&learn_group, "Максимум пар обучения до автопереключения (POLISH_LEARN_MAX_PAIRS)", &max_pairs0);
    let auto_file = ui::entry(&learn_group, "Файл автоправил (POLISH_RULES_AUTO_FILE)", &auto_file0);
    ui::note(&learn_group, "Работает, пока режим Gemini (POLISH=on): пары «сырой текст → ответ Gemini» сохраняются локально в ~/.local/state/dictate/polish-pairs.jsonl (это текст диктовок!). Раз в N пар Gemini предлагает короткие замены; проверенные строки пишутся в файл автоправил и подхватываются режимом локальных правил. После достижения порога правил ИЛИ максимума пар при включённом автопереключении POLISH станет rules, и Gemini перестанет вызываться.");
    let learn_now = ui::action(&learn_group, "Собрать правила из накопленных пар сейчас");
    let learn_status = ui::output(&learn_group);
    let summary_after = summary.clone();
    learn_now.connect_clicked(move |btn| {
        let summary_dst = summary_after.clone();
        ui::task(
            btn,
            &learn_status,
            move || {
                let res = runtime::learn_rules();
                let sum = learn_summary();
                Ok::<(Result<String, String>, String), String>((res, sum))
            },
            move |(res, sum), label| {
                summary_dst.set_text(&sum);
                match res {
                    Ok(t) if t.trim().is_empty() => label.set_text("Новых правил не добавлено."),
                    Ok(t) => label.set_text(&t),
                    Err(e) => label.set_text(&format!("Не выполнено: {e}")),
                }
            },
        );
    });

    let settings = ui::group(&page, "Параметры Gemini");
    let model0 = config::get("POLISH_MODEL", "gemini-3.1-flash-lite");
    let timeout0 = config::get("POLISH_TIMEOUT", "10");
    let key0 = config::get(
        "POLISH_KEY_FILE",
        "~/.config/opencode/keys/google-aistudio.key",
    );
    let model = ui::entry(&settings, "Модель (POLISH_MODEL)", &model0);
    let timeout = ui::entry(&settings, "Таймаут, секунды (POLISH_TIMEOUT)", &timeout0);
    let key = ui::entry(&settings, "Путь к файлу ключа (POLISH_KEY_FILE)", &key0);
    let get_key = gtk::LinkButton::with_label(
        "https://aistudio.google.com/apikey",
        "Получить ключ Google AI Studio ↗",
    );
    get_key.set_halign(gtk::Align::Start);
    settings.append(&get_key);
    ui::note(&settings, "Здесь хранится только путь. Сам ключ не читается и не показывается этим окном. Не вставляйте секретный ключ в это поле. Команда whisper-dictate-setup key gemini сохраняет ключ в хранилище setup; это не создание файла POLISH_KEY_FILE. Для модуля, читающего указанный файл, обеспечьте его наличие и права доступа отдельно.");
    let check = ui::action(&settings, "Проверить наличие файла ключа");
    let check_status = ui::output(&settings);
    let key_for_check = key.clone();
    check.connect_clicked(move |btn| {
        let value = key_for_check.text().to_string();
        ui::job(btn, &check_status, move || check_key_file(&value));
    });
    let absent: Vec<&str> = [
        "POLISH",
        "POLISH_MODEL",
        "POLISH_TIMEOUT",
        "POLISH_KEY_FILE",
        "POLISH_RULES_FILE",
        "POLISH_RULES_AUTO_FILE",
        "POLISH_LEARN",
        "POLISH_LEARN_EVERY",
        "POLISH_LEARN_TARGET",
        "POLISH_LEARN_MAX_PAIRS",
        "POLISH_AUTO_SWITCH",
        "POLISH_MIN_WORDS",
        "POLISH_MIN_CHARS",
    ]
    .iter()
    .copied()
    .filter(|k| !caps::has(k))
    .collect();
    let unsupported = !absent.is_empty();
    if unsupported {
        let msg = ui::note(&settings, &format!("Поддержка в установленном ядре не обнаружена: {}. Можно заранее сохранить параметры в конфиг, но они не включают отсутствующую реализацию. В публичной ветке no-translate облачная обработка текста вырезана.", absent.join(", ")));
        msg.add_css_class("warning");
    } else {
        ui::note(&settings, "Имена параметров обнаружены в локальном коде. Это не проверка работоспособности Gemini и не сетевой запрос.");
    }
    let actions = ui::group(&page, "Сохранение");
    let btn = ui::action(&actions, "Сохранить обработку текста");
    let status = ui::output(&actions);
    let baseline: Fields = vec![
        ("POLISH".into(), m0),
        ("POLISH_MODEL".into(), model0),
        ("POLISH_TIMEOUT".into(), timeout0),
        ("POLISH_KEY_FILE".into(), key0),
        ("POLISH_RULES_FILE".into(), rules0),
        ("POLISH_RULES_AUTO_FILE".into(), auto_file0),
        ("POLISH_LEARN".into(), learn0),
        ("POLISH_LEARN_EVERY".into(), every0),
        ("POLISH_LEARN_TARGET".into(), target0),
        ("POLISH_AUTO_SWITCH".into(), auto_switch0),
        ("POLISH_MIN_WORDS".into(), min_words0),
        ("POLISH_MIN_CHARS".into(), min_chars0),
        ("POLISH_LEARN_MAX_PAIRS".into(), max_pairs0),
    ];
    let baseline = Arc::new(Mutex::new(baseline));
    btn.connect_clicked(move |btn| {
        let before = match baseline.lock() { Ok(b) => b.clone(), Err(_) => { status.set_label("Не удалось прочитать исходное состояние."); return; } };
        let mode = if gemini.is_active() { "on".to_owned() } else if local.is_active() { "rules".to_owned() } else if small.is_active() { "small".to_owned() } else if raw.is_active() { "off".to_owned() } else { before[0].1.clone() };
        let values = [
            mode,
            model.text().to_string(),
            timeout.text().to_string(),
            key.text().to_string(),
            rules_path.text().to_string(),
            auto_file.text().to_string(),
            if learn.is_active() { "on".into() } else { "off".into() },
            every.text().to_string(),
            target.text().to_string(),
            if auto_switch.is_active() { "on".into() } else { "off".into() },
            min_words.text().to_string(),
            min_chars.text().to_string(),
            max_pairs.text().to_string(),
        ];
        // Turning Gemini on explicitly means the displayed model, timeout and
        // path are also intended, even if an unavailable config key used a UI default.
        let enabling = values[0] == "on" && before[0].1 != "on";
        let mut after = before.clone();
        let mut changes = Fields::new();
        for (i, ((name, old), new)) in before.iter().zip(values.iter()).enumerate() {
            if old == new && !(enabling && i > 0) { continue; }
            let error = match name.as_str() {
                "POLISH_MODEL" if new.is_empty() || new.chars().any(|c| c.is_whitespace() || c.is_control()) => Some("Укажите модель Gemini одним именем без пробелов."),
                "POLISH_TIMEOUT" if !valid_timeout(new) => Some("Таймаут должен быть положительным числом (не более 3600 секунд)."),
                "POLISH_KEY_FILE" if key_path(new).is_err() => Some("Укажите абсолютный путь к файлу или путь начиная с ~/; не вводите сам ключ."),
                "POLISH_RULES_FILE" if key_path(new).is_err() => Some("Укажите абсолютный путь к файлу правил или путь начиная с ~/."),
                "POLISH_RULES_AUTO_FILE" if key_path(new).is_err() => Some("Укажите абсолютный путь к файлу автоправил или путь начиная с ~/."),
                "POLISH_LEARN_EVERY" if !matches!(new.parse::<u32>(), Ok(n) if (1..=100).contains(&n)) => Some("Укажите целое число от 1 до 100."),
                "POLISH_LEARN_TARGET" if !matches!(new.parse::<u32>(), Ok(n) if (1..=500).contains(&n)) => Some("Укажите целое число от 1 до 500."),
                "POLISH_LEARN_MAX_PAIRS" if !matches!(new.parse::<u32>(), Ok(n) if n <= 10000) => Some("Укажите целое число от 0 до 10000 (0 — без ограничения)."),
                "POLISH_MIN_WORDS" if !matches!(new.parse::<u32>(), Ok(n) if n <= 1000) => Some("Укажите целое число от 0 до 1000 (0 — без порога)."),
                "POLISH_MIN_CHARS" if !matches!(new.parse::<u32>(), Ok(n) if n <= 100000) => Some("Укажите целое число от 0 до 100000 (0 — без порога)."),
                _ => None,
            };
            if let Some(err) = error { status.set_label(err); return; }
            changes.push((name.clone(), new.clone()));
            after[i].1 = new.clone();
        }
        if changes.is_empty() { status.set_label("Нет изменений."); return; }
        let baseline = Arc::clone(&baseline);
        ui::job(btn, &status, move || {
            ui::save(changes).map(|result| {
                if let Ok(mut b) = baseline.lock() { *b = after; }
                if unsupported { format!("{result}\nПоддержка ядром не подтверждена: сохранение не означает включение Gemini.") } else { result }
            })
        });
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeouts_are_finite_and_positive() {
        assert!(valid_timeout("10"));
        assert!(valid_timeout("0.5"));
        for v in ["0", "-1", "inf", "NaN", "3601", "ten"] {
            assert!(!valid_timeout(v));
        }
    }
    #[test]
    fn key_check_uses_only_metadata_in_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dummy.key");
        let as_str = path.to_str().unwrap();
        assert!(check_key_file(as_str).is_err());
        assert!(check_key_file("dummy-not-a-path").is_err());
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(check_key_file(as_str).unwrap_err().contains("пуст"));
        std::fs::write(&path, b"fake").unwrap();
        assert!(check_key_file(as_str).is_ok());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(check_key_file(as_str).unwrap_err().contains("широкие"));
        let link = dir.path().join("link.key");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(check_key_file(link.to_str().unwrap())
            .unwrap_err()
            .contains("символическую ссылку"));
    }
}
