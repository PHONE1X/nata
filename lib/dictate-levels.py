#!/usr/bin/env python3
"""Measure finalized Nata WAV (PCM s16 mono 16 kHz) in bounded memory.
Emit peak and optional RMS, in dBFS. A broken or empty input emits no values.
"""
import array
import math
import sys
import wave


def measure(path, with_rms=False):
    with wave.open(str(path), "rb") as wav:
        if (wav.getsampwidth(), wav.getnchannels(), wav.getframerate()) != (2, 1, 16000):
            raise ValueError("not Nata PCM")
        n = left = wav.getnframes()
        if not n:
            raise ValueError("empty")
        peak = energy = 0
        while left:
            buf = wav.readframes(min(left, 65536))
            if not buf or len(buf) % 2:
                raise ValueError("truncated")
            samples = array.array("h")
            samples.frombytes(buf)
            if sys.byteorder != "little":
                samples.byteswap()
            peak = max(peak, max(samples), -min(samples))
            if with_rms:
                energy += sum(map(int.__mul__, samples, samples))
            left -= len(samples)
        # Match the useful measurement range of FFmpeg's s16 volumedetect.
        def db(v):
            return max(-91., 20 * math.log10(max(v, 1e-12) / 32768))
        return [db(peak)] + ([db(math.sqrt(energy / n))] if with_rms else [])


if __name__ == "__main__":
    try:
        for x in measure(sys.argv[1], "--rms" in sys.argv[2:]):
            print(f"{x:.2f}")
    except (OSError, EOFError, ValueError, wave.Error):
        sys.exit(1)
