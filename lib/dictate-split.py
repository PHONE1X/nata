#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Режет запись диктовки на куски по ~N секунд, стараясь резать по тишине.

Зачем это вообще нужно. Длинная запись — это один огромный проход whisper по
видеокарте, и именно на нём у нас вешалась очередь вычислений amdgpu
(`ring comp_1.2.0 timeout` -> сброс всей карты -> падение Hyprland). Несколько
коротких проходов вместо одного длинного заметно снижают риск, и — что важнее —
если один кусок всё-таки потерян, остальные уже распознаны и не пропадут.

Почему не просто `ffmpeg -f segment`. Ровная нарезка по времени рубит речь
посередине слова, и на каждой границе whisper теряет или коверкает слово.
Поэтому границу двигаем к ближайшей паузе в речи (silencedetect), и только
если паузы рядом нет — режем по времени как есть.

Вывод: по одному пути до куска в строке, в порядке воспроизведения.
Использование: dictate-split.py <входной.wav> <каталог-для-кусков> <секунд>
"""

import os
import re
import wave
import math
import subprocess
import sys

# Насколько далеко от расчётной границы согласны искать паузу. 30 с — это
# компромисс: достаточно, чтобы почти всегда найти паузу в живой речи, и не
# настолько много, чтобы куски получались сильно разной длины.
SEARCH_WINDOW = 30.0
# Порог тишины. -35 дБ с длительностью 0.35 с ловит естественные паузы между
# фразами и не срабатывает на дыхании и фоновом шуме комнаты.
SILENCE_NOISE = "-35dB"
SILENCE_MIN_DURATION = 0.35


def duration_seconds(path):
    """Длительность записи из размера файла.

    Формат задан в dictate.fish (16 кГц, моно, s16 = 32000 байт/с), поэтому
    арифметика точна и не требует лишнего вызова ffprobe. 44 байта — заголовок.
    """
    return max(0.0, (os.path.getsize(path) - 44) / 32000.0)


def silence_spans(path):
    """Паузы в записи, как список (начало, конец) в секундах.

    Незакрытая пауза (запись кончается тишиной) закрывается концом файла,
    иначе её длительность потерялась бы при подсчёте речи.
    """
    try:
        proc = subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "info", "-i", path,
             "-af", "silencedetect=noise=%s:d=%s" % (SILENCE_NOISE, SILENCE_MIN_DURATION),
             "-f", "null", "-"],
            capture_output=True, text=True, timeout=120,
        )
    except (OSError, subprocess.SubprocessError):
        return []

    spans, open_start = [], None
    for line in proc.stderr.splitlines():
        m = re.search(r"silence_start:\s*([0-9.]+)", line)
        if m:
            open_start = float(m.group(1))
            continue
        m = re.search(r"silence_end:\s*([0-9.]+)", line)
        if m and open_start is not None:
            spans.append((open_start, float(m.group(1))))
            open_start = None
    if open_start is not None:
        spans.append((open_start, duration_seconds(path)))
    return spans


def silence_midpoints(path):
    """Середины пауз в записи, в секундах, по возрастанию."""
    return sorted((a + b) / 2.0 for a, b in silence_spans(path))


def speech_seconds(path):
    """Сколько в записи собственно речи: длительность минус паузы.

    Нужно страховке облачного распознавания в dictate.fish: по этой цифре
    видно, сколько символов должно было прийти, и обрезку видно сразу.
    """
    total = duration_seconds(path)
    silent = sum(b - a for a, b in silence_spans(path))
    return max(0.0, total - silent)


def cut_points(total, chunk, points):
    """Границы реза: идём от начала, каждый раз прыгая примерно на chunk."""
    cuts, pos = [], 0.0
    while total - pos > chunk * 1.5:
        target = pos + chunk
        # Ближайшая пауза к расчётной границе, но строго после текущей позиции,
        # иначе можно получить кусок нулевой длины и уйти в вечный цикл.
        candidates = [p for p in points
                      if abs(p - target) <= SEARCH_WINDOW and p > pos + chunk * 0.5]
        pos = min(candidates, key=lambda p: abs(p - target)) if candidates else target
        cuts.append(pos)
    return cuts


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--speech-seconds":
        print("%.2f" % speech_seconds(sys.argv[2]))
        return 0

    if len(sys.argv) != 4:
        sys.stderr.write("usage: dictate-split.py <in.wav> <outdir> <seconds>\n")
        return 2

    src, outdir, chunk = sys.argv[1], sys.argv[2], float(sys.argv[3])
    if not math.isfinite(chunk) or chunk <= 0:
        print(src)
        return 0
    total = duration_seconds(src)
    os.makedirs(outdir, exist_ok=True)

    # Короткую запись не трогаем совсем: лишний перекодировщик на пути — лишний
    # источник ошибок, а весь смысл нарезки только в длинных записях.
    if total <= chunk * 1.5:
        print(src)
        return 0

    cuts = cut_points(total, chunk, silence_midpoints(src))

    written = []
    try:
        # Exact adjacent PCM frame ranges: ffmpeg stream-copy seeks packet
        # boundaries, which need not coincide with a desired cut.
        with wave.open(src, "rb") as inp:
            rate, frames = inp.getframerate(), inp.getnframes()
            if (rate, inp.getnchannels(), inp.getsampwidth()) != (16000, 1, 2):
                raise ValueError("unexpected PCM format")
            ends = sorted({round(t * rate) for t in cuts if 0 < round(t * rate) < frames}) + [frames]
            for i, end in enumerate(ends):
                dst = os.path.join(outdir, "chunk-%06d.wav" % i)
                with wave.open(dst, "wb") as out:
                    out.setparams(inp.getparams())
                    while inp.tell() < end:
                        buf = inp.readframes(min(65536, end - inp.tell()))
                        if not buf or len(buf) % 2:
                            raise ValueError("truncated source")
                        out.writeframesraw(buf)
                written.append(dst)
        manifest = os.path.join(outdir, "complete")
        with open(manifest + ".tmp", "w", encoding="utf-8") as f:
            f.writelines(path + "\n" for path in written)
        os.replace(manifest + ".tmp", manifest)
    except (OSError, EOFError, ValueError, wave.Error):
        print(src)
        return 0
    for path in written:
        print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
