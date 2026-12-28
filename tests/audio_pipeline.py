"""Offline regression: real fish functions, fake sources, synthetic mono WAV."""
import email
import email.policy
import math
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
import os
import shutil
import struct
import subprocess as sp
import tempfile
import time
import unittest
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FISH = shutil.which("fish")
ENGINE = (ROOT / "bin/whisper-dictate").read_text()


def fun(name):
    start = ENGINE.index("function " + name + "\n") if "function " + name + "\n" in ENGINE else ENGINE.index("function " + name + " ")
    return ENGINE[start:ENGINE.index("\nend\n", start) + 5]


def wav(p, samples):
    with wave.open(str(p), "wb") as w:
        w.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
        w.writeframes(samples)


class Audio(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.t = Path(self.dir.name)
        self.env = dict(os.environ, HOME=str(self.t), XDG_CONFIG_HOME=str(self.t),
                        PATH=str(self.t) + ":" + os.environ["PATH"], LC_ALL="C")
        self.env.pop("DISPLAY", None)
        self.env.pop("WAYLAND_DISPLAY", None)
        self.stub("pactl", 'if [ "$1" = list ]; then printf "0\\talsa_input.fifine\\n1\\teasyeffects_source\\n"; else echo alsa_input.fifine; fi')

    def stub(self, name, body):
        f = self.t / name
        f.write_text("#!/bin/sh\n" + body + "\n")
        f.chmod(0o755)
        return f

    def fish(self, names, body, env=None):
        p = sp.run([FISH, "--no-config", "-c", "\n".join(map(fun, names.split())) + "\n" + body],
                   cwd=self.t, env=env or self.env, text=True, capture_output=True, timeout=15)
        self.assertEqual(p.returncode, 0, p.stderr)
        return p.stdout.splitlines()

    def test_sources(self):
        for target, result in [
            ("alsa_input.fifine", ["alsa_input.fifine"]), ("easyeffects_source", ["easyeffects_source", "alsa_input.fifine"]),
            ("default", ["default"]), ("missing", ["default"]), ("alsa_input.fi", ["default"])]:
            self.assertEqual(self.fish("dictate_sources dictate_raw_source dictate_tracks",
                            "set RECORD_FALLBACK_TARGET auto; dictate_tracks " + target), result)
        self.assertEqual(self.fish("dictate_sources dictate_raw_source dictate_tracks",
                        "set RECORD_FALLBACK_TARGET off; dictate_tracks easyeffects_source"), ["easyeffects_source"])
        (self.t/"pactl").unlink()
        env = dict(self.env, PATH=str(self.t))
        self.assertEqual(self.fish("dictate_sources dictate_raw_source dictate_tracks",
                   "set RECORD_FALLBACK_TARGET auto; dictate_tracks alsa_input.fifine", env), ["alsa_input.fifine"])
        self.assertEqual(self.fish("dictate_sources dictate_raw_source dictate_tracks",
                   "set RECORD_FALLBACK_TARGET raw; dictate_tracks ee", env), ["ee", "raw"])

    def test_choose(self):
        for a,b,out in [("-80","-79.9","raw"),("-79.9","-20","primary"),("","-50","raw"),
                        ("-90","","primary"),("-91","-81","primary"),("","","primary")]:
            self.assertEqual(self.fish("dictate_pick_track", f"dictate_pick_track '{a}' '{b}'"), [out])

    def test_gain(self):
        for mean,peak,gain in [(-45,-25,"22"),(-60,-40,"30"),(-91,-91,""),(-50,-65,""),
                              (-60,-1,""),(-20,-6,""),(-33.9,-22,""),(-34.1,-5.9,""),(-45,-6,"3")]:
            result = self.fish("dictate_gain", f"set STT_QUIET_MEAN -34; set STT_QUIET_TARGET -3; set STT_QUIET_MAX_GAIN 30; dictate_gain {mean} {peak}; true")
            self.assertEqual(float(result[0]) if result else "", float(gain) if gain else "")

    def test_levels(self):
        p=self.t/"tone.wav"
        wav(p, struct.pack("<h", 3277)*16000)
        cmd=["python3", str(ROOT/"lib/dictate-levels.py"),str(p),"--rms"]
        self.assertEqual(sp.check_output(cmd,text=True).split(),["-20.00","-20.00"])
        for bad in [p.read_bytes()[:-20],b"",b"RIFFinvalid"]:
            p.write_bytes(bad)
            result=sp.run(cmd,capture_output=True)
            self.assertNotEqual(result.returncode,0)
            self.assertFalse(result.stdout)

    def test_long_lossless_split(self):
        # Nonzero at every boundary; 31 s simulates three chunks, not 31 s of wall time.
        p=self.t/"source.wav"; data=(struct.pack("<hh",12000,-12001)*248001)
        wav(p,data)
        d=self.t/"chunks"
        parts=sp.check_output(["python3", str(ROOT/"lib/dictate-split.py"),str(p),str(d),"10"],text=True).splitlines()
        self.assertEqual((d/"complete").read_text().splitlines(),parts)
        self.assertEqual(len(parts),3)
        out=b""
        for f in parts:
            with wave.open(f) as w: out+=w.readframes(w.getnframes())
        self.assertEqual(out,data)

    def test_http_actual_filter_and_tail(self):
        chunks = []
        class Stub(BaseHTTPRequestHandler):
            def log_message(self, *_): pass
            def do_POST(self):
                body = self.rfile.read(int(self.headers['Content-Length']))
                msg = email.message_from_bytes(('Content-Type: '+self.headers['Content-Type']+'\r\n\r\n').encode()+body,policy=email.policy.default)
                chunks.extend(part.get_payload(decode=True) for part in msg.iter_parts() if part.get_filename())
                self.send_response(200); self.end_headers(); self.wfile.write(b'{"text":"ok"}')
        with HTTPServer(('127.0.0.1',0), Stub) as server:
            t=threading.Thread(target=server.serve_forever,daemon=True);t.start()
            try:
                # A continuous -45 dBFS tone; an 8s target splits 17s into 2 pieces.
                samples=b''.join(struct.pack('<h',round(240*math.sin(2*math.pi*400*i/16000))) for i in range(16000))
                wav(self.t/'quiet.wav',samples*17)
                p=sp.run(['bash',str(ROOT/'tests/cloud/run.sh'), str(self.t/'quiet.wav'),'DICTATE_LOCAL_STT=off',
                     'DICTATE_CLOUD_CHUNK_SECONDS=8',f'DICTATE_CLOUD_URL=http://127.0.0.1:{server.server_port}/'],env=self.env,text=True,capture_output=True,timeout=60)
                self.assertEqual(p.returncode,0,p.stderr)
                self.assertIn('quiet audio',p.stdout)
            finally: server.shutdown();t.join()
        self.assertEqual(len(chunks),2)
        decoded=[]
        for chunk in chunks:
            self.assertTrue(chunk.startswith(b'fLaC'))
            data=sp.check_output(['ffmpeg','-nostdin','-v','error','-i','pipe:0','-f','s16le','pipe:1'],input=chunk)
            decoded.append(data)
        self.assertEqual(sum(map(len,decoded)), (17*16000+12800)*2)
        self.assertTrue(decoded[-1].endswith(b'\0'*20000))
        self.assertFalse(decoded[0].endswith(b'\0'*20000))
        self.assertGreater(max(x[0] for x in struct.iter_unpack('<h',decoded[0])), 240)

    def test_whisper_actual_filter(self):
        self.stub("fake-whisper", 'while [ "$1" != -f ]; do shift; done; cp "$2" actual.wav')
        wav(self.t/'in.wav',struct.pack('<h',2000)*16000)
        pre='set WHISPER_BIN fake-whisper; set MODEL m; set VAD_MODEL v; function dictate_prompt; echo txt; end; function dictate_log; end; '
        self.fish("dictate_whisper_once",pre+'set WHISPER_FILTER "volume=0,apad=pad_dur=0.6"; dictate_whisper_once in.wav out')
        with wave.open(str(self.t/'actual.wav')) as w:
            self.assertEqual(w.getnframes(),25600)
            self.assertEqual(set(w.readframes(25600)),{0})
        self.assertFalse((self.t/'out-norm.wav').exists())
        self.fish("dictate_whisper_once",pre+'set WHISPER_FILTER "bad_filter"; dictate_whisper_once in.wav out')
        self.assertEqual((self.t/'actual.wav').read_bytes(),(self.t/'in.wav').read_bytes())

    def test_pid_guard(self):
        # A pid referring to sleep must not be signalled, even if stored in the lock.
        lock=self.t/"recording.lock"; lock.mkdir()
        with sp.Popen(["sleep","2"]) as harmless:
            try:
                (lock/"pw.pid").write_text(str(harmless.pid))
                (lock/"wav").write_text("2")
                self.fish("dictate_capture_alive dictate_kill_lock",'set LOCKDIR recording.lock; dictate_kill_lock')
                self.assertIsNone(harmless.poll())
            finally: harmless.terminate()
        self.assertFalse(lock.exists())

    def test_stop_real_capture_stubs(self):
        # Only the two synthetic capture processes below are started or signalled.
        raw=self.t/'rec-000001-raw.wav'; primary=self.t/'rec-000001.wav'
        fake=self.t/'pw-record'
        fake.write_text('#!/usr/bin/env python3\nimport sys,time,signal,pathlib\nsignal.signal(signal.SIGINT, lambda *_:sys.exit(0))\npathlib.Path(sys.argv[-1]+".ready").touch()\ntime.sleep(10)\n')
        fake.chmod(0o755); lock=self.t/"lock";lock.mkdir(); (self.t/'queue').mkdir()
        primary.write_bytes(b'invalid'); wav(raw,struct.pack('<h',4000)*800)
        for key,value in [('wav',primary),('raw_wav',raw),('seq','000001')]: (lock/key).write_text(str(value))
        pids=[sp.Popen([str(fake),str(path)]) for path in (primary,raw)]
        try:
            for proc,key,path in zip(pids,['pw.pid','pw_raw.pid'],[primary,raw]):
                (lock/key).write_text(str(proc.pid))
                for _ in range(100):
                    if Path(str(path)+'.ready').exists():break
                    time.sleep(.01)
                else:self.fail('capture stub not ready')
            names="dictate_capture_alive dictate_kill_lock dictate_stop dictate_pick_track dictate_raw_wav dictate_peak_db"
            self.fish(names, f'set LOCKDIR lock; set QUEUE_DIR queue; set WD_LIBDIR "{ROOT}/lib"; function dictate_log; end; function dictate_sync_state; end; function dictate_run_worker; end; dictate_stop')
            self.assertTrue((self.t/'queue/000001.job').exists())
            with wave.open(str(primary)) as w: self.assertEqual(w.getnframes(),800)
            self.assertFalse(raw.exists())
            for proc in pids:self.assertEqual(proc.wait(timeout=1),0)
        finally:
            for proc in pids:
                if proc.poll() is None:proc.kill()
                proc.wait()

if __name__=="__main__":
    unittest.main()
