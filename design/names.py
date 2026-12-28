"""Draws a logo for each proposed name (run: python design/names.py <folder>)."""
import math, sys
from PIL import Image, ImageDraw, ImageFont
from icons import S, base, over, pill
DARK, WHITE = (10, 16, 34, 255), (255, 255, 255, 255)
def island(d, dot):  # the closed island, the same on every logo
    pill(d, 330, 960, 260, DARK); d.ellipse((1295, 395, 1425, 525), fill=dot)
def waves(d, y, c, amp=46, n=3):
    top = [(x, y + amp * math.sin((x - 96) / (S - 192) * 2 * math.pi * n)) for x in range(96, S - 95, 8)]
    d.polygon(top + [(S, S), (0, S)], fill=c)
def plain(a, b, dot, f):
    im, m = base(a, b)
    def g(d):
        f(d); island(d, dot)
    over(im, m, g); return im
def ripple():  # rings that spread from the island
    def f(d):
        for r, a in ((1330, 60), (980, 110), (630, 190)): d.ellipse((1024 - r, 460 - r, 1024 + r, 460 + r), fill=(255, 255, 255, a // 2), outline=(255, 255, 255, a), width=44)
    return plain((70, 215, 235), (45, 85, 235), (70, 215, 235, 255), f)
def drift():  # a paper boat
    def f(d):
        d.polygon([(1024, 780), (1330, 1300), (718, 1300)], fill=WHITE); d.polygon([(1024, 780), (1330, 1300), (1024, 1300)], fill=(214, 226, 255, 255))
        d.polygon([(430, 1200), (1618, 1200), (1340, 1610), (708, 1610)], fill=WHITE); waves(d, 1560, (60, 40, 170, 255), 44)
    return plain((170, 140, 255), (90, 70, 225), (200, 180, 255, 255), f)
def tide():  # three waves
    def f(d):
        waves(d, 960, (255, 255, 255, 235), 70, 1.5); waves(d, 1230, (120, 235, 215, 255), 70, 2); waves(d, 1500, (8, 92, 120, 255), 60, 1.5)
    return plain((40, 200, 190), (12, 120, 160), (120, 235, 215, 255), f)
def breeze():  # the island's music bars
    def f(d):
        for i, h in enumerate((330, 640, 860, 560, 300)): d.rounded_rectangle((506 + i * 224, 1240 - h / 2, 646 + i * 224, 1240 + h / 2), 70, fill=WHITE)
    return plain((255, 160, 90), (240, 60, 120), (255, 180, 110, 255), f)
def dewdrop():
    def f(d):
        d.ellipse((654, 1010, 1394, 1750), fill=WHITE); d.polygon([(1024, 700), (690, 1220), (1358, 1220)], fill=WHITE)
        d.arc((790, 1130, 1260, 1620), 20, 100, fill=(40, 180, 150, 255), width=80)
    return plain((110, 235, 170), (10, 130, 130), (110, 235, 170, 255), f)
if __name__ == '__main__':
    out = sys.argv[1]; names = [('Ripple', ripple()), ('Drift', drift()), ('Tide', tide()), ('Breeze', breeze()), ('Dewdrop', dewdrop())]
    W = 1180; sheet = Image.new('RGB', (W, 30 + 210 * len(names)), (28, 28, 30)); d = ImageDraw.Draw(sheet)
    big = ImageFont.truetype('C:/Windows/Fonts/seguisb.ttf', 76)
    for n, (name, im) in enumerate(names):
        y = 30 + n * 210; im.resize((512, 512), Image.LANCZOS).save(f'{out}/logo-{name}.png')
        i = im.resize((180, 180), Image.LANCZOS); sheet.paste(i, (30, y), i)
        d.text((245, y + 90), f'{n + 1}. {name}', font=big, fill='white', anchor='lm')
        d.rounded_rectangle((940, y + 40, 1150, y + 140), 16, fill=(243, 243, 243))
        for px, x in ((64, 790), (32, 880), (64, 965), (32, 1065)):
            i = im.resize((px, px), Image.LANCZOS); sheet.paste(i, (x, y + 90 - px // 2), i)
    sheet.save(f'{out}/nazwy.png')
