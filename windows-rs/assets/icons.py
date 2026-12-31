"""Regenerate the checked-in Windows resources with Pillow. No build dependency."""
from pathlib import Path
from PIL import Image, ImageDraw

root = Path(__file__).parent
for name, color in [('mic', '#62E4D6'), ('stop', '#FF837A')]:
    image = Image.new('RGBA', (512, 512))
    d = ImageDraw.Draw(image)
    ink = '#10212E'
    d.rounded_rectangle((8, 8, 503, 503), 126, color)
    if name == 'mic':
        d.rounded_rectangle((177, 64, 335, 296), 79, ink)
        d.arc((108, 88, 404, 376), 0, 180, ink, 40)
        d.rounded_rectangle((235, 350, 277, 440), 12, ink)
        d.rounded_rectangle((168, 406, 344, 444), 19, ink)
        for x, y in [(215, 30), (256, 60), (297, 38)]:
            d.rounded_rectangle((x-10, 180-y, x+10, 180+y), 10, color)
        image.resize((128,128), Image.Resampling.LANCZOS).save(root / 'mic.png')
    else:
        d.rounded_rectangle((136, 136, 376, 376), 38, ink)
    image.save(root / (name + '.ico'), sizes=[(i,i) for i in [16,20,24,32,40,48,64,128,256]])
