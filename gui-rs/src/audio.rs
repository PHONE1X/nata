//! Audio configuration. Device names are taken verbatim from PipeWire discovery.
use crate::{caps, config, runtime, ui};
use gtk::{glib, prelude::*};
use std::{
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

const FILTER: &str = "highpass=f=100,afftdn=nf=-25,dynaudnorm=f=200:g=12:p=0.9:m=20:s=8,alimiter=limit=0.95,apad=pad_dur=0.6";
type Fields = Vec<(String, String)>;

fn numeric(value: &str, key: &str, min: f64, max: f64) -> Result<(), String> {
    match value.trim().parse::<f64>() {
        Ok(n) if n.is_finite() && n >= min && n <= max => Ok(()),
        _ => Err(format!("{key}: введите число от {min} до {max} дБ.")),
    }
}

fn refresh(
    button: &gtk::Button,
    primary: &gtk::ComboBoxText,
    fallback: &gtk::ComboBoxText,
    status: &gtk::Label,
) {
    button.set_sensitive(false);
    status.set_label("Чтение входов PipeWire…");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(runtime::sources());
    });
    let (button, primary, fallback, status) = (
        button.clone(),
        primary.clone(),
        fallback.clone(),
        status.clone(),
    );
    glib::timeout_add_local(Duration::from_millis(80), move || {
        match rx.try_recv() {
            Ok(Ok(sources)) => {
                primary.remove_all();
                fallback.remove_all();
                primary.append_text("default");
                fallback.append_text("auto");
                let mut sources = sources;
                sources.sort();
                sources.dedup();
                for name in &sources {
                    if name != "default" {
                        primary.append_text(name);
                    }
                    if name != "auto" {
                        fallback.append_text(name);
                    }
                }
                status.set_label(&format!("Найдено входов: {}. Выберите имя для копирования в поле (сохранение отдельно).", sources.len()));
            }
            Ok(Err(err)) => status.set_label(&format!(
                "Не удалось найти входы: {err}. Можно ввести node.name вручную."
            )),
            Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                status.set_label("Обнаружение прервано. Можно ввести node.name вручную.")
            }
        }
        button.set_sensitive(true);
        glib::ControlFlow::Break
    });
}

pub fn build() -> gtk::Box {
    let page = ui::page(
        "Аудио",
        "Источник записи, резервная дорожка и обработка сигнала.",
    );
    let devices = ui::group(&page, "Входы PipeWire");
    ui::note(&devices, "Выбирается точное node.name, а не временный числовой ID и не сокращённое название устройства. Введите его вручную или выберите из найденных входов.");
    let p0 = config::get("RECORD_TARGET", "easyeffects_source");
    let f0 = config::get("RECORD_FALLBACK_TARGET", "auto");
    let p = ui::entry(&devices, "Основной вход (RECORD_TARGET)", &p0);
    let p_select = gtk::ComboBoxText::new();
    p_select.set_hexpand(true);
    devices.append(&p_select);
    let p_edit = p.clone();
    p_select.connect_changed(move |c| {
        if let Some(name) = c.active_text() {
            p_edit.set_text(&name);
        }
    });
    ui::note(&devices, "default — системный микрофон; если заданный основной вход недоступен, версия no-translate также использует системный микрофон.");
    let f = ui::entry(&devices, "Резервный вход (RECORD_FALLBACK_TARGET)", &f0);
    let f_select = gtk::ComboBoxText::new();
    f_select.set_hexpand(true);
    devices.append(&f_select);
    let f_edit = f.clone();
    f_select.connect_changed(move |c| {
        if let Some(name) = c.active_text() {
            f_edit.set_text(&name);
        }
    });
    ui::note(&devices, "auto — первый ALSA-вход; off — без резерва. При совпадении с основным вторая запись не нужна. В no-translate резерв используется при цифровой тишине основной дорожки (пик ≤ −80 дБ), или нечитаемом основном WAV, если резервная слышна. Для FIFINE выберите полное имя обнаруженного устройства; при отключённом микрофоне имя можно сохранить вручную.");
    let search = ui::action(&devices, "Обновить список входов");
    let discovery = ui::output(&devices);
    let (a, b, c) = (p_select.clone(), f_select.clone(), discovery.clone());
    search.connect_clicked(move |btn| refresh(btn, &a, &b, &c));
    refresh(&search, &p_select, &f_select, &discovery);

    let signal = ui::group(&page, "Обработка для распознавания");
    let filter0 = config::get("WHISPER_FILTER", FILTER);
    let filter = ui::entry(&signal, "Фильтр whisper.cpp (WHISPER_FILTER)", &filter0);
    ui::note(
        &signal,
        "Только для whisper.cpp. Не меняет EasyEffects и не накладывается на HTTP-запросы к TinyASR, GigaAM или OpenRouter.",
    );
    let q = ui::group(&page, "Подъём тихой речи для HTTP-STT");
    let mean0 = config::get("STT_QUIET_MEAN", "");
    let target0 = config::get("STT_QUIET_TARGET", "");
    let gain0 = config::get("STT_QUIET_MAX_GAIN", "");
    let mean = ui::entry(&q, "Порог средней громкости (STT_QUIET_MEAN), дБ", &mean0);
    let target = ui::entry(&q, "Целевой уровень (STT_QUIET_TARGET), дБ", &target0);
    let gain = ui::entry(&q, "Максимальное усиление (STT_QUIET_MAX_GAIN), дБ", &gain0);
    mean.set_placeholder_text(Some("например, -34"));
    target.set_placeholder_text(Some("например, -3"));
    gain.set_placeholder_text(Some("например, 30"));
    ui::note(&q, "Пустое поле при открытии означает, что значение не найдено; примеры не записываются автоматически.");
    for key in [
        "RECORD_TARGET",
        "RECORD_FALLBACK_TARGET",
        "WHISPER_FILTER",
        "STT_QUIET_MEAN",
        "STT_QUIET_TARGET",
        "STT_QUIET_MAX_GAIN",
    ] {
        if !caps::has(key) {
            ui::note(&q, &format!("{key}: поддержка установленным ядром не обнаружена. Можно подготовить конфигурацию, но её действие не гарантируется."));
        }
    }
    let stream_group = ui::group(&page, "Живой предпросмотр текста (стриминг)");
    let streaming0 = config::get("STREAMING", "off");
    let streaming = gtk::CheckButton::with_label("Показывать текст в реальном времени во время записи (TinyASR streaming)");
    streaming.set_active(streaming0.eq_ignore_ascii_case("on") || streaming0 == "1");
    stream_group.append(&streaming);
    ui::note(&stream_group, "ОТДЕЛЬНАЯ ОПЦИЯ. При включении во время записи текст появляется и обновляется ПРЯМО В ЦЕЛЕВОМ ОКНЕ — там, куда затем будет вставлен итог (отдельное окно предпросмотра не создаётся). Если фокус ушёл из целевого окна, обновления приостанавливаются. На стопе промежуточный текст обновляется до итогового прямо в том же месте (обычно меняется только хвост; если итог совпал — ничего не перепечатывается). НАГРУЗКА НА CPU ЗАМЕТНО ВЫРАСТАЕТ: модель считается постоянно, пока идёт запись (даже если вы молчите). При выключении стриминг не запускается, поведение как раньше.");

    let controls = ui::group(&page, "Сохранение");
    let save = ui::action(&controls, "Сохранить аудио");
    let status = ui::output(&controls);
    let baseline: Fields = vec![
        ("RECORD_TARGET".into(), p0),
        ("RECORD_FALLBACK_TARGET".into(), f0),
        ("WHISPER_FILTER".into(), filter0),
        ("STT_QUIET_MEAN".into(), mean0),
        ("STT_QUIET_TARGET".into(), target0),
        ("STT_QUIET_MAX_GAIN".into(), gain0),
        ("STREAMING".into(), streaming0),
    ];
    let baseline = Arc::new(Mutex::new(baseline));
    save.connect_clicked(move |btn| {
        let values = [
            p.text(),
            f.text(),
            filter.text(),
            mean.text(),
            target.text(),
            gain.text(),
            if streaming.is_active() { "on".into() } else { "off".into() },
        ];
        let before = match baseline.lock() {
            Ok(b) => b.clone(),
            Err(_) => {
                status.set_label("Не удалось прочитать исходное состояние.");
                return;
            }
        };
        let mut after = before.clone();
        let mut changes = Fields::new();
        for (i, ((key, old), value)) in before.iter().zip(values.iter()).enumerate() {
            let new = value.as_str();
            if new == old.as_str() {
                continue;
            }
            if !new.is_empty() {
                let result = match key.as_str() {
                    "STT_QUIET_MEAN" | "STT_QUIET_TARGET" => numeric(new, key, -120., 0.),
                    "STT_QUIET_MAX_GAIN" => numeric(new, key, 0., 120.),
                    "RECORD_TARGET" | "RECORD_FALLBACK_TARGET"
                        if new.chars().any(|c| c.is_whitespace() || c.is_control()) =>
                    {
                        Err(format!("{key}: укажите точное node.name без пробелов."))
                    }
                    _ => Ok(()),
                };
                if let Err(err) = result {
                    status.set_label(&err);
                    return;
                }
            }
            changes.push((key.clone(), new.to_owned()));
            after[i].1 = new.to_owned();
        }
        if changes.is_empty() {
            status.set_label("Нет изменений.");
            return;
        }
        let baseline = Arc::clone(&baseline);
        ui::job(btn, &status, move || {
            let result = ui::save(changes)?;
            if let Ok(mut b) = baseline.lock() {
                *b = after;
            }
            Ok(result)
        });
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_db_and_finite_values() {
        assert!(numeric("-34", "threshold", -120., 0.).is_ok());
        assert!(numeric("-3.5", "target", -120., 0.).is_ok());
        assert!(numeric("NaN", "target", -120., 0.).is_err());
        assert!(numeric("inf", "gain", 0., 120.).is_err());
        assert!(numeric("-1", "gain", 0., 120.).is_err());
    }
}
