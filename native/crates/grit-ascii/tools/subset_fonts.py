#!/usr/bin/env python3
"""Regenerates assets/*.ttf|otf. Development only.

    pip install fonttools
    python3 tools/subset_fonts.py

DejaVu Sans Mono is copied unmodified. GNU Unifont is cut down to the ranges
ASCII art reaches for plus every character in index.html's CHARSETS.
"""
import os, re, shutil
from fontTools import subset

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, '..', 'assets')
INDEX = os.path.join(HERE, '..', '..', '..', '..', 'index.html')
UNI = '/usr/share/fonts/opentype/unifont/'

html = open(INDEX, encoding='utf-8').read()
block = html[html.index('const CHARSETS'):html.index('/* ---------- font catalogue')]
used = {ord(c) for c in ''.join(re.findall(r's:"((?:[^"\\]|\\.)*)"', block))}

RANGES = [(0x20, 0x7E), (0xA0, 0x24F), (0x2B0, 0x2FF), (0x370, 0x4FF), (0x1680, 0x16FF),
          (0x2000, 0x2BFF), (0x2D30, 0x2D7F), (0x3000, 0x30FF), (0xFF00, 0xFFEF),
          (0x1D300, 0x1D37F), (0x1F030, 0x1F0FF)]
want = used | {c for a, b in RANGES for c in range(a, b + 1)}

shutil.copy('/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf', OUT)
for src, dst in (('unifont.otf', 'unifont-subset.otf'), ('unifont_upper.otf', 'unifont-upper-subset.otf')):
    opts = subset.Options(layout_features=[], name_IDs=['*'], notdef_outline=True, hinting=False,
                          desubroutinize=True)
    font = subset.load_font(UNI + src, opts)
    s = subset.Subsetter(opts)
    s.populate(unicodes=want)
    s.subset(font)
    subset.save_font(font, os.path.join(OUT, dst), opts)
    print(dst, os.path.getsize(os.path.join(OUT, dst)))
