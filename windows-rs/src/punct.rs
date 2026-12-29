//! RUPunct Small: pinned native ONNX inference, no Python, no cloud text transfer.
use anyhow::{Context, Result, bail};
use ort::{session::Session, value::Tensor};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use tokenizers::Tokenizer;

const REV: &str = "c4a35be7e4a413cdfb08427db75b621b571569c9";
const FILES: [(&str, u64, &str); 3] = [
    (
        "rupunct_small_int8.onnx",
        29259673,
        "b105da023474d98aa13ba18953ae67b04b17bd0595034bc06030c17536893933",
    ),
    (
        "tokenizer.json",
        2413439,
        "7ca617388c2092a3a84272025c52bbf3c6db0aee225c0351186295c0b5d3ddc6",
    ),
    (
        "config.json",
        2527,
        "6924a8cf41ec2bd3a3aa73a387ae0ccd0aed253ec7cac4d2f53c7d27440891eb",
    ),
];
const WIN_URL: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.22.0/onnxruntime-win-x64-1.22.0.zip";
const WIN_FILES: [(&str, u64, &str); 2] = [
    (
        "onnxruntime.dll",
        12418080,
        "579b636403983254346a5c1d80bd28f1519cd1e284cd204f8d4ff41f8d711559",
    ),
    (
        "onnxruntime_providers_shared.dll",
        22064,
        "ba00ea1ef846c9b909c7854bc56c51051a20f9773b3e1153dda118d4b85d0b93",
    ),
];
const WIN_ZIP: (u64, &str) = (
    72368545,
    "174c616efc0271194488642a72f1a514e01487da4dfe84c49296d66e40ebe0da",
);

fn save_verified(dir: &Path, file: (&str, u64, &str), mut stream: impl Read) -> Result<()> {
    let (name, len, hash) = file;
    let mut tmp = NamedTempFile::new_in(dir)?;
    if std::io::copy(&mut stream.by_ref().take(len + 1), &mut tmp)? != len {
        bail!("Размер {name} не совпадает")
    }
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    crate::engine::verify(tmp.path(), len, hash)?;
    tmp.persist(dir.join(name)).map_err(|e| e.error)?;
    Ok(())
}
fn valid(dir: &Path, file: (&str, u64, &str)) -> bool {
    crate::engine::verify(&dir.join(file.0), file.1, file.2).is_ok()
}
/// Fast status only: full digest verification before execution and on install.
pub fn ready(dir: &Path) -> bool {
    FILES
        .iter()
        .chain(WIN_FILES.iter())
        .all(|(n, l, _)| fs::metadata(dir.join(n)).is_ok_and(|m| m.is_file() && m.len() == *l))
}
pub(crate) fn manifest() -> impl Iterator<Item = (&'static str, u64, &'static str)> {
    FILES.into_iter().chain(WIN_FILES)
}
pub fn verified(dir: &Path) -> bool {
    FILES
        .into_iter()
        .chain(WIN_FILES)
        .all(|file| valid(dir, file))
}
pub fn install(dir: &Path, progress: impl Fn(&str)) -> Result<()> {
    fs::create_dir_all(dir)?;
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() >= 8 || a.url().scheme() != "https" {
                a.error("Небезопасный redirect загрузки модели")
            } else {
                a.follow()
            }
        }))
        .build()?;
    for f in FILES {
        if !valid(dir, f) {
            progress(f.0);
            let r = client
                .get(format!(
                    "https://huggingface.co/ekhodzitsky/rupunct-small-onnx/resolve/{REV}/{}",
                    f.0
                ))
                .send()?
                .error_for_status()?;
            save_verified(dir, f, r)?;
        }
    }
    if !WIN_FILES.into_iter().all(|f| valid(dir, f)) {
        progress("ONNX Runtime 1.22.0 x64 (69 МБ)");
        let mut z = NamedTempFile::new_in(dir)?;
        let r = client.get(WIN_URL).send()?.error_for_status()?;
        if std::io::copy(&mut r.take(WIN_ZIP.0 + 1), &mut z)? != WIN_ZIP.0 {
            bail!("Размер архива ONNX Runtime не совпадает")
        }
        z.flush()?;
        crate::engine::verify(z.path(), WIN_ZIP.0, WIN_ZIP.1)?;
        z.as_file_mut().seek(SeekFrom::Start(0))?;
        let mut archive = zip::ZipArchive::new(z.reopen()?)?;
        for f in WIN_FILES {
            let path = format!("onnxruntime-win-x64-1.22.0/lib/{}", f.0);
            let input = archive.by_name(&path)?;
            save_verified(dir, f, input)?;
        }
    }
    Ok(())
}

/// Restrict mutations to case/punctuation of simple Cyrillic words. Preserve
/// arbitrary punctuation, mixed tokens, identifiers, email, URLs, numbers and whitespace.
fn is_plain_ru(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|c| matches!(c,'а'..='я'|'А'..='Я'|'ё'|'Ё'))
}
fn apply_label(raw: &str, label: &str) -> String {
    if !is_plain_ru(raw) {
        return raw.to_owned();
    }
    let (mut text, suffix) = if let Some(s) = label.strip_prefix("UPPER_TOTAL_") {
        (raw.to_uppercase(), s)
    } else if let Some(s) = label.strip_prefix("UPPER_") {
        let mut chars = raw.chars();
        let first = chars.next().unwrap();
        (
            first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
            s,
        )
    } else if let Some(s) = label.strip_prefix("LOWER_") {
        // Avoid downcasing an already meaningful capital in input (e.g. names).
        (raw.to_owned(), s)
    } else {
        return raw.to_owned();
    };
    text.push_str(match suffix {
        "O" => "",
        "PERIOD" => ".",
        "COMMA" => ",",
        "QUESTION" => "?",
        "VOSKL" => "!",
        "DVOETOCHIE" => ":",
        "PERIODCOMMA" => ";",
        "DEFIS" => "-",
        "MNOGOTOCHIE" => "...",
        "QUESTIONVOSKL" => "?!",
        "TIRE" => " —",
        _ => return raw.to_owned(),
    });
    text
}
fn decode(
    words: &[&str],
    word_ids: &[Option<u32>],
    scores: &[f32],
    labels: &[String],
) -> Result<Vec<String>> {
    if labels.len() != 33 || scores.len() != word_ids.len() * labels.len() {
        bail!("Неожиданный размер logits RUPunct")
    }
    let mut out: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    let mut seen = vec![false; words.len()];
    for (i, wid) in word_ids.iter().enumerate() {
        let Some(wid) = wid.map(|x| x as usize) else {
            continue;
        };
        if wid >= words.len() {
            bail!("Неожиданное сопоставление токенов RUPunct")
        }
        if seen[wid] {
            continue;
        }
        seen[wid] = true;
        let row = &scores[i * labels.len()..(i + 1) * labels.len()];
        if !row.iter().all(|x| x.is_finite()) {
            bail!("Нечисловые logits RUPunct")
        }
        let idx = row
            .iter()
            .enumerate()
            .fold(0, |best, (j, v)| if *v > row[best] { j } else { best });
        out[wid] = apply_label(words[wid], &labels[idx]);
    }
    Ok(out)
}
fn restore_inner(dir: &Path, text: &str, threads: usize, runtime: &Path) -> Result<String> {
    for f in FILES {
        crate::engine::verify(&dir.join(f.0), f.1, f.2)
            .with_context(|| format!("Проверьте установку RUPunct: {}", f.0))?;
    }
    let runtime = runtime.canonicalize()?;
    ort::init_from(runtime.to_str().context("Путь ONNX Runtime не в UTF-8")?).commit()?;
    let mut sess = Session::builder()?
        .with_intra_threads(threads.clamp(1, 16))?
        .with_inter_threads(1)?
        .commit_from_file(dir.join(FILES[0].0))?;
    let tok = Tokenizer::from_file(dir.join(FILES[1].0))
        .map_err(|e| anyhow::anyhow!("RUPunct tokenizer: {e}"))?;
    let cfg: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(FILES[2].0))?)?;
    let labels: Vec<String> = (0..33)
        .map(|i| {
            cfg["id2label"][i.to_string()]
                .as_str()
                .map(str::to_owned)
                .context("Нет метки RUPunct")
        })
        .collect::<Result<_>>()?;
    // Windows of at most 280 whitespace-delimited tokens, preserving positions.
    let word_re = regex::Regex::new(r"\S+")?;
    let positions: Vec<_> = word_re.find_iter(text).collect();
    if positions.is_empty() {
        return Ok(text.to_owned());
    }
    let mut result = String::with_capacity(text.len());
    let mut pos = 0;
    let mut start = 0;
    while start < positions.len() {
        let mut count = (positions.len() - start).min(280);
        // Split until the model's positional dimension fits, never truncate words.
        let (words, enc) = loop {
            let words: Vec<&str> = positions[start..start + count]
                .iter()
                .map(|m| m.as_str())
                .collect();
            let input: Vec<String> = words.iter().map(|x| x.to_lowercase()).collect();
            let enc = tok
                .encode(input, true)
                .map_err(|e| anyhow::anyhow!("RUPunct tokenize: {e}"))?;
            if enc.get_ids().len() <= 2048 {
                break (words, enc);
            }
            if count == 1 {
                bail!("Токен превышает контекст RUPunct")
            };
            count = (count / 2).max(1);
        };
        let n = enc.get_ids().len();
        let ids: Vec<i64> = enc.get_ids().iter().map(|x| *x as i64).collect();
        let out = sess.run(ort::inputs! {
          "input_ids"=>Tensor::from_array(([1usize,n],ids))?,
          "attention_mask"=>Tensor::from_array(([1usize,n],vec![1i64;n]))?,
          "token_type_ids"=>Tensor::from_array(([1usize,n],vec![0i64;n]))?,
        })?;
        let (shape, scores) = out[0].try_extract_tensor::<f32>()?;
        if &shape[..] != [1, n as i64, labels.len() as i64] {
            bail!("Неверная форма logits RUPunct")
        }
        let restored = decode(&words, enc.get_word_ids(), scores, &labels)?;
        for (m, w) in positions[start..start + count].iter().zip(restored) {
            result.push_str(&text[pos..m.start()]);
            result.push_str(&w);
            pos = m.end();
        }
        start += count;
    }
    result.push_str(&text[pos..]);
    Ok(result)
}
/// Caller must use the unchanged text on any error. Rust/ORT dynamic loading can
/// panic on missing runtime dependencies, so translate that case into an error.
pub fn restore(dir: &Path, text: &str, threads: usize) -> Result<String> {
    if text.trim().is_empty() {
        return Ok(text.to_owned());
    }
    for f in WIN_FILES {
        crate::engine::verify(&dir.join(f.0), f.1, f.2)
            .with_context(|| format!("Проверьте ONNX Runtime: {}", f.0))?;
    }
    std::panic::catch_unwind(|| restore_inner(dir, text, threads, &dir.join("onnxruntime.dll")))
        .map_err(|_| {
            anyhow::anyhow!("RUPunct не запустился (проверьте x64 Visual C++ Redistributable)")
        })?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_words_and_protected_tokens() {
        assert_eq!(apply_label("привет", "UPPER_COMMA"), "Привет,");
        assert_eq!(apply_label("мир", "UPPER_TOTAL_PERIOD"), "МИР.");
        for token in [
            "https://пример.рф/a",
            "12:30",
            "a@b.ru",
            "10,5",
            "слово!",
            "что-то",
            "Иван",
        ] {
            let label = if token == "Иван" {
                "LOWER_O"
            } else {
                "UPPER_PERIOD"
            };
            assert_eq!(apply_label(token, label), token);
        }
    }
    #[test]
    fn first_subtoken_only_and_shape_validation() {
        let mut labels = vec!["LOWER_O".to_owned(); 33];
        labels[0] = "UPPER_COMMA".into();
        labels[1] = "UPPER_PERIOD".into();
        let ids = [None, Some(0), Some(0), Some(1), None];
        let mut logits = vec![0.; ids.len() * 33];
        logits[33] = 4.;
        logits[2 * 33 + 1] = 8.;
        logits[3 * 33 + 1] = 4.;
        assert_eq!(
            decode(&["привет", "мир"], &ids, &logits, &labels).unwrap(),
            ["Привет,", "Мир."]
        );
        assert!(decode(&["привет", "мир"], &ids, &logits[1..], &labels).is_err());
    }
    #[test]
    fn hash_failure_leaves_original() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("m"), b"safe").unwrap();
        assert!(save_verified(d.path(), ("m", 3, "wrong"), &b"bad"[..]).is_err());
        assert_eq!(fs::read(d.path().join("m")).unwrap(), b"safe");
    }
    #[test]
    #[ignore]
    fn install_download_smoke() {
        let d = tempfile::tempdir().unwrap();
        install(d.path(), |name| println!("{name}")).unwrap();
        assert!(ready(d.path()));
        for f in FILES.into_iter().chain(WIN_FILES) {
            assert!(valid(d.path(), f));
        }
        install(d.path(), |_| panic!("Не должно быть повторной загрузки")).unwrap();
    }
    /// Run manually on the developer's host with verified ONNX Runtime ≥1.22;
    /// production Windows restore never accepts an external runtime path.
    #[test]
    #[ignore]
    fn real_model_smoke() {
        let dir = std::env::var_os("NATA_PUNCT_TEST_DIR").unwrap();
        let runtime = std::env::var_os("NATA_PUNCT_TEST_RUNTIME").unwrap();
        let text = "привет мир сегодня хорошая погода как у тебя дела";
        let out = restore_inner(Path::new(&dir), text, 2, Path::new(&runtime)).unwrap();
        println!("{out}");
        assert_eq!(
            out.chars()
                .filter(|c| c.is_alphabetic())
                .flat_map(char::to_lowercase)
                .collect::<String>(),
            text.chars()
                .filter(|c| c.is_alphabetic())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        );
    }
}
