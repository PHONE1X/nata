"""Без экрана, ключей, HTTP, аудио и systemd. python3 tests/audit_regressions.py -v"""
import importlib.util
import json
import hashlib
import gzip
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch, call
from contextlib import ExitStack
ROOT = Path(__file__).resolve().parents[1]
def module(name):
    sp = importlib.util.spec_from_file_location(name, ROOT / "lib" / (name+".py"))
    mod = importlib.util.module_from_spec(sp); sp.loader.exec_module(mod); return mod
learn = module("polish-learn"); inst = module("tinyasr_install")

class Regressions(unittest.TestCase):
    def test_verified_model_and_same_size_wrong_contents(self):
        blob=b"test model"; gz=gzip.compress(blob); digest=hashlib.sha256(blob).hexdigest()
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp); models=root/"models"; models.mkdir(); p=models/"fixture"
            p.write_bytes(b"x"*len(blob))
            with patch.object(inst.urllib.request,"urlopen",side_effect=lambda *a,**k:io.BytesIO(gz)):
                inst.download_one(root,"fixture",len(blob),digest)
            self.assertEqual(p.read_bytes(),blob)
            with patch.object(inst.urllib.request,"urlopen") as net:
                inst.download_one(root,"fixture",len(blob),digest); net.assert_not_called()
    def test_failed_mirror_keeps_existing_model(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp); (root/"models").mkdir(); p=root/"models"/"fixture"; p.write_bytes(b"old")
            with patch.object(inst.urllib.request,"urlopen",side_effect=lambda *a,**k:io.BytesIO(gzip.compress(b"wrong"))):
                with self.assertRaises(RuntimeError): inst.download_one(root,"fixture",5,"0"*64)
            self.assertEqual(p.read_bytes(),b"old")
    def test_rules_keep_technical_literals(self):
        rules=module("polish-rules")
        for sample in ["https://example.org/a", "к 09:30, значение 3,14", "git log --oneline", "путь ~/Data", "info@example.org"]:
            with self.subTest(sample=sample): self.assertEqual(rules.clean(sample),sample)
    def test_uninstall_preserves_data_and_never_touches_missing_unit(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(inst, "unit_path",return_value=Path(tmp)/"absent"), patch.object(inst,"run_quiet") as system:
            path=Path(tmp); own=path/"notes.txt"; own.write_text("test data")
            inst.cmd_uninstall(path)
            self.assertEqual(own.read_text(),"test data"); system.assert_not_called()
    def test_refuse_unrelated_unit(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(inst,"run_quiet") as system:
            unit=Path(tmp)/"unit"; unit.write_text("another service")
            with patch.object(inst,"unit_path",return_value=unit), self.assertRaises(RuntimeError):
                inst.cmd_uninstall(Path(tmp)/"data")
            self.assertEqual(unit.read_text(),"another service"); system.assert_not_called()
    def test_uninstall_cleans_only_matched_unit(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(inst,"run_quiet") as system, patch.object(inst.shutil,"which",return_value="systemctl"):
            unit=Path(tmp)/"unit"; data=Path(tmp)/"models"; data.mkdir()
            unit.write_text(inst.unit_text(data,19002)); keep=data/"note"; keep.write_text("ok")
            with patch.object(inst,"unit_path",return_value=unit): inst.cmd_uninstall(data)
            self.assertEqual(keep.read_text(),"ok"); self.assertFalse(unit.exists())
            self.assertEqual(system.call_args_list,[call(["systemctl","--user","disable","--now",inst.UNIT_NAME],timeout=60),call(["systemctl","--user","daemon-reload"],timeout=60)])
    def test_exclusive_crash_safe_lock(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(learn,"LOCK",tmp+"/lock"):
            a=learn.acquire(); self.assertIsNotNone(a)
            self.assertIsNone(learn.acquire()); learn.release(a)
            b=learn.acquire(); self.assertIsNotNone(b); learn.release(b)
    def test_backlog_accounted_in_batches_without_gemini(self):
        with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
            for k in ("PAIRS","STATE","AUTO_RULES","USER_RULES","CONF","LOG","LOCK"):
                stack.enter_context(patch.object(learn,k,str(Path(tmp)/k)))
            stack.enter_context(patch.object(learn,"AUTO_SWITCH",False))
            stack.enter_context(patch.object(learn,"EVERY",1))
            stack.enter_context(patch.object(learn.sys,"argv",["polish-learn.py"]))
            rows=[{"raw":f"test {i}","polished":f"Test {i}"} for i in range(25)]
            Path(learn.PAIRS).write_text("\n".join(map(json.dumps,rows)))
            api=stack.enter_context(patch.object(learn,"ask_gemini",return_value=("",None)))
            self.assertEqual(learn.main(),0); self.assertEqual(json.loads(Path(learn.STATE).read_text())["processed"],20)
            self.assertEqual(learn.main(),0); self.assertEqual(json.loads(Path(learn.STATE).read_text())["processed"],25)
            sent=[p[0] for c in api.call_args_list for p in c.args[0]]
            self.assertEqual(sent,[r['raw'] for r in rows])
if __name__=="__main__": unittest.main()
