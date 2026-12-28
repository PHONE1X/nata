use crate::{
    core::{self, Polish, Settings},
    learn, punct, service,
};
use anyhow::{Context, Result};
use std::path::Path;
/// Postprocess only on explicit configured routes; raw survives all failures.
pub fn process(
    raw: &str,
    s: &Settings,
    config: &Path,
    state: &Path,
    key: Option<&str>,
) -> (String, String, bool) {
    if s.polish == Polish::Off {
        return (raw.into(), String::new(), false);
    }
    let result: Result<String> = (|| match s.polish {
        Polish::Small => punct::restore(&state.join("models/rupunct"), raw, s.threads),
        Polish::Rules => core::rules(raw, &learn::read_combined(config)?, s),
        Polish::Gemini => {
            service::polish(key.context("Не задан ключ Google")?, &s.gemini_model, raw)
        }
        Polish::Off => Ok(raw.into()),
    })();
    match result {
        Ok(t) if !t.trim().is_empty() => {
            if s.polish == Polish::Gemini && s.learn.enabled {
                match learn::record_and_train(config, state, s, key.unwrap_or_default(), raw, &t) {
                    Ok(r) => (
                        t,
                        format!(
                            "Обучение: {} правил, {} пар обработано. ",
                            r.rules, r.processed
                        ),
                        r.switch_to_rules,
                    ),
                    Err(e) => (
                        t,
                        format!("Чистка выполнена; обучение отложено: {e}. "),
                        false,
                    ),
                }
            } else {
                (t, String::new(), false)
            }
        }
        Ok(_) => (
            raw.into(),
            "Чистка вернула пустой результат; оставлен исходный текст. ".into(),
            false,
        ),
        Err(e) => (
            raw.into(),
            format!("Чистка пропущена: {e}. Оставлен исходный текст. "),
            false,
        ),
    }
}
