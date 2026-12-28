#!/usr/bin/env python3
"""RUPunct Small: локальное восстановление пунктуации и регистра (русский).

Читает текст из stdin, печатает исправленный. Модель: RUPunct/RUPunct_small,
INT8 ONNX (MIT), рантайм onnxruntime + tokenizers в отдельном venv, который
ставит lib/rupunct_install.py. Без сети. Слова-паразиты НЕ удаляет — это
только пунктуация и регистр (как отдельный «облагораживатель» small).
"""
import json
import os
import re
import sys

DATA = os.path.expanduser(
    os.environ.get("RUPUNCT_DIR", "~/.local/share/whisper-dictate/rupunct")
)


def load():
    import numpy as np
    import onnxruntime as ort
    from tokenizers import Tokenizer

    tok = Tokenizer.from_file(os.path.join(DATA, "tokenizer.json"))
    cfg = json.load(open(os.path.join(DATA, "config.json"), encoding="utf-8"))
    labels = [cfg["id2label"][str(i)] for i in range(len(cfg["id2label"]))]
    so = ort.SessionOptions()
    so.intra_op_num_threads = 2
    so.inter_op_num_threads = 1
    sess = ort.InferenceSession(
        os.path.join(DATA, "rupunct_small_int8.onnx"),
        sess_options=so,
        providers=["CPUExecutionProvider"],
    )
    return np, tok, labels, sess


NP = TOK = LABELS = SESS = None


def cap(t):
    if not t:
        return t
    return t[:1].upper() + t[1:].lower()


def process_token(token, label):
    if label.startswith("UPPER_TOTAL_"):
        cased, cls = token.upper(), label[len("UPPER_TOTAL_"):]
    elif label.startswith("UPPER_"):
        cased, cls = cap(token), label[len("UPPER_"):]
    elif label.startswith("LOWER_"):
        cased, cls = token, label[len("LOWER_"):]
    else:
        return token
    is_upper = not label.startswith("LOWER_")
    suffix = {
        "O": "", "PERIOD": ".", "COMMA": ",", "QUESTION": "?",
        "VOSKL": "!", "DVOETOCHIE": ":", "PERIODCOMMA": ";",
        "DEFIS": "-", "MNOGOTOCHIE": "...", "QUESTIONVOSKL": "?!",
        "TIRE": (" —" if is_upper else "—"),
    }.get(cls, "")
    return cased + suffix


def restore_chunk(text):
    """Restore punctuation/case for a short plain-text chunk."""
    NP, TOK, LABELS, SESS = globals()["NP"], globals()["TOK"], globals()["LABELS"], globals()["SESS"]
    parts, words = [], []
    pos = 0
    for m in re.finditer(r"\S+", text):
        parts.append(text[pos:m.start()])
        raw = m.group(0)
        w = re.sub(r"[^\w-]", "", raw, flags=re.UNICODE).strip("-").lower()
        words.append((raw, w))
        parts.append(raw)
        pos = m.end()
    parts.append(text[pos:])
    if not any(w for _, w in words):
        return text
    joined = " ".join(w for _, w in words)
    enc = TOK.encode(joined)
    ids = NP.array([enc.ids], dtype=NP.int64)
    feeds = {
        "input_ids": ids,
        "attention_mask": NP.ones_like(ids),
        "token_type_ids": NP.zeros_like(ids),
    }
    out = SESS.run(None, feeds)[0][0]
    word_ids = enc.word_ids
    preds = {}
    for ti, wid in enumerate(word_ids):
        if wid is not None and wid not in preds:
            preds[wid] = int(NP.argmax(out[ti]))
    result, idx = [], 0
    for i, p in enumerate(parts):
        if i % 2 == 0:
            result.append(p)
        else:
            raw, w = words[idx]
            if w:
                result.append(process_token(w, LABELS[preds.get(idx, 31)]))
            else:
                result.append(raw)
            idx += 1
    return "".join(result)


def restore(text):
    out = []
    for line in text.splitlines():
        ws = line.split()
        if not ws:
            continue
        # Окна по 280 слов: модель обучена на 2048 позициях, длинный текст
        # обрабатываем частями, сохраняя порядок слов.
        pos = 0
        chunks = []
        while pos < len(ws):
            chunks.append(" ".join(ws[pos:pos + 280]))
            pos += 280
        out.append(" ".join(restore_chunk(c) for c in chunks).strip())
    if not out:
        return text
    # сохранить переносы строк, если они были в исходнике
    sep = "\n" if "\n" in text else " "
    return sep.join(out) if len(out) > 1 else (out[0] + ("\n" if text.endswith("\n") else ""))


def main():
    global NP, TOK, LABELS, SESS
    text = sys.stdin.read().strip()
    if not text:
        return
    try:
        NP, TOK, LABELS, SESS = load()
        print(restore(text), end="")
    except Exception as e:  # noqa: BLE001
        print(f"RUPunct Small: {type(e).__name__}: {str(e)[:200]}", file=sys.stderr)
        sys.exit(2)


if __name__ == "__main__":
    main()
