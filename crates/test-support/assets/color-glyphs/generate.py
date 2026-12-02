#!/usr/bin/env python3
"""Generate the color-glyph fixtures checked into this directory.

The fixtures are deliberately tiny synthetic fonts: a handful of glyphs whose
colored layers or bitmap strikes use saturated primaries, so pixel probes have
stable expectations. They are generated from scratch here and dedicated to the
public domain (CC0-1.0); no third-party font or artwork is involved.

Requires fontTools (tested with 4.69.1):

    python generate.py

Outputs, next to this script:

    ColorEmoji-Colr.ttf          COLR/CPAL v0 color layers
    ColorEmoji-Cbdt.ttf          CBDT/CBLC PNG strike
    ColorEmoji-Unsupported.ttf   CBDT raw BGRA strike plus a monochrome outline
    ColorEmoji-Mono.ttf          monochrome outline twin without color tables
"""

from __future__ import annotations

import struct
import zlib
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables import C_B_D_T_, E_B_D_T_, E_B_L_C_
from fontTools.ttLib.tables.BitmapGlyphMetrics import SmallGlyphMetrics
from fontTools.ttLib.tables.C_O_L_R_ import LayerRecord
from fontTools.ttLib.tables.C_P_A_L_ import Color
from fontTools.ttLib.tables.E_B_L_C_ import SbitLineMetrics, Strike

HERE = Path(__file__).resolve().parent
FAMILY_PREFIX = "ZenUI Color"
UPEM = 1000
EMOJI = "\U0001F600"  # 😀
UNSUPPORTED = "\U0001F602"  # 😂

# Glyph order shared by every fixture so glyph ids stay comparable.
GLYPHS = [
    ".notdef",
    "space",
    "A",
    "emoji",
    "fallback",
    "layer_left",
    "layer_right",
    "layer_mid",
]


def rect(x0: float, y0: float, x1: float, y1: float):
    pen = TTGlyphPen(None)
    pen.moveTo((x0, y0))
    pen.lineTo((x1, y0))
    pen.lineTo((x1, y1))
    pen.lineTo((x0, y1))
    pen.closePath()
    return pen.glyph()


def empty():
    return TTGlyphPen(None).glyph()


def base_font(family: str) -> FontBuilder:
    builder = FontBuilder(UPEM, isTTF=True)
    builder.setupGlyphOrder(GLYPHS)
    builder.setupCharacterMap(
        {
            0x20: "space",
            0x41: "A",
            ord(EMOJI): "emoji",
            ord(UNSUPPORTED): "fallback",
        }
    )
    builder.setupGlyf(
        {
            ".notdef": rect(50, -100, 450, 700),
            "space": empty(),
            "A": rect(0, 0, 600, 700),
            # Color fixtures replace this empty outline with a COLR graph or a
            # bitmap strike; the monochrome twin gives it a full-box outline.
            "emoji": empty(),
            "fallback": rect(0, -200, 1000, 800),
            "layer_left": rect(0, -200, 500, 800),
            "layer_right": rect(500, -200, 1000, 800),
            "layer_mid": rect(400, -200, 600, 800),
        }
    )
    # The left side bearing must match each glyph's xMin; rasterizers shift
    # outlines by the difference, so a wrong bearing moves the color layers.
    builder.setupHorizontalMetrics(
        {
            ".notdef": (500, 50),
            "space": (250, 0),
            "A": (600, 0),
            "emoji": (1000, 0),
            "fallback": (1000, 0),
            "layer_left": (1000, 0),
            "layer_right": (1000, 500),
            "layer_mid": (1000, 400),
        }
    )
    builder.setupHorizontalHeader(ascent=800, descent=-200)
    builder.setupNameTable(
        {
            "familyName": family,
            "styleName": "Regular",
            "uniqueFontIdentifier": f"{family.replace(' ', '')}-Regular",
            "fullName": f"{family} Regular",
            "version": "Version 1.000",
            "psName": f"{family.replace(' ', '')}-Regular",
        }
    )
    builder.setupOS2(
        version=4,
        usWeightClass=400,
        usWidthClass=5,
        sTypoAscender=800,
        sTypoDescender=-200,
        sTypoLineGap=0,
        usWinAscent=800,
        usWinDescent=200,
        sxHeight=500,
        sCapHeight=700,
        achVendID="ZNUI",
        fsSelection=0x40,
        fsType=0,
    )
    builder.setupPost(keepGlyphNames=True)
    builder.setupMaxp()
    return builder


def add_colr(builder: FontBuilder) -> None:
    colr = newTable("COLR")
    colr.version = 0
    colr.ColorLayers = {
        "emoji": [
            LayerRecord("layer_left", 0),
            LayerRecord("layer_right", 1),
            LayerRecord("layer_mid", 2),
        ],
    }
    builder.font["COLR"] = colr

    cpal = newTable("CPAL")
    cpal.version = 0
    cpal.numPaletteEntries = 3
    # fontTools' Color is a namedtuple ordered (blue, green, red, alpha); use
    # keywords so the fixture's left layer is red and the right layer green.
    # The third entry is translucent blue and straddles both halves.
    cpal.palettes = [
        [
            Color(red=255, green=0, blue=0, alpha=255),
            Color(red=0, green=255, blue=0, alpha=255),
            Color(red=0, green=0, blue=255, alpha=128),
        ]
    ]
    cpal.paletteTypes = [0]
    cpal.paletteLabels = [0xFFFF]
    cpal.paletteEntryLabels = [0xFFFF, 0xFFFF, 0xFFFF]
    builder.font["CPAL"] = cpal


def png_rgba(width: int, height: int, pixel) -> bytes:
    """Encode an RGBA8 PNG; `pixel(x, y)` returns four bytes."""

    def chunk(tag: bytes, payload: bytes) -> bytes:
        body = tag + payload
        return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body))

    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter: none
        for x in range(width):
            raw.extend(pixel(x, y))
    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def strike_png() -> bytes:
    """Red left half, green right half, opaque yellow center square."""

    def pixel(x: int, y: int):
        if 12 <= x < 20 and 12 <= y < 20:
            return bytes((255, 255, 0, 255))
        return bytes((255, 0, 0, 255)) if x < 16 else bytes((0, 255, 0, 255))

    return png_rgba(32, 32, pixel)


def raw_bgra() -> bytes:
    """32 bpp BGRA strike data in the order skrifa reports as Bgra."""

    data = bytearray()
    for _y in range(32):
        for x in range(32):
            if x < 16:
                data.extend((0, 0, 255, 255))  # B, G, R, A -> red
            else:
                data.extend((0, 255, 0, 255))  # -> green
    return bytes(data)


def small_metrics() -> SmallGlyphMetrics:
    metrics = SmallGlyphMetrics()
    metrics.height = 32
    metrics.width = 32
    metrics.BearingX = 0
    metrics.BearingY = 32
    metrics.Advance = 32
    return metrics


def line_metrics() -> SbitLineMetrics:
    metrics = SbitLineMetrics()
    metrics.ascender = 32
    metrics.descender = -2
    metrics.widthMax = 32
    metrics.caretSlopeNumerator = 0
    metrics.caretSlopeDenominator = 1
    metrics.caretOffset = 0
    metrics.minOriginSB = 0
    metrics.minAdvanceSB = 0
    metrics.maxBeforeBL = 0
    metrics.minAfterBL = 0
    metrics.pad1 = 0
    metrics.pad2 = 0
    return metrics


def add_bitmap_strike(builder: FontBuilder, glyphs: dict[str, object], image_format: int) -> None:
    strike = Strike()
    table = strike.bitmapSizeTable
    table.colorRef = 0
    table.hori = line_metrics()
    table.vert = line_metrics()
    table.ppemX = 32
    table.ppemY = 32
    table.bitDepth = 32
    table.flags = 1
    index = E_B_L_C_.eblc_index_sub_table_1(None, builder.font)
    index.indexFormat = 1
    index.imageFormat = image_format
    index.imageDataOffset = 4
    index.names = list(glyphs)
    index.locations = []
    strike.indexSubTables = [index]

    cblc = newTable("CBLC")
    cblc.version = 2.0
    cblc.strikes = [strike]
    builder.font["CBLC"] = cblc

    cbdt = newTable("CBDT")
    cbdt.version = 2.0
    cbdt.strikeData = [glyphs]
    builder.font["CBDT"] = cbdt


def png_glyph(font, data: bytes):
    glyph = C_B_D_T_.cbdt_bitmap_format_17(None, font)
    glyph.metrics = small_metrics()
    glyph.imageData = data
    return glyph


def raw_glyph(font, data: bytes):
    glyph = E_B_D_T_.ebdt_bitmap_format_1(b"", font)
    glyph.metrics = small_metrics()
    glyph.imageData = data
    return glyph


def save(builder: FontBuilder, name: str) -> None:
    path = HERE / name
    builder.save(path)
    print(f"wrote {path.name} ({path.stat().st_size} bytes)")


def main() -> None:
    colr = base_font(f"{FAMILY_PREFIX} Colr")
    add_colr(colr)
    save(colr, "ColorEmoji-Colr.ttf")

    cbdt = base_font(f"{FAMILY_PREFIX} Cbdt")
    png = png_glyph(cbdt.font, strike_png())
    add_bitmap_strike(cbdt, {"emoji": png}, 17)
    save(cbdt, "ColorEmoji-Cbdt.ttf")

    # The fallback glyph keeps its outline; only its bitmap data is unsupported,
    # so glifo's outline fallback paints it. `emoji` has no outline and must use
    # the explicit replacement marker.
    unsupported = base_font(f"{FAMILY_PREFIX} Unsupported")
    raw_emoji = raw_glyph(unsupported.font, raw_bgra())
    raw_fallback = raw_glyph(unsupported.font, raw_bgra())
    add_bitmap_strike(unsupported, {"emoji": raw_emoji, "fallback": raw_fallback}, 1)
    save(unsupported, "ColorEmoji-Unsupported.ttf")

    mono = base_font(f"{FAMILY_PREFIX} Mono")
    mono.font["glyf"]["emoji"] = rect(0, -200, 1000, 800)
    save(mono, "ColorEmoji-Mono.ttf")


if __name__ == "__main__":
    main()
