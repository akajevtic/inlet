import struct
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageDraw

SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
FINE = 1024
TOP = (134, 108, 255)
BOTTOM = (30, 186, 196)
TARGET = Path(__file__).parent.parent / "assets" / "inlet.ico"


def mask(draw_shape):
    image = Image.new("L", (FINE, FINE), 0)
    draw_shape(ImageDraw.Draw(image))
    return image


def draw():
    ramp = Image.linear_gradient("L").resize((FINE * 2, FINE * 2)).rotate(35)
    ramp = ramp.crop((FINE // 2, FINE // 2, FINE * 3 // 2, FINE * 3 // 2))
    face = Image.composite(
        Image.new("RGB", ramp.size, BOTTOM), Image.new("RGB", ramp.size, TOP), ramp
    )
    notch = mask(lambda d: d.rounded_rectangle((232, -200, 792, 470), 190, 255))
    face.paste((12, 11, 20), mask=notch)
    face.paste((255, 255, 255), mask=mask(lambda d: d.ellipse((580, 190, 700, 310), 255)))
    icon = Image.new("RGBA", ramp.size)
    icon.paste(face, mask=mask(lambda d: d.rounded_rectangle((0, 0, 1023, 1023), 240, 255)))
    return icon


def bitmap(image):
    side = image.width
    header = struct.pack("<IiiHHIIiiII", 40, side, side * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    rows = image.transpose(Image.Transpose.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA")
    return header + rows + bytes((side + 31) // 32 * 4 * side)


def png(image):
    data = BytesIO()
    image.save(data, "PNG", optimize=True)
    return data.getvalue()


def main():
    icon = draw()
    images = [icon.resize((side, side), Image.Resampling.BOX) for side in SIZES]
    parts = [png(image) if image.width > 64 else bitmap(image) for image in images]
    file = struct.pack("<HHH", 0, 1, len(parts))
    at = 6 + 16 * len(parts)
    for side, part in zip(SIZES, parts):
        file += struct.pack("<BBBBHHII", side % 256, side % 256, 0, 0, 1, 32, len(part), at)
        at += len(part)
    TARGET.write_bytes(file + b"".join(parts))


main()
