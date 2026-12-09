#!/usr/bin/env python3
"""生成合成测试字体；重新生成时需安装 fonttools，不读取或复制系统字体。"""

from pathlib import Path
from string import ascii_letters, digits, punctuation

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen


root = Path(__file__).resolve().parent.parent
flowchart = (root / "fixtures/mermaid/reported-complex-flowchart.md").read_text(encoding="utf-8")
characters = sorted(set(ascii_letters + digits + punctuation + "创建订单校验库存")
                    | {character for character in flowchart if not character.isascii()})
character_map = {ord(character): f"uni{ord(character):04X}" for character in characters}
character_map[32] = "space"
glyph_order = [".notdef", "space", *[character_map[ord(character)] for character in characters]]
builder = FontBuilder(1000, isTTF=True)
builder.setupGlyphOrder(glyph_order)
builder.setupCharacterMap(character_map)

# 矩形字形只用于边界测试；半宽拉丁字与全宽 CJK 使用不同的字距。
advances = {name: 600 if codepoint < 128 else 1000 for codepoint, name in character_map.items()}
advances.update({".notdef": 600, "space": 300})
glyphs = {}
for name in glyph_order:
    pen = TTGlyphPen(None)
    if name not in [".notdef", "space"]:
        right = advances[name] - 60
        pen.moveTo((60, 0))
        pen.lineTo((right, 0))
        pen.lineTo((right, 700))
        pen.lineTo((60, 700))
        pen.closePath()
    glyphs[name] = pen.glyph()

builder.setupGlyf(glyphs)
builder.setupHorizontalMetrics({name: (advances[name], 0) for name in glyph_order})
builder.setupHorizontalHeader(ascent=800, descent=-200)
builder.setupNameTable({
    "familyName": "Velora Mermaid Test",
    "styleName": "Regular",
    "uniqueFontIdentifier": "VeloraMermaidTest-Regular-1",
    "fullName": "Velora Mermaid Test Regular",
    "psName": "VeloraMermaidTest-Regular",
    "version": "Version 1.000",
    "copyright": "Synthetic test glyphs, licensed under Apache-2.0.",
})
builder.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
builder.setupPost()
builder.setupMaxp()
builder.setupHead(created=2082844800, modified=2082844800)
builder.font.recalcTimestamp = False
destination = root / "fixtures/fonts/mermaid-cjk-test.ttf"
destination.parent.mkdir(parents=True, exist_ok=True)
builder.save(destination)
