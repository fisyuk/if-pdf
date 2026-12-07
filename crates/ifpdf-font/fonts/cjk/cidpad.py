"""TTF подстановки CID с пустыми глифами 1…N (решение 3 ревью S1-41, приём «адвоката»):
у gs запасной путь «GID = CID» тогда рисует пусто, настоящие глифы стоят после N.
Средство подготовки, не зависимость продукта: fontTools (MIT) из отдельного venv.

Запуск: <venv>/bin/python -I cidpad.py IN.ttf OUT.ttf N
N — наибольший CID четырёх ROS (30 571 у Adobe-GB1-6). Пустой глиф — без контура,
ширина 0 (ширину CID-шрифта задают /W и /DW). Даты head не пересчитываются.
"""
import sys

from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._g_l_y_f import Glyph


def main():
    src, dst, n = sys.argv[1], sys.argv[2], int(sys.argv[3])
    font = TTFont(src, lazy=False, recalcTimestamp=False)
    order = font.getGlyphOrder()
    if n + len(order) > 65535:
        sys.exit(f"глифов {n + len(order)} > 65535")
    for tag in list(font.keys()):
        font[tag]
    pads = [f"cid{i:05d}" for i in range(1, n + 1)]
    assert not set(pads) & set(order), "имена пустых глифов совпали с именами шрифта (post 2.0?)"
    new = order[:1] + pads + order[1:]
    glyf, hmtx = font["glyf"], font["hmtx"]
    for p in pads:
        glyf.glyphs[p] = Glyph()
        hmtx.metrics[p] = (0, 0)
    glyf.glyphOrder = new
    font.setGlyphOrder(new)
    font["maxp"].numGlyphs = len(new)
    font.save(dst)
    print(f"{src}\t{len(order)}\t->\t{dst}\t{len(new)}")


main()
