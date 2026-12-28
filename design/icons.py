"""Draws the icon proposals (run: python design/icons.py <folder>)."""
import sys
from PIL import Image, ImageDraw, ImageFilter
S = 2048
def grad(a, b, diag=True):
    g = Image.new('RGB', (2, 2)); m = tuple((x + y) // 2 for x, y in zip(a, b))
    g.putdata([a, m if diag else a, m if diag else b, b]); return g.resize((S, S), Image.BICUBIC)
def base(a, b):
    im = Image.new('RGBA', (S, S)); mask = Image.new('L', (S, S))
    ImageDraw.Draw(mask).rounded_rectangle((96, 96, S - 96, S - 96), 440, fill=255)
    im.paste(grad(a, b), (0, 0), mask); return im, mask
def over(im, mask, f):
    l = Image.new('RGBA', (S, S)); f(ImageDraw.Draw(l)); l.putalpha(Image.composite(l.getchannel('A'), Image.new('L', (S, S)), mask))
    im.alpha_composite(l)
def pill(d, y, w, h, c): d.rounded_rectangle(((S - w) / 2, y, (S + w) / 2, y + h), h / 2, fill=c)
def lagoon():
    im, m = base((64, 224, 208), (28, 92, 230))
    def f(d):
        d.pieslice((470, 760, 1578, 1868), 180, 360, fill=(255, 226, 150, 255))
        d.rectangle((96, 1314, S, S), fill=(20, 62, 180, 255))
        for y, w in ((1420, 980), (1560, 640), (1700, 320)): pill(d, y, w, 64, (150, 215, 255, 255))
        pill(d, 380, 900, 250, (10, 16, 34, 255)); d.ellipse((1240, 440, 1370, 570), fill=(64, 224, 208, 255))
    over(im, m, f); return im
def beat():
    im, m = base((255, 146, 70), (235, 50, 110))
    def f(d):
        pill(d, 724, 1380, 600, (20, 14, 24, 255))
        d.ellipse((450, 834, 830, 1214), fill=(255, 170, 90, 255)); d.ellipse((590, 974, 690, 1074), fill=(20, 14, 24, 255))
        for i, h in enumerate((170, 330, 230, 380, 200)): d.rounded_rectangle((1010 + i * 120, 1024 - h / 2, 1076 + i * 120, 1024 + h / 2), 33, fill='white')
    over(im, m, f); return im
def drop():
    im, m = base((96, 205, 255), (0, 90, 200))
    def f(d):
        pill(d, 420, 1240, 330, (255, 255, 255, 255)); d.ellipse((1440, 505, 1600, 665), fill=(0, 120, 215, 255))
        d.rounded_rectangle((524, 900, 1000, 1200), 90, fill=(255, 255, 255, 235)); d.rounded_rectangle((524, 990, 1524, 1640), 110, fill=(255, 255, 255, 255))
        d.rounded_rectangle((690, 1400, 1358, 1470), 35, fill=(190, 222, 250, 255)); d.rounded_rectangle((690, 1400, 1110, 1470), 35, fill=(0, 120, 215, 255))
    over(im, m, f); return im
def ring():
    im, m = base((40, 44, 58), (18, 20, 28))
    def f(d):
        d.rounded_rectangle((334, 694, 1714, 1354), 330, outline=(86, 92, 112, 255), width=110)
        d.arc((334, 694, 994, 1354), 90, 270, fill=(120, 235, 190, 255), width=110); d.rectangle((660, 694, 1290, 804), fill=(120, 235, 190, 255))
        d.ellipse((1235, 694, 1345, 804), fill=(120, 235, 190, 255)); d.ellipse((900, 900, 1148, 1148), fill='white')
        d.rounded_rectangle((100, 100, S - 100, S - 100), 436, outline=(120, 128, 150, 255), width=26)
    over(im, m, f); return im
if __name__ == '__main__':
    out = sys.argv[1]; all_ = [('1-laguna', lagoon()), ('2-muzyka', beat()), ('3-pliki', drop()), ('4-pierscien', ring())]
    sheet = Image.new('RGB', (4 * 330 + 30, 520), (28, 28, 30))
    for n, (name, im) in enumerate(all_):
        im.resize((256, 256), Image.LANCZOS).save(f'{out}/ikona-{name}.png'); x = 30 + n * 330
        i = im.resize((256, 256), Image.LANCZOS); sheet.paste(i, (x + 16, 30), i)
        for px, dx in ((64, 30), (32, 130), (20, 200)):
            i = im.resize((px, px), Image.LANCZOS); sheet.paste(i, (x + dx, 330 + (64 - px) // 2), i)
        # a light page too
        ImageDraw.Draw(sheet).rectangle((x + 16, 420, x + 272, 500), fill=(243, 243, 243))
        for px, dx in ((48, 40), (32, 130), (20, 200)):
            i = im.resize((px, px), Image.LANCZOS); sheet.paste(i, (x + dx, 460 - px // 2), i)
    sheet.save(f'{out}/ikony.png')
