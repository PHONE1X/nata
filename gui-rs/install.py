#!/usr/bin/env python3
"""User-only deployment; does not launch the binary. Run without sudo."""
from pathlib import Path
import argparse, os, shutil, tempfile, time, hashlib, json
from datetime import datetime
import subprocess

HERE=Path(__file__).resolve().parent
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--binary",type=Path,help="path to compiled whisper-dictate-gui")
parser.add_argument("--rollback",type=Path,help="undo a specific install (printed backup directory)")
args=parser.parse_args()
home=Path.home()
if not home.is_absolute() or os.geteuid()==0:
    raise SystemExit("Install as a normal user with an absolute HOME.")
binp=home/".local/bin/whisper-dictate-gui"
data=Path(os.environ.get("XDG_DATA_HOME") or home/".local/share")
state=Path(os.environ.get("XDG_STATE_HOME") or home/".local/state")
if not data.is_absolute() or not state.is_absolute():
    raise SystemExit("XDG dirs must be absolute")
desktop=data/"applications/io.github.phone1x.Nata.desktop"
icon=data/"icons/hicolor/scalable/apps/io.github.phone1x.Nata.svg"
targets={"bin":binp,"desktop":desktop,"icon":icon}
root=state/"nata-gui-installs"
def digest(p):
    with p.open("rb") as f: return hashlib.file_digest(f,"sha256").hexdigest()
def replace(dst,src,mode):
    dst.parent.mkdir(parents=True,exist_ok=True)
    fd,tmp=tempfile.mkstemp(prefix=".nata-",dir=dst.parent)
    try:
        with os.fdopen(fd,"wb") as w:
            if isinstance(src,bytes): w.write(src)
            else:
                with src.open("rb") as r: shutil.copyfileobj(r,w)
            w.flush();os.fchmod(w.fileno(),mode);os.fsync(w.fileno())
        os.replace(tmp,dst)
    finally:
        if os.path.exists(tmp): os.unlink(tmp)
def restore(dst,old):
    if old.is_file(): replace(dst,old,old.stat().st_mode & 0o777)
    else: dst.unlink(missing_ok=True)
if args.rollback:
    p=args.rollback.resolve()
    if p.parent!=root.resolve(): raise SystemExit("Not a Nata GUI backup for this account")
    records=json.loads((p/"manifest.json").read_text())
    for name,dst in targets.items():
        if dst.is_symlink() or not dst.is_file() or digest(dst)!=records[name]["new"]:
            raise SystemExit("Refusing to overwrite a modified installed file: "+str(dst))
    for name,dst in targets.items(): restore(dst,p/name)
    print("Previous install restored. Settings unchanged.");quit()
target=Path(os.environ.get("CARGO_TARGET_DIR","target"))
if not target.is_absolute():target=HERE/target
binary=(args.binary or target/"release/whisper-dictate-gui").resolve()
if not binary.is_file() or not os.access(binary,os.X_OK):
    raise SystemExit("Run cargo build --release first, or pass --binary PATH")
for dest in targets.values():
    if dest.is_symlink() or (dest.exists() and not dest.is_file()):
        raise SystemExit("Refusing to replace non-regular file: "+str(dest))
# Avoid ambiguous Desktop Entry escaping for unusual home names. Whitespace is OK.
if any(c in str(binp) for c in '"\\$\x60\n\r\t'):
    raise SystemExit("Unusual HOME path: create a manually escaped desktop Exec entry")
# Quotes only when the path actually needs them: some launchers (Spotlight/ii) parse
# Exec naively and treat a quoted absolute command as missing. For simple paths
# like /home/user/.local/bin/whisper-dictate-gui leave it unquoted.
exe_core=str(binp).replace("%","%%")
exe = f'"{exe_core}"' if any(c.isspace() for c in str(binp)) else exe_core
entry=(HERE/"data/io.github.phone1x.Nata.desktop.in").read_text().replace("@NATA_EXEC@",exe).encode()
icon_src=HERE/"data/io.github.phone1x.Nata.svg"
if not icon_src.is_file():
    raise SystemExit("Missing icon: "+str(icon_src))
root.mkdir(mode=0o700,parents=True,exist_ok=True)
p=Path(tempfile.mkdtemp(prefix=datetime.now().strftime("%Y%m%d-%H%M%S-"),dir=root))
for n,dest in targets.items():
    if dest.exists(): shutil.copy2(dest,p/n)
done=[]
try:
    replace(binp,binary,0o755);done.append("bin")
    replace(desktop,entry,0o644);done.append("desktop")
    replace(icon,icon_src,0o644);done.append("icon")
    (p/"manifest.json").write_text(json.dumps({n:{"new":digest(d)} for n,d in targets.items()}))
except Exception:
    for n in reversed(done): restore(targets[n],p/n)
    raise
print("Installed:",binp,"\nDesktop:",desktop,"\nIcon:",icon,"\nBackup:",p)
print("Rollback: python3 install.py --rollback",repr(str(p)))
