<p align="center"><img src="gui-rs/data/io.github.phone1x.Nata.svg" width="84" alt=""></p>
<h1 align="center">Voxline</h1>
<p align="center"><strong>Голосовая диктовка для Windows и Linux</strong><br>Говорите — текст появляется там, где стоит курсор.</p>
<p align="center"><a href="https://github.com/PHONE1X/voxline/releases/download/v0.3.2/Voxline-Setup-0.3.2.exe"><strong>Скачать для Windows</strong></a> · <a href="#linux">Установить на Linux</a> · <a href="docs/screenshots/README.md">Все скриншоты</a></p>

| Windows 10/11 x64 · 0.3.2 | Linux / Wayland · 0.1.2 |
|:---:|:---:|
| [![Voxline в Windows — обзор и кнопка диктовки](docs/screenshots/windows-overview.png)](docs/screenshots/README.md#windows) | [![Voxline в Linux — обзор и настройка](docs/screenshots/linux-overview.png)](docs/screenshots/README.md#linux) |
| `Ctrl + Alt + U` или микрофон в трее | `Super + U` или кнопка в окне |

Поставьте курсор в поле ввода. Нажмите сочетание клавиш, скажите фразу и нажмите ещё раз. **TinyASR распознаёт речь на компьютере**. Для локальной диктовки не нужны облачные ключи.

## Windows

[Скачайте установщик 0.3.2](https://github.com/PHONE1X/voxline/releases/download/v0.3.2/Voxline-Setup-0.3.2.exe). TinyASR уже внутри. Плавающий микрофон включается в разделе «Управление». Повторный запуск с ярлыка открывает настройки.

Из версии 0.3.1 перейдите в «Обновление» → «Проверить обновления». Для более ранних версий закройте программу через меню трея и установите новую поверх старой.

[Инструкция для Windows](https://github.com/PHONE1X/voxline/tree/windows-port/windows-rs) · [Релизы и контрольные суммы](https://github.com/PHONE1X/voxline/releases/latest)

## Linux

Для Arch и CachyOS — [установка и настройка](#быстрый-старт). Основная ветка `no-translate` вставляет текст без перевода и смены стиля. Ниже описаны настройки Linux.

## Возможности

- **Быстрый локальный STT — TinyASR (рекомендуется).** Модель ~35 МБ, 6 потоков CPU, ~20–70× реального времени на обычной диктовке. Ставится одной кнопкой из GUI или командой, без ключей и без сети после скачивания.
- **GigaAM v3 (опционально).** Если локальный сервер GigaAM уже поднят на `127.0.0.1:19001`, Voxline умеет ходить и в него — качество на разговорной речи выше, скорость ниже.
- **Любой OpenAI-совместимый `/v1/audio/transcriptions`.** `CLOUD_URL` в конфиге можно направить на свой сервер.
- **Облачный вариант (явный выбор).** OpenRouter `openai/gpt-4o-mini-transcribe` (или другая модель) — если нужен внешний STT. Сбой loopback сам по себе не переключает запись в интернет.
- **Чистка расшифровки:**
  - `POLISH=on` — Gemini 3.1 Flash Lite (облако, ссылка на ключ прямо в GUI);
  - `POLISH=rules` — локальные правила: без сети и LLM, ~0.02 с (филлеры, повторы, пробелы, регистр + свои замены в TSV);
  - `POLISH=off` — сырой текст как есть.
- **Обучение правил через Gemini.** Пока включён Gemini, пары «сырой → чистый» копятся локально; раз в N пар Gemini предлагает короткие замены, они проверяются и попадают в автоправила. Набрав порог правил, Voxline сама переключается на `POLISH=rules` и перестаёт вызывать Gemini.
- **Новый GUI на Rust (GTK4 + libadwaita):** 7 разделов, тёмная тема, статус чистки/обучения, ссылки на получение ключей, одна кнопка «Установить и настроить всё локально: TinyASR + RUPunct Small (1 клик)».
- **Живой предпросмотр (опция, `STREAMING=on`):** пока идёт запись, промежуточный текст TinyASR печатается и обновляется **прямо в целевом окне** (там, куда затем будет вставлен итог; отдельное окно не создаётся). Если фокус ушёл из целевого окна — живой ввод ставится на паузу (в чужое окно ничего не печатается) и возобновляется при возврате. Если фокус не вернулся к стопу, итог не теряется и не улетает в чужое окно: Voxline откладывает его и сама заменит черновик в целевом окне, когда пользователь в него вернётся (или по таймауту ожидания, как обычная вставка). На стопе в целевом окне промежуточный текст обновляется до итогового на месте, только если итог близок к живому (меняется хвост); если финальная чистка сильно расходится с напечатанным — живой текст остаётся как есть, без стирания всего. Перед синтетическими Ctrl+V/Backspace помощник ждёт отпускания Super/Ctrl/Alt/Shift, иначе Hyprland ловит CTRL+SUPER+V и открывает pavucontrol-qt. **Включение заметно повышает нагрузку на CPU** — модель считается постоянно во время записи. По умолчанию выключено; переключатель в GUI «Запись звука».
- **Кнопка микрофона мышью (доступность):** внизу окна настроек всегда видна большая кнопка «Начать диктовку» / «Остановить и вставить» — горячую клавишу можно не нажимать. При старте из окна настроек Voxline запоминает предыдущее внешнее окно Hyprland (`focusHistoryID`) и возвращает туда фокус; при остановке снова возвращает фокус в целевое окно. В баре Quickshell (если включён виджет `dictate_indicator`) постоянную кнопку микрофона можно включить опцией `QS_BAR_MIC=on` (страница «Горячая клавиша» → «Кнопка микрофона в баре Quickshell»); по умолчанию индикатор, как и раньше, появляется только во время записи/обработки. Клик по включённой кнопке в баре не забирает фокус у целевого окна.
- **Hyprland:** возврат фокуса в окно, из которого начали диктовку; привязка `SUPER+U` из GUI. Работает и на других Wayland-окружениях (KDE, GNOME).
- **Quickshell (опционально):** интеграция в bar ii или отдельный виджет.

---

## Быстрый старт

### 1. Установка Voxline

Arch / CachyOS (одной командой, собирает пакет через `makepkg`):

```bash
curl -fsSL https://raw.githubusercontent.com/PHONE1X/voxline/no-translate/install.sh | bash
```

Или из клона репозитория:

```bash
git clone --branch no-translate https://github.com/PHONE1X/voxline.git
cd voxline
cd packaging/nata && makepkg -si && cd ../..
python3 gui-rs/install.py   # Rust-GUI в ~/.local/bin/whisper-dictate-gui (без sudo)
```

Можно собрать GUI отдельно:

```bash
cd gui-rs
cargo build --release --locked
cargo test --release --locked
python3 install.py
```

Откат установки GUI печатает сам `install.py` (команда `--rollback <каталог>`).

### 2. Настройка в один клик

Открой **Voxline** из меню или `~/.local/bin/whisper-dictate-gui` → «Обзор» → **«Установить и настроить всё локально: TinyASR + RUPunct Small (1 клик)»**.

Кнопка:
1. скачает исходники TinyASR (закреплённый коммит, ~3 МБ sparse) и русскую модель (~40 МБ);
2. соберёт `libtinyasr.so` (нужны `rust/cargo`, `git`, `ffmpeg`, `base-devel`);
3. поставит и запустит пользовательский сервис `tinyasr-stt.service` на `127.0.0.1:19002`;
4. выберет TinyASR для распознавания;
5. установит RUPunct Small (~30 МБ) и включит локальную пунктуацию. Если она недоступна, останутся уже выбранные правила либо текст без чистки;
6. по желанию привяжет `SUPER+U`.

Установка локальных компонентов из терминала:

```bash
whisper-dictate-setup tinyasr install      # установить и запустить локальный TinyASR
whisper-dictate-setup tinyasr status
whisper-dictate-setup rupunct install      # установить локальную пунктуацию
```

Ключи не обязательны для локального TinyASR. Если хочется Gemini-чистку или облачный STT без локального сервера — в GUI на страницах «API-ключи» / «Чистка текста» есть кнопки-ссылки:

- OpenRouter — <https://openrouter.ai/settings/keys>
- Google AI Studio (Gemini) — <https://aistudio.google.com/apikey>

---

## Как это работает

```
SUPER+U → PipeWire → WAV 16 кГц, s16, моно
        ├── основной вход (EasyEffects либо выбранный микрофон)
        └── резерв, только если настроен другой вход
                ↓ стоп: выбрать живой файл → очередь → нарезка
        ├── HTTP (TinyASR / GigaAM / явно выбранное облако):
        │   тихий кусок → ограниченное усиление; последний → +0,8 с тишины; FLAC
        └── whisper.cpp: отдельный WHISPER_FILTER → WAV → VAD → whisper-cli
        ▼
Чистка текста:  Gemini (POLISH=on)  |  локальные правила (POLISH=rules)  |  без чистки (POLISH=off)
        │       при POLISH_LEARN=on пары копятся → Gemini учит правила → автопереход на rules
        ▼
wl-copy + ydotool Ctrl+V в целевое окно (Hyprland возвращает фокус)
```

С сырым FIFINE в `RECORD_TARGET` и `RECORD_FALLBACK_TARGET=auto` обычно пишется
**один** файл: если первый ALSA-источник и есть этот FIFINE, резерв был бы его копией.
Для двух независимых путей от одного микрофона выберите **EasyEffects** основным,
а FIFINE — резервным. Это страховка от отказа обработки, а не второго физического микрофона.
Если физических входов несколько, задайте резерв точным именем, а не полагайтесь на порядок.
Пик ниже порога не означает, что тихая речь «удаляется» из каждого куска:
на стопе оценивается запись целиком, а усиление HTTP считается отдельно на каждом куске.
Формула, примеры и [как читать лог](docs/ARCHITECTURE.md#аудиотракт-и-диагностика) — в документации.

Подробнее об архитектуре, файлах и потоках данных — в [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

### Локальный TinyASR

- Установщик: `lib/tinyasr_install.py`, сервер: `lib/tinyasr_stt.py`.
- Файлы: `~/.local/share/whisper-dictate/tinyasr/{libtinyasr.so, models/, upstream/, tinyasr_stt.py}`.
- Сервис: `~/.config/systemd/user/tinyasr-stt.service`, порт `127.0.0.1:19002`, память ~70 МБ, загрузка ~0.2 с.
- Модель: `en-ru-uk.tzf` из upstream `dkaraush/tinyasr` (GPL-3.0, коммит закреплён в установщике), лицензия скачиваемого кода/модели — GPL-3.0; сам репозиторий Voxline распространяется под MIT.
- Перед распознаванием сервер добавляет 0.6 с тишины в начало — без этого TinyASR иногда срезает первое слово.
- Нужные пакеты для сборки: Arch/CachyOS `sudo pacman -S --needed rust git base-devel ffmpeg`, Debian/Ubuntu `sudo apt install rustc cargo git build-essential ffmpeg`.
- Проверка: `curl http://127.0.0.1:19002/health`, лог: `journalctl --user -u tinyasr-stt -n 30`.

### Чистка текста и обучение правилам

| Режим | Как включить | Что делает |
|---|---|---|
| Gemini | `POLISH=on` | Пунктуация, регистр, филлеры, явные ошибки STT; ~1.2–1.6 с, облако |
| Правила | `POLISH=rules` | Офлайн ~0.02 с: филлеры, повторы, пробелы, регистр + свои замены |
| RUPunct Small | `POLISH=small` | Локально только пунктуация/регистр (BERT-small INT8 ~29 МБ, ~0.25 с), слова не удаляет |
| Выкл | `POLISH=off` | Текст TinyASR как есть (пунктуация/регистр у него уже есть) |

- Свои правила: `~/.config/whisper-dictate/polish-rules.tsv` — строки `что_заменить<TAB>на_что`, можно `/регулярка/`.
- Автоправила: `~/.config/whisper-dictate/polish-rules-auto.tsv` — их пишет `lib/polish-learn.py`.
- Обучение: `POLISH_LEARN=on` — при успешной чистке Gemini пара «сырой → чистый» сохраняется в `~/.local/state/dictate/polish-pairs.jsonl` (0600, это текст диктовок). Раз в `POLISH_LEARN_EVERY` пар (по умолчанию 6) Gemini предлагает короткие замены, они проверяются по реальным парам и дописываются в автоправила. При `POLISH_AUTO_SWITCH=on` и достижении `POLISH_LEARN_TARGET` правил (по умолчанию 15) `POLISH` автоматически становится `rules`, и Gemini перестаёт вызываться.
- Ручной сбор: `whisper-dictate --learn-rules` или кнопка в GUI.
- **RUPunct Small** (`POLISH=small`): локальная модель RUPunct/RUPunct_small (MIT, ONNX INT8 29 МБ, onnxruntime+tokenizers в отдельном venv) восстанавливает пунктуацию и регистр, не удаляет слова. Установка: `whisper-dictate-setup rupunct install` или кнопка в GUI «Чистка текста»; ~0.25 с на диктовку, без сети.
- Экономия времени Gemini: `POLISH_MIN_WORDS` / `POLISH_MIN_CHARS` — короче порога текст вставляется без облачной чистки (0 отключает порог); `POLISH_LEARN_MAX_PAIRS` — жёсткий предел обучения, после него автопереключение на `rules` даже при недоборе `POLISH_LEARN_TARGET`. Полностью без Gemini: `POLISH=rules` (0.02 с) или `POLISH=off`.
- В GUI на странице «Чистка текста» видно: текущий режим, включено ли обучение/автопереключение, сколько накоплено/разобрано пар и сколько правил.

---

## GUI

Rust-GUI (`gui-rs`, GTK4 + libadwaita), 7 разделов:

1. **Обзор** — последний запуск, быстрая настройка в один клик, ссылки на ключи, автонастройка.
2. **Распознавание** — статус и запуск/остановка GigaAM и TinyASR, `/health`, выбор `CLOUD_URL`, установка TinyASR с нуля, whisper.cpp, OpenRouter.
3. **Звук** — источник PipeWire, резервный вход, усиление тихого голоса, фильтр.
4. **Чистка текста** — статус чистки/обучения, режим Gemini / правила / выкл, правила и автоправила, параметры Gemini, обучение правил.
5. **API-ключи** — OpenRouter и Google AI Studio, ключ вводится скрытым полем и не попадает в argv/конфиг; ссылки на получение ключей.
6. **Горячая клавиша** — проверка/привязка/снятие `SUPER+U` для Hyprland.
7. **Проверка** — самопроверка установки, хвост лога, статус Quickshell.

Установка GUI: `cd gui-rs && cargo build --release --locked && python3 install.py`.
Исходники и заметки разработчика — в [gui-rs/README.md](gui-rs/README.md).

---

## Конфигурация

Приоритет: `DICTATE_<КЛЮЧ>` в окружении > `~/.config/whisper-dictate/dictate.conf` > `/etc/whisper-dictate/dictate.conf` > значение по умолчанию.

Основные ключи `dictate.conf`:

| Ключ | Назначение |
|---|---|
| `CLOUD_URL` | Адрес `/v1/audio/transcriptions`: `http://127.0.0.1:19002/...` (TinyASR), `:19001` (GigaAM), OpenRouter и др. |
| `STT` | `openrouter:<модель>`, `local` или облачная метка; для loopback-сервера ключ OpenRouter не нужен |
| `RECORD_TARGET` / `RECORD_FALLBACK_TARGET` | Источник PipeWire и запасной вход |
| `WHISPER_FILTER` | FFmpeg-фильтр только для локального whisper.cpp, не для TinyASR/GigaAM/OpenRouter |
| `STT_QUIET_MEAN` / `STT_QUIET_TARGET` / `STT_QUIET_MAX_GAIN` | Только HTTP: порог RMS −34 дБFS, цель пика −3 дБFS, предел +30 дБ |
| `CLOUD_CHUNK_SECONDS` | Размер куска для серверного STT (без активной строки — 15 с; можно задать 60) |
| `POLISH` | `on` (Gemini) / `rules` / `off` |
| `POLISH_MODEL`, `POLISH_KEY_FILE`, `POLISH_TIMEOUT`, `POLISH_URL` | Параметры Gemini |
| `POLISH_RULES_FILE`, `POLISH_RULES_AUTO_FILE` | Файлы ручных и автоматических правил |
| `POLISH_LEARN`, `POLISH_LEARN_EVERY`, `POLISH_LEARN_TARGET`, `POLISH_AUTO_SWITCH` | Обучение правил через Gemini и автопереключение |
| `LOCAL_STT` | Резервный локальный whisper.cpp (`on`/`off`) |

Для loopback-распознавания HTTP-заголовок Authorization не используется, прокси и резервный сетевой провайдер не вызываются. Пользовательские внешние STT-серверы требуют HTTPS и явного доверия владельцу endpoint.

Секреты в `dictate.conf` не хранятся. Ключи ищутся в `OPENROUTER_API_KEY` / `GEMINI_API_KEY`, `~/.config/whisper-dictate/secrets.env` (0600), libsecret. Ключ Gemini для чистки также читается из `POLISH_KEY_FILE` (по умолчанию `~/.config/opencode/keys/google-aistudio.key`).

---

## Команды

```bash
whisper-dictate                        # старт/стоп записи (или бинд SUPER+U)
whisper-dictate --learn-rules          # собрать правила чистки из накопленных пар
whisper-dictate --retry-failed         # повторить нераспознанные записи
whisper-dictate-setup tinyasr install|status|uninstall
whisper-dictate-setup status|test [--full]
whisper-dictate-setup last
whisper-dictate-setup key openrouter|gemini     # значение со stdin
whisper-dictate-setup keys --list
whisper-dictate-setup conf KEY [VALUE]
whisper-dictate-setup bind status|apply --key "SUPER + U"|remove
whisper-dictate-setup auto local|cloud
whisper-dictate-setup whisper-models status|download NAME
whisper-dictate-setup accel status|install vulkan|hip|cuda
whisper-dictate-setup qs ii|standalone status|install|remove
whisper-dictate-gui [--version|--help]
```

---

## Приватность и данные

- **В полностью локальном профиле** аудио и текст остаются на ПК: TinyASR/GigaAM/whisper работают локально, правила чистки — локально.
- **В облако уходит только то, что включено явно:** при `POLISH=on` — текст на Google Gemini; при облачном STT — аудио на OpenRouter/выбранный сервер; при обучении — накопленные текстовые пары отправляются в Gemini для выделения правил.
- Пары для обучения лежат в `~/.local/state/dictate/polish-pairs.jsonl` с правами 0600; их можно удалить в любой момент (или выключить `POLISH_LEARN`).
- Ключи не выводятся в GUI, логах и аргументах команд.

---

## Требования

- Wayland: `wl-clipboard`, `ydotool` (запущен `ydotoold`), PipeWire (`pw-record`), `ffmpeg`, `jq`, `fish`, `curl`, `libnotify`, `libsecret`.
- GUI: GTK4 ≥ 4.6, libadwaita ≥ 1.2, Rust/cargo (сейчас собрано на rustc 1.100, gtk4 0.9.7, libadwaita 0.7.2).
- Локальный TinyASR: `rust/cargo`, `git`, `ffmpeg`, `base-devel` (gcc), ~100 МБ на диске, ~70 МБ RAM.
- Локальный whisper.cpp (опционально): `whisper-cpp`, `ggml-vulkan`, модели ggml.

---

## Структура репозитория

```
bin/        whisper-dictate (запись/очередь/вставка), whisper-dictate-setup (CLI),
            whisper-dictate-gui (старый Python GUI, для совместимости)
gui-rs/     новый Rust GUI (GTK4/libadwaita): Cargo.toml, src/, install.py, тесты
lib/        fish- и python-модули: common/setup-core, dictate-split, engines,
            polish-rules.py, polish-learn.py,
            tinyasr_stt.py, tinyasr_install.py, qs-integrate, ...
etc/        системный dictate.conf с примерами настроек
share/      desktop-файлы, шаблон secrets.env, виджеты Quickshell
packaging/  PKGBUILD для nata
tests/      tests/run.fish + tests/cloud (песочница Voxline без экрана/облака)
docs/       ARCHITECTURE.md, галерея скриншотов
```

---

## Разработка и проверка

```bash
fish -n bin/whisper-dictate bin/whisper-dictate-setup lib/*.fish
python3 -m py_compile lib/*.py gui-rs/install.py
(cd gui-rs && cargo test --release --locked)
fish tests/run.fish
```

Проверка облачного пути без экрана и без реальных ключей:
`tests/cloud/README.md` (`run.sh`, `scen.sh`, `stub_stt.py`).

---

## Лицензии и благодарности

- **Voxline** — MIT (`LICENSE`).
- **TinyASR** — <https://github.com/dkaraush/tinyasr> и веса `TelegramMessenger/TinyASR`, лицензия GPL-3.0. Не входит в репозиторий: установщик скачивает закреплённый коммит и модель во время установки.
- **GigaAM v3** — Сбер, MIT; отдельный локальный сервер (в репозиторий Voxline не входит, подключается через `CLOUD_URL`).
- **whisper.cpp / ggml** — MIT (Vulkan-сборка в `packaging/whisper.cpp-vulkan`).
- Модели Gemini / OpenRouter-модели — по условиям соответствующих сервисов.

---

## Частые вопросы

**Это точно локально?** Да, при `CLOUD_URL=http://127.0.0.1:...` и `POLISH=rules` или `off` аудио и текст никуда не уходят. Следи за `POLISH=on` (текст → Gemini) и облачным `CLOUD_URL`.

**Нужен ли ключ OpenRouter для локального TinyASR?** Нет, loopback-сервер работает без ключа. Ключ нужен только для облачного STT или Gemini-чистки (у Gemini свой ключ Google AI Studio).

**Почему GigaAM не ставится из репо?** Его модель заметно тяжелее (~215 МБ) и это отдельный проект. Voxline понимает его endpoint `:19001`, если он уже запущен; базовый локальный вариант для всех — TinyASR.

**Почему `whisper-dictate`?** Историческое имя скрипта/конфига. Локальный whisper.cpp остался опциональным резервом (`STT=local`), а не обязательной частью.
