# Nata

> **Ветка `no-translate`** — версия без перевода (RU→EN и любой другой) и без
> режима текста с эмодзи: распознанный русский текст вставляется как есть.
> Установка одной командой:
>
> ```bash
> curl -fsSL https://raw.githubusercontent.com/PHONE1X/nata/no-translate/install.sh | bash
> ```
>
> Обычная версия с переводом и эмоциями — ветка `master`:
> `NATA_BRANCH=master bash install.sh` или тот же `curl` с `master` в пути.

Голосовая диктовка для Linux (Wayland). Команды и конфиг по-прежнему называются `whisper-dictate`. Нажал горячую клавишу, говоришь, нажал её ещё раз — распознанный текст вставляется в активное окно.

![Главное меню настройки](docs/screenshots/setup-main.png)
![Выбор распознавания речи](docs/screenshots/setup-stt.png)

## Как это работает

1. **Запись.** Первый запуск `whisper-dictate` (по умолчанию горячая клавиша `SUPER + U`) начинает запись с микрофона через PipeWire (`pw-record`, 16 кГц, моно). Второй запуск останавливает её.
2. **Разбиение.** Длинная запись режется на куски по `CHUNK_SECONDS` (по умолчанию 120 с), чтобы каждый кусок распознавался отдельно.
3. **Распознавание (STT).** Каждый кусок идёт либо в облако (OpenRouter, Gemini), либо в локальный `whisper-cli` (whisper.cpp). Если облако недоступно или вернуло ошибку, кусок распознаётся локально.
4. **Вставка.** Текст кладётся в буфер обмена (`wl-copy`) и вставляется в окно через `ydotool` (Ctrl+V).

На Hyprland скрипт дополнительно запоминает окно, из которого начали диктовать, и возвращает фокус туда перед вставкой. На других окружениях текст вставляется в то окно, которое активно в момент вставки.

## Приватность

По умолчанию распознавание **полностью локальное**: аудио не покидает компьютер. Облако включается явно (`STT=openrouter` или `STT=gemini`) и требует API-ключа.

## Требования

- Wayland с `wl-clipboard`, `ydotool` (запущен `ydotoold`), PipeWire (`pw-record`), `ffmpeg`, `jq`, `fish`, `libsecret` (`secret-tool`), `libnotify`, `curl`.
- Для локального распознавания нужны `whisper-cpp` (`whisper-cli`, ставится из репозитория как зависимость пакета) и модели `ggml-*.bin`, которые уже лежат на диске. Модели whisper не скачиваются.
- Распознавание идёт на видеокарте через `ggml-vulkan` (зависимость пакета; AMD/Intel/NVIDIA). Без GPU whisper работает на процессоре, но в разы медленнее: `whisper-dictate --test` об этом предупредит.
- Для GUI-настройки: `python-gobject` и `gtk4` (ставятся как зависимости пакета). Для TUI в терминале: `fzf`. Без него работает CLI.

Привязки к окружению нет: основной сценарий работает на Hyprland, KDE Plasma, GNOME и других Wayland-окружениях. Quickshell не нужен.

## Установка

Одной командой (клонирует репозиторий и собирает пакет `nata` через `makepkg -si`):

```
bash -c "$(curl -fsSL https://raw.githubusercontent.com/PHONE1X/nata/master/install.sh)"
```

Или вручную из клона:

```
git clone https://github.com/PHONE1X/nata && cd nata/packaging/nata && makepkg -si
```

Публикация в AUR пока не сделана; когда появится, пакет будет ставиться через `paru -S nata`.

Установка раскладывает:

- `/usr/bin/whisper-dictate`, `/usr/bin/whisper-dictate-setup`, `/usr/bin/whisper-dictate-gui`;
- `/usr/lib/whisper-dictate/` (библиотеки и заготовки интеграции Quickshell);
- `/etc/whisper-dictate/dictate.conf` (системный конфиг);
- `/usr/share/whisper-dictate/secrets.env.example`;
- `.desktop`-файлы в `/usr/share/applications/`.

После установки запустите `whisper-dictate-gui` (или `whisper-dictate-setup`).

## Настройка

Окно настройки (`whisper-dictate-gui`) — основной способ. Все разделы в одном окне:

- **Автонастройка** — кнопка в шапке окна, работает с любой страницы. Nata определяет видеокарту, видеопамять, процессор и ОЗУ и спрашивает одно: локально или в облаке. Локально — ставит нужный ускоритель, качает подходящую модель whisper и VAD. В облаке — спрашивает ключ OpenRouter, модель распознавания выбирает сама из живого списка OpenRouter, локальную модель качает про запас. То же из терминала: `whisper-dictate-setup auto local`.
- **Последний запуск** (на страницах «Автонастройка» и «Распознавание»): где на самом деле распознавали — в облаке или на этом компьютере, почему облако отказалось (например, не хватает $0.50 на балансе) и сколько заняло. Там же — остаток баланса OpenRouter. Из терминала: `whisper-dictate-setup last`.

- **Распознавание**: облако OpenRouter (выпадающий список всех моделей распознавания с ценой за минуту, или любая модель вручную) либо локально. Ускоритель: Авто / Vulkan / ROCm / CUDA / процессор; недостающий пакет (`ggml-vulkan`, `ggml-hip`, `ggml-cuda`) ставится кнопкой через окно пароля (pkexec). Модели whisper и VAD скачиваются кнопкой «Скачать» в выбранную папку.
- **API-ключи**: OpenRouter, Gemini. Поле скрытое, ключ уходит в libsecret (или в `secrets.env`, если libsecret недоступен).
- **Горячая клавиша**: на Hyprland записывает привязку; на других окружениях показывает, где назначить команду `whisper-dictate`.
- **Quickshell**: кнопки подключения виджета (см. ниже).
- **Проверка**: самотест установки.

Терминальный вариант: `whisper-dictate-setup --tui` (нужен `fzf`) или `whisper-dictate-setup --cli`.

Прямые команды:

```
whisper-dictate-setup key openrouter                  # значение со stdin
whisper-dictate-setup conf MODEL /путь/к/ggml-medium.bin
whisper-dictate-setup whisper-models status|download ggml-large-v3-turbo.bin
whisper-dictate-setup accel status|install vulkan|hip|cuda
whisper-dictate-setup ollama status|install vulkan|rocm|cuda|cpu|pull NAME
whisper-dictate-setup stt-models [--refresh]          # облачные модели OpenRouter
whisper-dictate-setup stt-models --best               # модель, которую выбрала бы автонастройка
whisper-dictate-setup keys --credits                  # остаток баланса OpenRouter
whisper-dictate-setup last                            # что было в последнем задании
whisper-dictate-setup bind apply --key "SUPER + U"    # Hyprland
whisper-dictate-setup qs ii install                   # или: qs standalone install
whisper-dictate-setup doctor [--fix]
whisper-dictate --test [--full]                       # самопроверка
```

## Конфиг и секреты

Приоритет настроек: переменная `DICTATE_<КЛЮЧ>` в окружении > `~/.config/whisper-dictate/dictate.conf` > `/etc/whisper-dictate/dictate.conf` > значение по умолчанию.

Ключи API ищутся в таком порядке: переменные окружения (`OPENROUTER_API_KEY`, `GEMINI_API_KEY`) > `~/.config/whisper-dictate/secrets.env` (права 0600) > libsecret. Ключи, сохранённые раньше под именем `illogical-impulse`, при первой записи копируются в новую запись и продолжают работать.

## Quickshell

Два варианта интеграции, оба подключаются кнопкой в GUI или командой `whisper-dictate-setup qs <ii|standalone> install`. Удаление (`remove`) убирает только то, что добавил модуль.

- **Отдельный виджет** (`standalone`): самостоятельный индикатор записи и очереди. Копируется в `~/.config/quickshell/whisper-dictate/`. Запуск: `qs -c whisper-dictate` (можно добавить в автозапуск Hyprland).
- **Logical Impulse (ii)**: кнопка диктовки в правой части бара и пункт «Диктовка» в настройках ii. Установщик добавляет блоки между маркерами `// whisper-dictate >>>` и `// whisper-dictate <<<` в `settings.qml`, `modules/common/Persistent.qml` и `modules/ii/bar/BarContent.qml`. Перед записью он проверяет, что нужные места в файлах найдены ровно один раз; если версия ii отличается, ничего не меняется и выводится ошибка. После установки перезапустите Quickshell.

Виджеты написаны по структуре upstream Logical Impulse и в этой среде не запускались: проверьте на своей сессии Quickshell.

## Тесты

```
fish tests/run.fish
```

Тесты работают в песочнице: заглушки `secret-tool`, `whisper-cli`, `hyprctl` и другие. Реальные ключи, конфиги и записи в кейринг не трогаются.

## Структура

```
bin/        whisper-dictate (переключатель записи), whisper-dictate-setup (настройка), whisper-dictate-gui (GTK-окно)
lib/        общие функции, распознавание, настройка, адаптер окна (wm.fish), qs-integrate.py (интеграция Quickshell)
etc/        системный dictate.conf
share/      .desktop-файлы, шаблон secrets.env, виджеты Quickshell (quickshell/ii, quickshell/standalone)
packaging/  PKGBUILD для nata и whisper.cpp-vulkan
tests/      песочничные тесты
docs/       скриншоты
```

## Лицензия

MIT, см. [LICENSE](LICENSE).

## Локальные правила и обучение через Gemini (28.12.2026)

`POLISH` = `on` (Gemini) | `off` (без чистки) | `rules` (локальные правила, `lib/polish-rules.py`, файлы `~/.config/whisper-dictate/polish-rules.tsv` и `polish-rules-auto.tsv`). При `POLISH_LEARN=on` и `POLISH=on` пары «сырой → Gemini» копятся в `~/.local/state/dictate/polish-pairs.jsonl`, `lib/polish-learn.py` раз в `POLISH_LEARN_EVERY` пар просит Gemini выделить короткие замены, пишет проверенные в `polish-rules-auto.tsv`; при `POLISH_AUTO_SWITCH=on` и `POLISH_LEARN_TARGET` правилах `POLISH` сам становится `rules`. Ручной запуск: `whisper-dictate --learn-rules`. GUI: `gui-rs` (Rust/GTK4/libadwaita, `~/.local/bin/whisper-dictate-gui`).

## Локальный TinyASR v repozitorii (28.12.2026)

`lib/tinyasr_install.py` + `lib/tinyasr_stt.py`: `whisper-dictate-setup tinyasr install` скачивает закреплённый исходник dkaraush/tinyasr (~3 МБ sparse), собирает `libtinyasr.so`, качает русскую модель en-ru-uk + VAD + tinypar (~40 МБ) в `~/.local/share/whisper-dictate/tinyasr` и ставит/запускает user-юнит `tinyasr-stt.service` на :19002. В Rust GUI: кнопка «Установить локальный TinyASR и настроить всё (1 клик)» на Обзоре и установка на странице Распознавание. Удаление: `whisper-dictate-setup tinyasr uninstall`.
