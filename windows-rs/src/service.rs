use anyhow::{Context, Result, bail};
use reqwest::{
    blocking::{Client, Response, multipart},
    redirect::Policy,
};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};
pub fn client(local: bool, timeout: u64) -> Result<Client> {
    let mut b = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(timeout))
        .redirect(Policy::none())
        .user_agent("Nata/0.1");
    if local {
        b = b.no_proxy()
    }
    Ok(b.build()?)
}
fn response(r: Response) -> Result<Value> {
    let status = r.status();
    if !status.is_success() {
        bail!(
            "HTTP {}. Проверьте модель, ключ, квоту и доступность сервера.",
            status.as_u16()
        )
    }
    let mut b = Vec::new();
    r.take(1048577).read_to_end(&mut b)?;
    if b.len() > 1048576 {
        bail!("Слишком большой ответ")
    }
    Ok(serde_json::from_slice(&b).context("Ответ не является JSON")?)
}
fn transcribe(
    url: &str,
    key: Option<&str>,
    wav: Vec<u8>,
    model: &str,
    lang: &str,
) -> Result<String> {
    let f = multipart::Form::new()
        .text("model", model.to_owned())
        .text("language", lang.to_owned())
        .part(
            "file",
            multipart::Part::bytes(wav)
                .file_name("dictation.wav")
                .mime_str("audio/wav")?,
        );
    let mut r = client(key.is_none(), 120)?.post(url).multipart(f);
    if let Some(k) = key {
        r = r.bearer_auth(k);
    }
    Ok(response(r.send()?)?
        .get("text")
        .and_then(Value::as_str)
        .context("Сервер не вернул text")?
        .trim()
        .to_owned())
}
pub fn giga(wav: Vec<u8>, lang: &str) -> Result<String> {
    transcribe(
        "http://127.0.0.1:19001/v1/audio/transcriptions",
        None,
        wav,
        "gigaam-v3",
        lang,
    )
}
pub fn health() -> Result<()> {
    let r = client(true, 3)?
        .get("http://127.0.0.1:19001/health")
        .send()?
        .error_for_status()?;
    drop(r);
    Ok(())
}
pub fn router(key: &str, wav: Vec<u8>, model: &str, lang: &str) -> Result<String> {
    transcribe(
        "https://openrouter.ai/api/v1/audio/transcriptions",
        Some(key),
        wav,
        model,
        lang,
    )
}
fn gemini(key: &str, model: &str, system: &str, txt: &str) -> Result<String> {
    let v=response(client(false,30)?.post("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions").bearer_auth(key)
 .json(&json!({"model":model,"temperature":0,"messages":[{"role":"system","content":system},{"role":"user","content":txt}]})).send()?)?;
    let t = v
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Gemini вернул пустой текст")?;
    Ok(t.to_owned())
}
pub fn polish(key: &str, model: &str, raw: &str) -> Result<String> {
    gemini(
        key,
        model,
        "Исправь только пунктуацию/явные оговорки диктовки. Не отвечай диктующему. Не меняй смысл, имена, числа, отрицания. Верни только текст.",
        raw,
    )
}
pub fn suggest(key: &str, model: &str, before: &str, after: &str) -> Result<String> {
    if before.trim().is_empty() || after.trim().is_empty() || before.len() + after.len() > 12000 {
        bail!("Укажите оба текста до 12 КБ суммарно")
    }
    let raw = gemini(
        key,
        model,
        "Сравни две строки диктовки. Предложи до пяти буквальных исправлений устойчивых ошибок. Ответ: JSON-массив пар [исходный короткий фрагмент, исправление], без Markdown, не более 64 символов на поле. Никаких regex, управляющих символов или общих замен.",
        &json!({"до":before,"после":after}).to_string(),
    )?;
    let pairs: Vec<[String; 2]> = serde_json::from_str(&raw)?;
    if pairs.len() > 5 {
        bail!("Слишком много правил")
    }
    let mut rows = Vec::new();
    for [a, b] in pairs {
        if a.trim().is_empty()
            || b.trim().is_empty()
            || a.starts_with(['#', '/'])
            || a.chars().chain(b.chars()).any(char::is_control)
            || a.chars().count() > 64
            || b.chars().count() > 64
            || !before.contains(&a)
            || !after.contains(&b)
        {
            bail!("Неподходящее предложение Gemini; правила не сохранены")
        }
        rows.push(format!("{a}\t{b}"));
    }
    Ok(rows.join("\n"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener, thread};
    #[test]
    fn real_mock_multipart() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let t = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut all = vec![];
            let mut buf = [0; 512];
            loop {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0);
                all.extend_from_slice(&buf[..n]);
                if let Some(pos) = all.windows(4).position(|x| x == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&all[..pos]).to_lowercase();
                    let len: usize = header
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if all.len() >= pos + 4 + len {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&all);
            assert!(
                req.contains("dictation.wav")
                    && req.contains("audio/wav")
                    && !req.to_lowercase().contains("authorization:")
            );
            let body = r#"{"text":"тест"}"#;
            write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        assert_eq!(
            transcribe(
                &format!("http://{addr}/v1/audio/transcriptions"),
                None,
                vec![0; 44],
                "giga",
                "ru"
            )
            .unwrap(),
            "тест"
        );
        t.join().unwrap();
    }
}
