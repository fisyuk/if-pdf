"""Имя шрифта подстановки CJK (бриф S1-41, Р9 «Имя»): производная Noto Sans CJK JP под OFL 1.1.

Семейство «PDFE CJK Sans», PostScript `PDFECJKSans-Regular` — nameID 1, 3, 4, 5, 6 во всех
записях (английской и японской). nameID 0 (копирайт), 7 (товарный знак), 13, 14 (лицензия) и
прочие — как в исходнике; nameID 16, 17 в исходнике нет — не добавляются. Основание — OFL FAQ 5.2
(различать производные); Reserved Font Name в лицензии Noto CJK не объявлено.
Средство подготовки, не зависимость продукта: fontTools (MIT) из отдельного venv. Даты `head`
не пересчитываются (recalcTimestamp=False).

Запуск: <venv>/bin/python -I rename.py IN.ttf OUT.ttf
"""
import sys

from fontTools.ttLib import TTFont

FAMILY = "PDFE CJK Sans"
PS = "PDFECJKSans-Regular"
NAMES = {
    1: FAMILY,
    3: "2.004;PDFE;" + PS,
    4: FAMILY,
    5: "Version 2.004; derived from Noto Sans CJK JP (subset)",
    6: PS,
}
KEEP = (0, 7, 13, 14)


def main():
    src, dst = sys.argv[1], sys.argv[2]
    font = TTFont(src, lazy=False, recalcTimestamp=False)
    for tag in list(font.keys()):
        font[tag]
    name = font["name"]
    before = {(r.nameID, r.platformID, r.platEncID, r.langID): r.toUnicode() for r in name.names}
    assert not any(k[0] in (16, 17) for k in before), "nameID 16/17 в исходнике"
    for key in before:
        assert key[1:3] == (3, 1) or key[0] not in NAMES, "запись имени не Windows/Unicode: %r" % (key,)
    done = set()
    for r in name.names:
        if r.nameID in NAMES:
            name.setName(NAMES[r.nameID], r.nameID, r.platformID, r.platEncID, r.langID)
            done.add(r.nameID)
    assert done == set(NAMES), "нет записей %r" % (set(NAMES) - done)
    after = {(r.nameID, r.platformID, r.platEncID, r.langID): r.toUnicode() for r in name.names}
    for key, text in before.items():
        if key[0] in KEEP:
            assert after[key] == text, "nameID %d изменился" % key[0]
    font.save(dst)
    for key in sorted(after):
        if key[0] in NAMES or key[0] in KEEP:
            print("%d\t%s\t%s" % (key[0], hex(key[3]), after[key][:60]))


main()
