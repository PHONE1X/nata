"""Render the shared Voxline SVG using rsvg-convert + Pillow (maintainers only)."""
from io import BytesIO
from pathlib import Path
from subprocess import check_output
from PIL import Image, ImageDraw

root = Path(__file__).resolve().parent
source = root.parents[1] / 'gui-rs/data/io.github.phone1x.Nata.svg'
sizes = [(i, i) for i in (16, 20, 24, 32, 40, 48, 64, 128, 256)]
png = check_output(['rsvg-convert', '-w', '1024', str(source)])
mic = Image.open(BytesIO(png)).convert('RGBA')
mic.resize((128, 128), Image.Resampling.LANCZOS).save(root / 'mic.png')
mic.save(root / 'mic.ico', sizes=sizes)

# Keep the same silhouette and a visually distinct recording state.
stop = Image.new('RGBA', mic.size, '#FF837A')
stop.putalpha(mic.getchannel('A'))
ImageDraw.Draw(stop).rounded_rectangle((272, 272, 752, 752), 76, '#10212E')
stop.save(root / 'stop.ico', sizes=sizes)
