"""Generates the app icon and Store tile assets: a magnifier with a lightning bolt."""
from pathlib import Path
from PIL import Image, ImageDraw

root = Path(__file__).resolve().parent
S = 1024

def mark(plate=True):
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    if plate:
        grad = Image.new("RGBA", (S, S))
        g = ImageDraw.Draw(grad)
        for y in range(S):
            t = y / S
            g.line([(0, y), (S, y)], fill=(int(86 - 40 * t), int(138 - 80 * t), int(255 - 60 * t), 255))
        mask = Image.new("L", (S, S), 0)
        ImageDraw.Draw(mask).rounded_rectangle([40, 40, S - 40, S - 40], radius=220, fill=255)
        img.paste(grad, (0, 0), mask)
    d = ImageDraw.Draw(img)
    white = (255, 255, 255, 255)
    d.ellipse([190, 190, 700, 700], outline=white, width=74)
    d.line([(640, 640), (822, 822)], fill=white, width=96)
    d.ellipse([774, 774, 870, 870], fill=white)
    d.polygon([(488, 268), (345, 480), (438, 480), (398, 630), (552, 405), (452, 405)], fill=(255, 214, 74, 255))
    return img

def fit(w, h, scale):
    canvas = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    side = int(min(w, h) * scale)
    icon = mark().resize((side, side), Image.LANCZOS)
    canvas.paste(icon, ((w - side) // 2, (h - side) // 2), icon)
    return canvas

assets = root / "Assets"
assets.mkdir(exist_ok=True)
mark().save(root.parent / "assets" / "blinkseek.ico", sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
mark().resize((512, 512), Image.LANCZOS).save(root.parent / "assets" / "logo.png")
for name, w, h, scale in [
    ("StoreLogo", 50, 50, 1.0), ("Square44x44Logo", 44, 44, 1.0), ("Square71x71Logo", 71, 71, 0.8),
    ("Square150x150Logo", 150, 150, 0.7), ("Square310x310Logo", 310, 310, 0.7), ("Wide310x150Logo", 310, 150, 0.7),
]:
    for factor, suffix in [(1, ".scale-100"), (2, ".scale-200")]:
        fit(w * factor, h * factor, scale).save(assets / f"{name}{suffix}.png")
for n in (16, 24, 32, 48, 256):
    for suffix in ("", "_altform-unplated"):
        fit(n, n, 1.0).save(assets / f"Square44x44Logo.targetsize-{n}{suffix}.png")
# Store listing art
fit(300, 300, 1.0).save(root / "store-icon-300.png")
print("assets written")
