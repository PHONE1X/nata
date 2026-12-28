#!/usr/bin/env python3
"""Сборка локальных правил чистки из пар «сырой текст → Gemini».

Пары копятся Nata при POLISH=on и POLISH_LEARN=on в
~/.local/state/dictate/polish-pairs.jsonl. Этот скрипт раз в N новых пар
просит Gemini выделить устойчивые короткие замены и дописывает проверенные
правила в ~/.config/whisper-dictate/polish-rules-auto.tsv. Когда правил
набралось POLISH_LEARN_TARGET и POLISH_AUTO_SWITCH=on, в dictate.conf
переключается POLISH=rules (Gemini перестаёт вызываться). Запускается в фоне
из Nata или вручную: whisper-dictate --learn-rules.
"""
import fcntl
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

HOME = os.path.expanduser("~")


def path_env(name, default):
    return os.path.expanduser(os.environ.get(name, default)).replace("~", HOME, 1)


PAIRS = path_env("POLISH_PAIRS_FILE", "~/.local/state/dictate/polish-pairs.jsonl")
STATE = path_env("POLISH_LEARN_STATE", "~/.local/state/dictate/polish-learn.json")
AUTO_RULES = path_env("POLISH_RULES_AUTO_FILE", "~/.config/whisper-dictate/polish-rules-auto.tsv")
USER_RULES = path_env("POLISH_RULES_FILE", "~/.config/whisper-dictate/polish-rules.tsv")
CONF = path_env("DICTATE_USER_CONF", "~/.config/whisper-dictate/dictate.conf")
LOG = path_env("POLISH_LEARN_LOG", "~/.local/state/dictate/polish-learn.log")
LOCK = path_env("POLISH_LEARN_LOCK", "~/.local/state/dictate/polish-learn.lock")
EVERY = max(1, int(os.environ.get("POLISH_LEARN_EVERY", "6") or 6))
TARGET = max(1, int(os.environ.get("POLISH_LEARN_TARGET", "15") or 15))
MAX_PAIRS = max(0, int(os.environ.get("POLISH_LEARN_MAX_PAIRS", "30") or 0))
AUTO_SWITCH = (os.environ.get("POLISH_AUTO_SWITCH", "off") or "off").lower() in ("on", "1", "yes", "true")
MODEL = os.environ.get("POLISH_MODEL", "gemini-3.1-flash-lite")
URL = os.environ.get(
    "POLISH_URL", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
)
KEY_FILE = path_env("POLISH_KEY_FILE", "~/.config/opencode/keys/google-aistudio.key")
SECRETS = path_env("POLISH_SECRETS", "~/.config/whisper-dictate/secrets.env")


def log(msg):
    line = time.strftime("%Y-%m-%d %H:%M:%S ") + msg + "\n"
    try:
        os.makedirs(os.path.dirname(LOG), exist_ok=True)
        with open(LOG, "a", encoding="utf-8") as f:
            f.write(line)
    except OSError:
        pass


def say(msg):
    print(msg)
    log(msg)


def read_json(p, default):
    try:
        with open(p, encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return default


def write_json(p, obj):
    os.makedirs(os.path.dirname(p), exist_ok=True)
    tmp = p + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(obj, f)
    os.chmod(tmp, 0o600)
    os.replace(tmp, p)


def acquire():
    # Отдельный файл, а не каталог с owner. Kernel освобождает flock при
    # выходе процесса, даже аварийном. Не unlink: все работники блокируют один inode.
    os.makedirs(os.path.dirname(LOCK), mode=0o700, exist_ok=True)
    fd = os.open(LOCK + ".flock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        os.close(fd)
        return None
    return fd


def release(lock):
    if lock is not None:
        os.close(lock)


def api_key():
    key = os.environ.get("POLISH_API_KEY", "").strip()
    if key:
        return key
    try:
        with open(KEY_FILE, encoding="utf-8") as f:
            key = f.read().strip()
            if key:
                return key
    except OSError:
        pass
    try:
        with open(SECRETS, encoding="utf-8") as f:
            for line in f:
                if line.strip().startswith("GEMINI_API_KEY="):
                    return line.split("=", 1)[1].strip().strip("\"'")
    except OSError:
        pass
    for app in ("whisper-dictate", "illogical-impulse"):
        try:
            raw = subprocess.run(
                ["secret-tool", "lookup", "application", app],
                capture_output=True, text=True, timeout=5,
            ).stdout.strip()
            if raw:
                obj = json.loads(raw)
                keys = obj.get("apiKeys", {})
                method = obj.get("method", "")
                if method in ("", "plain") and isinstance(keys, dict):
                    val = keys.get("google") or keys.get("gemini") or keys.get("polish")
                    if val:
                        return str(val).strip()
        except Exception:
            pass
    return ""


def read_pairs():
    out = []
    try:
        with open(PAIRS, encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                except Exception:
                    continue
                raw = str(obj.get("raw", "")).strip()
                pol = str(obj.get("polished", "")).strip()
                if raw and pol:
                    out.append((raw, pol))
    except OSError:
        pass
    return out


def existing_rules(path):
    res = []
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                line = line.rstrip("\n")
                if not line.strip() or line.lstrip().startswith("#") or "\t" not in line:
                    continue
                pat, rep = line.split("\t", 1)
                if pat:
                    res.append((pat, rep))
    except OSError:
        pass
    return res


def ask_gemini(pairs):
    key = api_key()
    if not key:
        return None, "нет ключа Gemini"
    blocks = []
    for i, (raw, pol) in enumerate(pairs, 1):
        blocks.append(f"--- ПАРА {i} ---\nСЫРОЙ: {raw[:1400]}\nЧИСТЫЙ: {pol[:1400]}")
    sys_prompt = (
        "Ты — инженер локального корректора русской речи. Даны пары расшифровок: "
        "сырой текст распознавания и вычищенный текст. Найди только устойчивые короткие "
        "замены, исправляющие повторяющиеся ошибки распознавания: имена, названия, "
        "аббревиатуры, технические термины, искажённые слова. Верни СТРОГО строки TSV "
        "без заголовка, пояснений и Markdown: что_заменить<TAB>на_что. Замены должны "
        "дословно встречаться в сыром и чистый — в исправленном тексте. Только литеральные "
        "фрагменты (не регулярные выражения), от 2 до 80 символов, 1–4 слова. НЕ включай "
        "слова-паразиты, регистр, пунктуацию, перестановку слов. Максимум 8 правил. "
        "Если устойчивых замен нет — верни пустую строку."
    )
    body = json.dumps({
        "model": MODEL,
        "messages": [
            {"role": "system", "content": sys_prompt},
            {"role": "user", "content": "\n\n".join(blocks)},
        ],
        "temperature": 0,
        "max_tokens": 1024,
    }).encode()
    req = urllib.request.Request(
        URL, data=body,
        headers={"Authorization": "Bearer " + key, "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=45) as r:
            payload = json.loads(r.read())
    except urllib.error.HTTPError as e:
        return None, f"Gemini HTTP {e.code}"
    except Exception as e:
        return None, f"Gemini ошибка: {str(e)[:120]}"
    try:
        text = payload["choices"][0]["message"]["content"] or ""
    except Exception:
        return None, "Gemini: неожиданный ответ"
    return text, None


def parse_rules(text, pairs, known):
    raw_all = [r for r, _ in pairs]
    pairs_clean = [p for _, p in pairs]
    out = []
    seen = set(pat for pat, _ in known) | set()
    for line in (text or "").splitlines():
        line = line.strip()
        if not line or line.startswith("```"):
            continue
        line = re.sub(r"^\s*(?:[-*•]|\d+[.)])\s*", "", line)
        if "\t" not in line:
            continue
        pat, rep = line.split("\t", 1)
        pat, rep = pat.strip().strip("\"'`"), rep.strip().strip("\"'`")
        if not pat or not rep or pat == rep:
            continue
        if len(pat) < 2 or len(pat) > 80 or len(rep) > 120:
            continue
        if pat.startswith("/") or "\n" in pat or "\n" in rep:
            continue
        if pat in seen:
            continue
        # Защита от галлюцинаций: замена должна опираться на реальные пары.
        if not any(pat in r and rep in p for r, p in pairs):
            continue
        # Не даём правилу срабатывать слишком широко: не одно короткое служебное слово.
        if len(pat) < 3 and not any(ch.isupper() for ch in pat):
            continue
        seen.add(pat)
        out.append((pat, rep))
        if len(out) >= 8:
            break
    return out


def count_rules(paths):
    seen = set()
    for p in paths:
        for pat, _ in existing_rules(p):
            seen.add(pat)
    return len(seen)


def set_conf_polish_rules():
    try:
        with open(CONF, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except OSError:
        return False
    out, done = [], False
    for line in lines:
        if re.match(r"^\s*POLISH\s*=", line):
            if not done:
                out.append("POLISH=rules")
                done = True
            # дубли активного ключа убираем
        else:
            out.append(line)
    if not done:
        out.append("POLISH=rules")
    if out == lines:
        return False
    os.makedirs(os.path.dirname(CONF), exist_ok=True)
    tmp = CONF + ".learn-tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
    os.chmod(tmp, os.stat(CONF).st_mode & 0o777)
    os.replace(tmp, CONF)
    return True


def main():
    force = "--force" in sys.argv
    if not os.path.isfile(PAIRS):
        if force:
            say("пар ещё нет — нечего учить")
        return 0
    pairs = read_pairs()
    state = read_json(STATE, {"processed": 0})
    processed = int(state.get("processed", 0))
    new_count = len(pairs) - processed
    if new_count < EVERY and not force:
        return 0
    if state.get("failed_at", 0) and time.time() - state["failed_at"] < 300 and not force:
        return 0
    lock = acquire()
    if lock is None:
        return 0
    try:
        pairs = read_pairs()
        state = read_json(STATE, {"processed": processed})
        processed = int(state.get("processed", 0))
        new_pairs = pairs[processed:]
        if not new_pairs:
            return 0
        batch = new_pairs[:20]
        text, err = ask_gemini(batch)
        if err:
            state["failed_at"] = int(time.time())
            write_json(STATE, state)
            say("обучение правил: " + err)
            return 0
        known = existing_rules(AUTO_RULES) + existing_rules(USER_RULES)
        new_rules = parse_rules(text, batch, known)
        # Отмечаем обработанными только реально взятые пары (даже если правил 0).
        state["processed"] = processed + len(batch)
        state.pop("failed_at", None)
        if new_rules:
            os.makedirs(os.path.dirname(AUTO_RULES), exist_ok=True)
            header = not os.path.isfile(AUTO_RULES) or os.path.getsize(AUTO_RULES) == 0
            with open(AUTO_RULES, "a", encoding="utf-8") as f:
                if header:
                    f.write("# auto-generated by polish-learn.py (Gemini); редактируется вручную\n")
                for pat, rep in new_rules:
                    f.write(f"{pat}\t{rep}\n")
            os.chmod(AUTO_RULES, 0o600)
        total = count_rules([AUTO_RULES, USER_RULES])
        processed = int(state.get("processed", processed))
        msg = f"обработано новых пар: {len(batch)}, добавлено правил: {len(new_rules)}, всего правил: {total}"
        reached_rules = total >= TARGET
        reached_pairs = MAX_PAIRS > 0 and processed >= MAX_PAIRS
        if AUTO_SWITCH and (reached_rules or reached_pairs):
            conf_polish = ""
            try:
                with open(CONF, encoding="utf-8") as f:
                    for ln in f:
                        if re.match(r"^\s*POLISH\s*=", ln):
                            conf_polish = ln.split("=", 1)[1].strip()
            except OSError:
                pass
            reason = (f"достигнут порог {TARGET} правил" if reached_rules
                      else f"обучение ограничено {MAX_PAIRS} парами")
            if conf_polish == "on":
                if set_conf_polish_rules():
                    msg += f"; {reason} — POLISH переключён на rules (Gemini отключён)"
                else:
                    msg += "; но не удалось переключить POLISH на rules"
            elif conf_polish:
                msg += f"; POLISH уже {conf_polish}"
        write_json(STATE, state)
        say("обучение правил: " + msg)
        return 0
    finally:
        release(lock)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as e:  # noqa: BLE001
        log("ошибка обучения: " + str(e)[:200])
        sys.exit(0)
