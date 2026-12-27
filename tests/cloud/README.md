Проверка облачного распознавания без экрана и без OpenRouter (23.11.2026).
- stub_stt.py <порт> <сценарий> — заглушка /audio/transcriptions: 200[:задержка], 403, 402f (in-flight), 402c (кредиты), 401, 429, 500, 503, hang.
- run.sh <wav> [VAR=val …] — воркер в песочнице (свой HOME, заглушки tests/stubs, DICTATE_DRY_RUN=1); SCRIPT_UNDER_TEST и CONF_SRC — проверить установленный скрипт с настоящим конфигом.
- scen.sh <сценарий> [wav] [VAR=val …] — поднимает заглушку и гоняет run.sh с DICTATE_CLOUD_URL; пример: ./scen.sh 403,200
Пути /tmp/opencode/nt внутри скриптов — рабочий каталог (wav: sine через ffmpeg или espeak-ng -v ru).
