# Архитектура Nata

Документ описывает, как устроена диктовка в ветке `no-translate`, какие файлы и сервисы участвуют и где лежат данные.

## Компоненты

| Компонент | Где | Назначение |
|---|---|---|
| `bin/whisper-dictate` | fish | Точка входа: старт/стоп записи, очередь заданий, подготовка звука, вызовы STT, чистка, вставка |
| `bin/whisper-dictate-setup` | fish | CLI настройки: ключи, конфиг, бинд, автонастройка, установка TinyASR |
| `gui-rs/` | Rust (GTK4 + libadwaita) | Графические настройки, ставится в `~/.local/bin/whisper-dictate-gui` |
| `lib/tinyasr_install.py` | Python stdlib | Установка локального TinyASR: исходники → сборка → модель → systemd-юнит |
| `lib/tinyasr_stt.py` | Python stdlib + ctypes | OpenAI-совместимый HTTP-сервер TinyASR на `127.0.0.1:19002` |
| `lib/polish-rules.py` | Python stdlib | Локальная чистка текста правилами |
| `lib/polish-learn.py` | Python stdlib | Выделение правил из пар «сырой → Gemini» с проверкой и автопереключением |
| `lib/dictate-split.py` | Python stdlib | Нарезка длинной записи на куски |
| `gigaam-stt` (внешний, опционально) | отдельный проект | Локальный GigaAM v3 на `127.0.0.1:19001` |

## Поток диктовки

1. **Старт (`SUPER + U`).** `whisper-dictate` создаёт блокировку и запускает `pw-record` с `RECORD_TARGET` (по умолчанию сырой USB-микрофон) 16 кГц моно. Параллельно может писаться запасная дорожка `RECORD_FALLBACK_TARGET`; если основная — цифровая тишина, на стопе берётся запасная.
2. **Стоп.** Основной файл при необходимости прогоняется через `WHISPER_FILTER` (highpass, шумодав, нормализация, лимитер), тихие куски поднимаются по `STT_QUIET_*`. Запись режется на куски `CLOUD_CHUNK_SECONDS` (встроенный default 15 c, настраивается) (для локального сервера Nata шлёт FLAC).
3. **Распознавание (STT).** `dictate_stt_config` выбирает путь:
   - `CLOUD_URL` на `127.0.0.1`/`localhost` — локальный OpenAI-совместимый сервер (TinyASR :19002 или GigaAM :19001), ключ OpenRouter не нужен и не передаётся, сетевой fallback не вызывается;
   - `CLOUD_URL` OpenRouter / другой облачный URL — нужен ключ OpenRouter, модель из `STT` (по умолчанию `openai/gpt-4o-mini-transcribe`);
   - `STT=local` или откат — локальный `whisper-cli`.
   В облачном/loopback-режиме куски уходят параллельно через `curl`; на локальный сервер с одним процессом распознавания добавляется запас таймаута на очередь.
4. **Чистка текста.** `POLISH`:
   - `off` — текст вставляется как пришёл;
   - `rules` — `lib/polish-rules.py` (стандартные правила + `polish-rules.tsv` + `polish-rules-auto.tsv`);
   - `on` — запрос в Gemini (`POLISH_URL`, `POLISH_MODEL`, ключ из `POLISH_API_KEY` / `POLISH_KEY_FILE` / secrets / keyring). При сбое, пустом/оборванном ответе, подмене чисел или слишком сильном изменении длины вставляется исходный текст.
   - После успешной чистки Gemini при `POLISH_LEARN=on` пара сохраняется и в фоне проверяется, не пора ли собрать правила.
5. **Вставка.** Текст в `wl-copy`, фокус возвращается в исходное окно (Hyprland), вставка `ydotool ctrl+v` (или `wtype`). При сбое запись остаётся в `~/.cache/dictate/failed` для `--retry-failed`.

## Обучение локальных правил

```
dictate_polish_text (POLISH=on, успешный ответ Gemini)
   └─ dictate_polish_learn → append JSONL в ~/.local/state/dictate/polish-pairs.jsonl (0600)
         └─ python3 lib/polish-learn.py (фон; выходит сразу, пока пар < POLISH_LEARN_EVERY)
              ├─ читает новые пары, просит Gemini вернуть TSV: что<TAB>на_что
              ├─ валидирует: шаблон есть в сыром, замена — в чистом тексте той же пары,
              │  без regexp, без односимвольных служебных слов, дедуп
              ├─ дописывает в polish-rules-auto.tsv (0600)
              └─ если POLISH_AUTO_SWITCH=on и всего правил ≥ POLISH_LEARN_TARGET:
                    меняет в dictate.conf POLISH=on → POLISH=rules
```

После переключения `POLISH=rules` Gemini больше не вызывается, обучение останавливается. Состояние (сколько пар обработано) — `~/.local/state/dictate/polish-learn.json`, лог — `polish-learn.log`.

## Локальный TinyASR

- **Установка:** `whisper-dictate-setup tinyasr install` → `lib/tinyasr_install.py`.
  - `git init` + `fetch --depth 1 --filter=blob:none` закреплённого коммита `dkaraush/tinyasr`, sparse-checkout `src include Cargo.toml LICENSE`.
  - В `Cargo.toml` добавляется `cdylib`; сборка `cargo build --release --features c-api --lib` → `libtinyasr.so`.
  - Загрузка `en-ru-uk.tzf.gz`, `silero_vad.onnx.gz`, `tinypar.tpar.gz` (GitHub raw, зеркало HuggingFace).
  - Всё складывается в `~/.local/share/whisper-dictate/tinyasr/`; создаётся `~/.config/systemd/user/tinyasr-stt.service`, `systemctl --user enable/restart`.
- **Сервер:** `tinyasr_stt.py` держит модель в памяти (~70 МБ), принимает multipart на `/v1/audio/transcriptions`, декодирует FLAC/WAV через ffmpeg/`wave`, добавляет 0.6 с тишины в начало (фикс среза первого слова) и отдаёт `{"text": "..."}`.
- **Порты и файлы:** `127.0.0.1:19002`; `compact`-лог в journald `tinyasr-stt`; `/health` возвращает `{"status":"ok","model":"tinyasr-ru"}`.

## GUI (`gui-rs`)

- Один бинарник `whisper-dictate-gui` (GTK4/libadwaita, тёмная тема). Страницы: Обзор, Распознавание, Звук, Чистка текста, API-ключи, Горячая клавиша, Проверка.
- Конфиг читается/пишется атомарно через `config.rs` (с блокировкой, сохраняет комментарии и чужие ключи). Секреты вводятся через `PasswordEntry` и передаются `whisper-dictate-setup key` только через stdin.
- `runtime.rs` ограничивает вызовы setup белым списком; произвольные команды/секреты не выполняются.
- Установка: `python3 gui-rs/install.py` кладёт бинарник в `~/.local/bin` и `.desktop` с абсолютным `Exec`; откат — `--rollback <каталог>`.

## Данные и логи

| Путь | Что |
|---|---|
| `~/.config/whisper-dictate/dictate.conf` | Пользовательский конфиг (KEY=VALUE, комментарии) |
| `~/.config/whisper-dictate/secrets.env` | Секреты (0600), если нет libsecret |
| `~/.config/whisper-dictate/polish-rules.tsv` | Ручные правила чистки |
| `~/.config/whisper-dictate/polish-rules-auto.tsv` | Автоправила от Gemini |
| `~/.local/state/dictate/dictate.log` | Журнал заданий/чистки |
| `~/.local/state/dictate/polish-pairs.jsonl` | Пары для обучения (текст, 0600) |
| `~/.local/state/dictate/polish-learn.json`, `.log` | Состояние и лог обучения |
| `~/.cache/dictate/` | Временные записи, куски, failed-записи |
| `~/.local/share/whisper-dictate/tinyasr/` | Установленный TinyASR (библиотека, модели, исходники) |
| `~/.local/share/whisper-dictate/models/` | Модели whisper.cpp (если используются) |

## Тестирование

- `cargo test --release --locked` в `gui-rs/` — 23 теста (конфиг, ключи, runtime, разбор ответов).
- `fish tests/run.fish` — песочница основного скрипта с заглушками.
- `tests/cloud/` — сценарии облачного STT без экрана, сети и ключей (stub-сервер).
- Проверка установщика TinyASR без systemd: `python3 lib/tinyasr_install.py install --data-dir /tmp/... --port 19098 --no-service`, затем запуск `TINYASR_PORT=19098 python3 .../tinyasr_stt.py` и curl `/health` / `/v1/audio/transcriptions`.
