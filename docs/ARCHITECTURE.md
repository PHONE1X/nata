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

1. **Старт.** Основной источник и, если отличается, резерв пишутся параллельно в отдельные WAV.
2. **Стоп.** Остановка рекордеров → выбор записи → job → нарезка → обработка **конкретного** бэкенда (ниже).
3. **Распознавание (STT).** `dictate_stt_config` выбирает путь:
   - `CLOUD_URL` на `127.0.0.1`/`localhost` — локальный OpenAI-совместимый сервер (TinyASR :19002 или GigaAM :19001), ключ OpenRouter не нужен и не передаётся, сетевой fallback не вызывается;
   - `CLOUD_URL` OpenRouter / другой облачный URL — нужен ключ OpenRouter, модель из `STT` (по умолчанию `openai/gpt-4o-mini-transcribe`);
   - `STT=local` или откат — локальный `whisper-cli`.
   В облачном/loopback-режиме куски уходят параллельно через `curl`; на локальный сервер с одним процессом распознавания добавляется запас таймаута на очередь.
4. **Чистка текста.** `POLISH`:
   - `off` — текст вставляется как пришёл;
   - `rules` — `lib/polish-rules.py` (стандартные правила + `polish-rules.tsv` + `polish-rules-auto.tsv`);
   - `small` — RUPunct Small (`lib/polish-rupunct.py`, ONNX INT8 BERT-small в `~/.local/share/whisper-dictate/rupunct`, venv onnxruntime+tokenizers): только пунктуация/регистр, ~0.25 с, без сети, слова не удаляет;
   - `on` — запрос в Gemini (`POLISH_URL`, `POLISH_MODEL`, ключ из `POLISH_API_KEY` / `POLISH_KEY_FILE` / secrets / keyring). При сбое, пустом/оборванном ответе, подмене чисел или слишком сильном изменении длины вставляется исходный текст.
   - После успешной чистки Gemini при `POLISH_LEARN=on` пара сохраняется и в фоне проверяется, не пора ли собрать правила.
### Живой предпросмотр (`STREAMING=on`)

При старте записи Nata запускает `lib/tinyasr_stream.py`: он читает растущий WAV, кормит PCM в потоковую сессию `tinyasr::Session` (partial-события) и обновляет `~/.cache/dictate/stream.txt`. Второй процесс `lib/stream_live.py` следит за ним и обновляет текст **прямо в целевом окне** (сохранённый адрес Hyprland): общий префикс остаётся, изменённый хвост стирается Backspace и заменяется через `wl-copy`+`ydotool Ctrl+V`; в чужое окно он не печатает, если фокус ушёл — ждёт. На стопе Nata пишет `stream.stop` и `stream.clear`: стример завершает сессию, live-помощник стирает промежуточный текст и ставит маркер, после чего воркер вставляет итоговый текст обычным путём. Отдельного окна предпросмотра нет. Опция выключена по умолчанию: во время записи потоковая сессия постоянно нагружает CPU.

5. **Вставка.** Текст в `wl-copy`, фокус возвращается в исходное окно (Hyprland), вставка `ydotool ctrl+v` (или `wtype`). При сбое запись остаётся в `~/.cache/dictate/failed` для `--retry-failed`.

## Аудиотракт и диагностика

**До записи.** PipeWire даёт звук выбранного узла. На `easyeffects_source` уже
применены включённые пользователем плагины EasyEffects; сырой `alsa_input.…`
этот граф обходит. Скрипт не включает фильтры EasyEffects и не переписывает пресет.
Без настройки primary запрашивает `easyeffects_source`; если pactl видит список,
но не находит **точное** имя, используется системный default. `fallback=auto`
ищет первый `alsa_input.*`; `off` выключает резерв. Без pactl auto недоступен,
явно указанное имя передаётся непосредственно pw-record; для системного
микрофона без pactl укажите primary=default. Без определения имени default
тождество двух входов не всегда можно установить. Для обычного использования
оставьте pactl (на Arch предоставляется libpulse).

**Захват и стоп.** Каждый активный pw-record пишет один файл PCM s16le/16 кГц/моно
(32 000 байт/с, при двух дорожках около 3,84 МБ/мин суммарно).
Имя резерва заканчивается на `-raw.wav`, формат задаёт WAV-расширение.
Обоим процессам сначала посылается SIGINT для завершения контейнера; после
ограниченного ожидания зависшие останавливаются. PID проверяется вместе с
командой и путём WAV. Сравнение пиков не выбирает «кто громче»: primary остаётся,
даже если raw громче. Резерв используется только когда primary не читается
или пик ≤ −80 дБFS, **а** raw читается и его пик > −80. Битый или пустой
raw не заменяет живую запись. Это детектор мёртвой дорожки, не VAD.
При mute обе дорожки могут молчать. На цифровой тишине воркер уведомляет,
не отправляет запись в STT и очищает файл; восстановление WirePlumber/EE
ограничено подтверждаемыми условиями, не отсутствием pactl.

**Очередь и разрезы.** После выбора WAV публикуется job через rename. Очередь
разбирает воркер, а следующую запись можно начать до окончания STT.
Для whisper.cpp целевой размер 120 с (`CHUNK_SECONDS`); для HTTP — минимум из
него и `CLOUD_CHUNK_SECONDS` (встроенный 15; строка `#CLOUD_CHUNK_SECONDS=60`
в шаблоне закомментирована, активная пользовательская строка **меняет** значение).
Это ориентиры, не жёсткий предел: до 1,5 размера запись не режется; в длинной
ищется ближайшая пауза (FFmpeg silencedetect, −35 дБ, ≥0,35 с, окно ±30 с).
Нет пауз/FFmpeg — рез по времени. Соседние куски копируют непрерывные PCM-кадры;
индекс готовых к переиспользованию файлов публикуется после завершения всей
нарезки. Если разрезать не удалось, используется целый WAV. При ошибке STT
исходник и сведения о неудачном задании сохраняются для `--retry-failed`.

**Перед HTTP-STT** (локальный TinyASR/GigaAM или выбранный внешний multipart
endpoint): RMS и пик берутся из исходных PCM **куска**, относительно full scale.
Обозначим их M и P. При M ≤ −34 и P > −65 вычисляется
`G=min(−3−(M+18), −3−P, 30)` дБ (целевой пик, запас речи и максимум).
Реальное усиление округляется вниз до 0,1 дБ и включается от **3,0 дБ**.
Пример: M=−45, P=−25 → min(24,22,30)=+22. Короткий громкий щелчок ограничивает
прибавку по пику; абсолютно тихий сигнал не поднимается. **Это не детектор голоса**:
постоянный негромкий шум в рабочем диапазоне также может усилиться; различить
его и шёпот по двум числам нельзя. Порог/лимит — настройки, не обещание качества.
При усилении применяется highpass 80 Гц → volume → alimiter 0,95 без автоподъёма,
с компенсацией задержки; иначе сигнал не фильтруется. Последний кусок получает
0,8 с тишины в конце, затем FLAC без потерь. При сбое/таймауте (120 с) FFmpeg
HTTP получает исходный WAV **без** усиления/паддинга. Сервер TinyASR отдельно
добавляет по умолчанию 0,6 с **в начало**; на других серверах это не гарантируется.
Паддинг уменьшает риск обрезанной концовки, но не восстанавливает незаписанные слова.

**Перед локальным whisper.cpp** каждый кусок проходит свой `WHISPER_FILTER`:
highpass 100 → afftdn → dynaudnorm → alimiter → apad 0,6 с (значение по умолчанию),
затем VAD и распознавание. При ошибке/таймауте фильтра — исходный WAV.
HTTP-усиление сверху НЕ накладывается. Опциональный локальный whisper
при перепроверке короткого ответа HTTP получает собственную обработку.
Включать denoise для TinyASR «как в whisper» автоматически не следует.

**Проверка по журналу** (`~/.local/state/dictate/dictate.log`, если не задан LOG_FILE):
```sh
grep -E 'START .*primary=|track peaks|quiet audio|original WAV|SILENT input| TIMING:' ~/.local/state/dictate/dictate.log | tail -25
```
`START … primary=… raw=…`: пустой raw — вторая дорожка не нужна или не найдена.
`STOP … track peaks primary=… raw=… selected=raw` — восстановлено из резерва;
этой строки не должно быть при одной дорожке. Пустое число — измерить не удалось,
не 0 дБ. `quiet audio … STT boost +22 dB` означает **успешную** подготовку
усиленного куска, не успешную расшифровку. `TIMING` показывает фактический STT.
Не публикуйте полный лог: в нём могут быть названия окон и текст.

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

Порог вызова Gemini: `POLISH_MIN_WORDS` (5) и `POLISH_MIN_CHARS` (40) — более короткие тексты не отправляются в облако. Автопереключение срабатывает при `POLISH_LEARN_TARGET` правилах ИЛИ при `POLISH_LEARN_MAX_PAIRS` обработанных парах (по умолчанию 30), если `POLISH_AUTO_SWITCH=on`. После переключения `POLISH=rules` Gemini больше не вызывается, обучение останавливается. Состояние (сколько пар обработано) — `~/.local/state/dictate/polish-learn.json`, лог — `polish-learn.log`.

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
