#!/usr/bin/env python3
"""Локальная чистка расшифровки по правилам (без сети и LLM).

Читает текст из stdin, печатает исправленный. Встроенно: убирает слова-паразиты,
повторы соседних слов, лишние пробелы, нормализует пробелы у знаков препинания,
делает заглавной букву в начале предложения.

Пользовательские правила: ~/.config/whisper-dictate/polish-rules.tsv
Строки вида:  что_заменить<TAB>на_что   (пустые строки и # игнорируются)
Если шаблон обёрнут в /.../, это регулярное выражение (re.sub).
"""
import os
import re
import sys

RULES_FILE = os.path.expanduser(
    os.environ.get("POLISH_RULES_FILE", "~/.config/whisper-dictate/polish-rules.tsv")
)
AUTO_RULES_FILE = os.path.expanduser(
    os.environ.get("POLISH_RULES_AUTO_FILE", "~/.config/whisper-dictate/polish-rules-auto.tsv")
)

FILLERS = r"(?:ну|вот|короче|как бы|типа|значит|ээ+|эм+|мм+|а-а+|аа+)"


def clean(text: str) -> str:
    s = text.strip()
    if not s:
        return s
    # При наличии технического литерала важнее не испортить команду, адрес,
    # имя файла, время и дробь. Такие строки, включая регистр, пропускаем целиком.
    if re.search(r"https?://|www\.|\x60|(?:^|\s)(?:~/|\./|/[\w.-]|[A-Za-z]:\\|--?[A-Za-z])|(?<=\d)[,:](?=\d)|\S+@\S+\.\S+", s, re.I):
        return s
    # Убрать слова-паразиты как отдельные слова, вместе с запятой после них.
    s = re.sub(rf"(?i)(?<!\w){FILLERS}(?!\w)(?:\s*,)?\s*", " ", s)
    # Убрать повтор подряд идущего слова (я я, это это).
    s = re.sub(r"(?i)\b([а-яёa-z]+)(\s+\1\b)+", r"\1", s)
    # Пользовательские замены + автоматические правила от Gemini.
    for rules_path in (RULES_FILE, AUTO_RULES_FILE):
        if not os.path.isfile(rules_path):
            continue
        try:
            with open(rules_path, encoding="utf-8") as f:
                for line in f:
                    line = line.rstrip("\n")
                    if not line.strip() or line.lstrip().startswith("#") or "\t" not in line:
                        continue
                    pat, rep = line.split("\t", 1)
                    if len(pat) >= 2 and pat.startswith("/") and pat.endswith("/"):
                        try:
                            s = re.sub(pat[1:-1], rep, s)
                        except re.error:
                            pass
                    elif pat:
                        s = s.replace(pat, rep)
        except OSError:
            pass
    # Пробелы: убрать перед ,.!?;:… и добавить после, если нет.
    s = re.sub(r"\s+([,.;:!?…])", r"\1", s)
    s = re.sub(r"([,;:!?])(?=[^\s.,;:!?)\]}»\"'])", r"\1 ", s)
    s = re.sub(r"\.(?=[А-ЯA-Z])", ". ", s)
    s = re.sub(r"[ \t]{2,}", " ", s).strip()
    # Заглавная буква в начале текста и после .!?… + пробел.
    def cap(m):
        return m.group(0).upper()
    s = re.sub(r"^[а-яёa-z]", cap, s)
    s = re.sub(r"([.!?…]\s+)([а-яёa-z])", lambda m: m.group(1) + m.group(2).upper(), s)
    return s


def main():
    data = sys.stdin.read()
    out = clean(data)
    if out:
        sys.stdout.write(out)


if __name__ == "__main__":
    main()
