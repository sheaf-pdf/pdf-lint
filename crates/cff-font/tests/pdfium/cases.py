"""cff-font's cases: each a file whose page shows one string in one font
whose program is a CFF one of programs/, beside this file, so that what
PDFium's text page gives of each character is how it read the program
(pdfium-oracle's README, `fonts-boxes`, `fonts-embedded`). pdfium-oracle's
`cases` writes them into cases/ and cases.tsv.

A case's objects are its own: 1 a catalog, 2 the pages, 3 the page, 4 its
content, 10 the font, 20 the program's stream, 21 its font descriptor, and 22
a CIDFont where there is one. Its string starts at (0, 100), in a font of
size 1000, so a character's box is its glyph's in thousandths of the font's
text space.

Each case also has a `.show` file, which tests/pdfium.rs reads in place of
the PDF, a line a word and its values, tab between them:

- `program`: the program's file in programs/;
- `keyed`: how the font keys the program, `symbolic` (a symbolic Type 1
  font with no /Encoding, each code drawn by the program's own encoding),
  `winansi` (a nonsymbolic Type 1 font in WinAnsiEncoding, each code drawn
  by its glyph's name) or `cid` (a Type 0 font by Identity-H over a
  CIDFontType0, each code a CID);
- `widths`: each code's advance, `500` where the font gives it (/Widths or
  /DW), `own` where it gives none and each is the program's;
- `size` and `origin`: the font's size and where the string starts;
- `codes`: the codes shown, in hexadecimal;
- `names`: of a `winansi` font, each code's glyph name in WinAnsiEncoding,
  `-` for a code it gives none.

The programs were each built by hand, by pdf-lint's pdf-fonts crate's test
builders (`key_programs`, `draw_programs`, `open_programs` and
`takes_probes`), and are kept here as their bytes: the probes of how PDFium
reads a CFF program's charset, encoding and CIDs (`cff-keys-`), draws its
charstrings (`cff-draw-`), opens it at all (`cff-open-`), and reads each
DICT operator's operands (`cff-takes-`)."""

import os

ROWS = []

FOLDER = os.path.dirname(os.path.abspath(__file__))

# Each case's font size and where its string starts.
SIZE = 1000
ORIGIN = (0, 100)

# WinAnsiEncoding's glyph name of each code the cases show (ISO 32000-2,
# Annex D.2): the letters by their own names, and the others here. It names
# no code below 0x20.
WINANSI = {
    0x27: "quotesingle",
    0x30: "zero",
    0x31: "one",
    0x32: "two",
    0x33: "three",
    0x60: "grave",
    0xA9: "copyright",
    0xC0: "Agrave",
    0xC1: "Aacute",
    0xE9: "eacute",
    0xFE: "thorn",
    0xFF: "ydieresis",
}


def winansi(code):
    """A code's glyph name in WinAnsiEncoding, `-` for a code it gives none."""
    if code < 0x20:
        return "-"
    if 0x41 <= code <= 0x5A or 0x61 <= code <= 0x7A:
        return chr(code)
    return WINANSI[code]


def build(font, extra, content):
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200000 20000] /Contents 4 0 R"
           b" /Resources << /Font << /F0 10 0 R >> >> >>",
        4: stream(b"", content),
        10: font,
    }
    objects.update(extra)
    out = bytearray(b"%PDF-1.7\n")
    offsets = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += b"%d 0 obj\n" % number + objects[number] + b"\nendobj\n"
    xref = len(out)
    size = max(objects) + 1
    out += b"xref\n0 %d\n0000000000 65535 f \n" % size
    for number in range(1, size):
        out += b"%010d 00000 n \n" % offsets[number] if number in offsets else b"0000000000 65535 f \n"
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (size, xref)
    return bytes(out)


def stream(dict_, data):
    return b"<< " + dict_ + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream"


def shown(s, keyed):
    """The codes string `s` shows: a literal string's bytes, of none that
    escapes, or a hex string's CIDs, two bytes each."""
    if keyed == "cid":
        assert s[:1] == b"<" and s[-1:] == b">" and (len(s) - 2) % 4 == 0, s
        return [int(s[i:i + 4], 16) for i in range(1, len(s) - 1, 4)]
    assert s[:1] == b"(" and s[-1:] == b")", s
    codes = list(s[1:-1])
    assert not any(c in b"()\\" for c in codes), s
    return codes


def case(name, font, extra, s, kind, program, keyed, own=False):
    """One string shown in the font: the origin it starts from is (0, 100).
    With it, its `.show`: `program` the program's file, `keyed` how the font
    keys it, and `own` whether the font gives no widths."""
    content = b"BT /F0 %d Tf %d %d Td " % (SIZE, ORIGIN[0], ORIGIN[1]) + s + b" Tj ET"
    codes = shown(s, keyed)
    lines = [
        ("program", program),
        ("keyed", keyed),
        ("widths", "own" if own else "500"),
        ("size", "%d" % SIZE),
        ("origin", "%d %d" % ORIGIN),
        ("codes", " ".join(("%04x" if keyed == "cid" else "%02x") % c for c in codes)),
    ]
    if keyed == "winansi":
        lines.append(("names", " ".join(winansi(c) for c in codes)))
    show = "".join("%s\t%s\n" % line for line in lines).encode("ascii")
    ROWS.append((name, kind, {"pdf": build(font, extra, content), "show": show}))


def program(name):
    """A program built by hand, as programs/ has it."""
    with open(os.path.join(FOLDER, "programs", name), "rb") as f:
        return f.read()


def cff_keys():
    # Probes of how a CFF program's charset, encoding and CIDs are read, each built by
    # hand, each glyph a rectangle of its own size, so a box says which glyph a code
    # drew, and a `seac`'s which two. A name-keyed one as a symbolic font with no
    # /Encoding, drawn by the program's own encoding, and as a nonsymbolic one of
    # WinAnsiEncoding, drawn by its glyphs' names; a CID-keyed one as a CIDFontType0
    # under Identity-H, a code its CID; one keyed either way as both. Each string is the
    # codes or CIDs the probe gives and one it doesn't.
    widths = b"/FirstChar 0 /LastChar 255 /Widths [" + b" ".join([b"500"] * 256) + b"] "
    box = b"/FontBBox [0 -200 700 800] /Ascent 800 /Descent -200 "

    # Those whose program PDFium doesn't load, so draws in a face it substitutes, are asked
    # for their text and advance, which don't rest on that face, and whether the font
    # draws in its embedded program, which tells a program not loaded from one whose
    # codes all show .notdef.
    unloaded = {"no-codes", "enc-short", "charset-short", "enc-format", "ros-only",
                "otto-no-codes-last", "isoadobe-230", "expert-167", "expertsubset-88",
                "cid-isoadobe-230"}

    def kind(name):
        return "fonts-embedded" if name in unloaded else "fonts-boxes"

    def simple(name, data, s):
        for tag, flags, keys, keyed in [("", b"4", b"", "symbolic"),
                                        ("-winansi", b"32", b"/Encoding /WinAnsiEncoding ", "winansi")]:
            objects = {20: stream(b"", data),
                       21: b"<< /Type /FontDescriptor /Flags " + flags + b" " + box + b"/FontFile3 20 0 R >>"}
            case("program-cff-keys-" + name + tag, b"<< /Type /Font /Subtype /Type1 /BaseFont /Fix " + widths
                 + keys + b"/FontDescriptor 21 0 R >>", objects, s, kind(name), "cff-keys-" + name, keyed)

    def cid(name, data, cids):
        objects = {20: stream(b"", data),
                   21: b"<< /Type /FontDescriptor /Flags 4 " + box + b"/FontFile3 20 0 R >>",
                   22: b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Fix /FontDescriptor 21 0 R /DW 500 >>"}
        s = b"<" + b"".join(b"%04x" % c for c in cids) + b">"
        case("program-cff-keys-" + name + ("-cid" if name in both else ""),
             b"<< /Type /Font /Subtype /Type0 /BaseFont /Fix /Encoding /Identity-H /DescendantFonts [22 0 R] >>",
             objects, s, kind(name), "cff-keys-" + name, "cid")

    abcd = b"(ABCD)"
    seac = b"(A\xc1\xc0B)"
    named = [
        ("enc0-twice", abcd),
        ("enc1-overlap", b"(ABCDE)"),
        ("sup-main", abcd),
        ("sup-new", b"(ABCab)"),
        ("sup-sid-twice", b"(ABCab)"),
        ("std-twice", abcd),
        ("std-string", abcd),
        ("expert", b"(0AaB)"),
        ("past-glyphs", b"(ABCDE)"),
        ("no-codes", abcd),
        ("sup-twice", b"(ABCab)"),
        ("no-codes-sup", abcd),
        ("no-codes-padded", abcd),
        ("enc0-fewer", abcd),
        ("enc1-no-ranges", abcd),
        ("enc1-no-ranges-padded", abcd),
        ("enc1-no-ranges-cab", abcd),
        ("enc1-no-ranges-sup", b"(ABCab)"),
        ("sup-unknown", b"(ABCab)"),
        ("enc1-past-255", b"(\xfe\xffAB)"),
        ("enc0-code-zero", b"(\x00ABC)"),
        ("std-none", b"(ABa)"),
        ("sid-past", b"(ABC)"),
        ("std-none-latin", b"(\xc1\xe9\xa9A)"),
        ("expert-none-latin", b"(\xc1\xe9\xa9A)"),
        ("enc1-no-ranges-quotes", b"('`\xc1A)"),
        ("sup-notdef", abcd),
        ("enc1-sup-notdef", abcd),
        ("seac", seac),
        ("seac-twice", b"(A\xc1\xc0BC)"),
        ("seac-unencoded", seac),
        ("seac-string", seac),
        ("enc-short", abcd),
        ("charset-short", abcd),
        ("enc-format", abcd),
        ("synthetic", abcd),
        ("two-fonts", abcd),
        ("index-zero", abcd),
        ("no-private", abcd),
        ("otto-enc0-twice", abcd),
        ("otto-std-twice", abcd),
        ("otto-std-string", abcd),
        ("otto-no-codes", abcd),
        ("otto-no-codes-last", abcd),
        ("otto-no-codes-last-padded", abcd),
        ("charset1-past-max", b"(ABab)"),
        ("charset2-past-max", b"(ABab)"),
        ("isoadobe-230", abcd),
        ("isoadobe-229", abcd),
        ("expert-167", b"(0123)"),
        ("expertsubset-88", b"(0123)"),
    ]
    keyed = [
        ("cid-encoding", [1, 2, 3, 4]),
        ("cid-isoadobe", [1, 2, 3, 4]),
        ("cid-no-charset", [1, 2, 3, 4]),
        ("charset-long", [10, 11, 12, 13, 19]),
        ("fdselect-empty", [1, 2, 3, 4]),
        ("fdselect-gap", [1, 2, 3, 4]),
        ("seac-cid", [34, 65, 124, 193, 500, 7]),
        ("cid-charset1-past-max", [34, 35, 66, 67, 65534, 65535, 1]),
        ("cid-isoadobe-230", [34, 35, 1, 2]),
    ]
    # Keyed either way: by ROS, or by FDArray, alone; and an OpenType CIDFont whose CIDs
    # from 391 read as SIDs name String INDEX strings, the last `A`.
    either = [
        ("fdarray-only", b"(\x01\x02\x03ABCD)", [1, 2, 3, 4]),
        ("ros-only", b"(\x01\x02\x03ABCD)", [1, 2, 3, 4]),
        ("cid-otto-names", b"(\x01\x02\x03ABCD)", [1, 2, 3, 391, 4]),
    ]
    both = {name for name, _, _ in either}
    for name, s in named:
        simple(name, program("cff-keys-" + name), s)
    for name, cids in keyed:
        cid(name, program("cff-keys-" + name), cids)
    for name, s, cids in either:
        simple(name, program("cff-keys-" + name), s)
        cid(name, program("cff-keys-" + name), cids)


def cff_draw():
    # Probes of how a CFF program's charstrings draw, each built by hand: most are one
    # program for the glyphs of one question, named `A` to `Z` then `a` to `z`, a plain
    # square the last, each glyph built so that each way of reading it draws another
    # box. A probe is drawn as a symbolic font with no /Encoding, by the program's own
    # encoding: with its widths given ("given"); with no /Widths, so each advance is the
    # program's ("own"); or asked only whether the program loaded, where PDFium loads
    # none and draws in a face it substitutes ("loaded"). A CIDFont, and the font keyed
    # either way again, as a CIDFontType0 under Identity-H, a code its CID. Each with how
    # many glyphs it shows, or which CIDs.
    widths = b"/FirstChar 0 /LastChar 255 /Widths [" + b" ".join([b"500"] * 256) + b"] "
    box = b"/FontBBox [0 -200 700 800] /Ascent 800 /Descent -200 "
    probes = [
        ("operators", "given", 17),
        ("path", "given", 17),
        ("arguments", "given", 31),
        ("widths", "own", 29),
        ("stack", "given", 18),
        ("numbers", "given", 49),
        ("arithmetic", "given", 6),
        ("subrs", "given", 25),
        ("no-subrs", "given", 3),
        ("nesting", "given", 6),
        ("bias", "given", 7),
        ("hints", "given", 32),
        ("reserved", "given", 24),
        ("flex", "given", 9),
        ("seac", "own", 23),
        ("matrix-real", "own", 3),
        ("matrix-sheared", "own", 3),
        ("matrix-moved", "own", 3),
        ("matrix-five", "loaded", 2),
        ("matrix-seven", "own", 3),
        ("matrix-twice", "own", 3),
        ("matrix-flat", "own", 3),
        ("widths-real", "own", 6),
        ("widths-negative", "own", 6),
        ("bbox-three", "loaded", 2),
        ("bbox-five", "given", 2),
        ("counts-lines", "given", 46),
        ("counts-curves", "given", 46),
        ("counts-turns", "given", 46),
        ("counts-flexes", "given", 32),
        ("counts-moves", "given", 22),
        ("length-65535", "given", 2),
        ("length-65536", "given", 2),
        ("operations-19999999", "given", 2),
        ("operations-20000000", "given", 2),
        ("seac-cid", "keyed", [34, 35, 500, 8, 7]),
        ("fdarray-only", "own", 3),
        ("fdarray-only-cid", "keyed", [1, 2, 3]),
    ]
    for name, how, shows in probes:
        # The font keyed either way is one program for its two cases.
        file = "cff-draw-" + {"fdarray-only-cid": "fdarray-only"}.get(name, name)
        objects = {20: stream(b"", program(file)),
                   21: b"<< /Type /FontDescriptor /Flags 4 " + box + b"/FontFile3 20 0 R >>"}
        if how == "keyed":
            objects[22] = b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Fix /FontDescriptor 21 0 R /DW 500 >>"
            font = b"<< /Type /Font /Subtype /Type0 /BaseFont /Fix /Encoding /Identity-H /DescendantFonts [22 0 R] >>"
            s = b"<" + b"".join(b"%04x" % c for c in shows) + b">"
            keyed = "cid"
        else:
            font = (b"<< /Type /Font /Subtype /Type1 /BaseFont /Fix " + (b"" if how == "own" else widths)
                    + b"/FontDescriptor 21 0 R >>")
            s = b"(" + bytes(0x41 + i if i < 26 else 0x61 + i - 26 for i in range(shows)) + b")"
            keyed = "symbolic"
        case("program-cff-draw-" + name, font, objects, s, "fonts-embedded" if how == "loaded" else "fonts-boxes",
             file, keyed, own=how == "own")


def cff_open():
    # Probes of whether a CFF program opens at all, each built by hand: a name-keyed one
    # as a symbolic font with no /Encoding, showing its three glyphs, `A`, `B` and `C`,
    # each a rectangle of its own size; a CIDFont as a CIDFontType0 under Identity-H,
    # showing its first six glyphs, each a rectangle as wide as its Font DICT says. Each
    # is asked whether the font draws in its embedded program ("-loaded"); and one PDFium
    # draws in, for the boxes of what it draws, which say what it made of the damage.
    widths = b"/FirstChar 0 /LastChar 255 /Widths [" + b" ".join([b"500"] * 256) + b"] "
    box = b"/FontBBox [0 -200 700 800] /Ascent 800 /Descent -200 "
    probes = [
        ("no-glyphs", False, True),
        ("charstrings-back", False, True),
        ("strings-back", False, True),
        ("subrs-back", False, True),
        ("fdselect-font-dict", True, True),
        ("fdselect-ranges", True, True),
        ("no-font-dicts", True, True),
        ("font-dicts-257", True, True),
        ("font-dicts-257-private", True, True),
        ("font-dicts-257-size", True, True),
        ("font-dicts-257-subrs", True, True),
        ("font-dicts-257-operands", True, True),
        ("blues-16", False, True),
        ("stemsnap-13", False, True),
        ("operands", False, False),
        ("font-dict-operands", True, False),
        ("escape", False, False),
        ("offsize-5", False, False),
        ("no-fdselect", True, False),
        ("subrs-operands", False, False),
    ]
    for name, keyed, drawn in probes:
        file = "cff-open-" + name
        objects = {20: stream(b"", program(file)),
                   21: b"<< /Type /FontDescriptor /Flags 4 " + box + b"/FontFile3 20 0 R >>"}
        if keyed:
            objects[22] = b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Fix /FontDescriptor 21 0 R /DW 500 >>"
            font = b"<< /Type /Font /Subtype /Type0 /BaseFont /Fix /Encoding /Identity-H /DescendantFonts [22 0 R] >>"
            s = b"<" + b"".join(b"%04x" % c for c in range(6)) + b">"
        else:
            font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Fix " + widths + b"/FontDescriptor 21 0 R >>"
            s = b"(ABC)"
        keying = "cid" if keyed else "symbolic"
        case("program-cff-open-" + name + "-loaded", font, objects, s, "fonts-embedded", file, keying)
        if drawn:
            case("program-cff-open-" + name, font, objects, s, "fonts-boxes", file, keying)


def cff_takes():
    # Probes of how many operands a DICT's operator is read with, each built by hand and
    # found by its name among the programs: a name-keyed font whose Top DICT or Private
    # DICT has the entries first, as a symbolic font with no /Encoding showing its three
    # glyphs; or a CIDFont whose one Font DICT has them (`-font-`), as a CIDFontType0
    # under Identity-H showing its six. Each is asked whether the font draws in its
    # embedded program.
    widths = b"/FirstChar 0 /LastChar 255 /Widths [" + b" ".join([b"500"] * 256) + b"] "
    box = b"/FontBBox [0 -200 700 800] /Ascent 800 /Descent -200 "
    folder = os.path.join(FOLDER, "programs")
    for name in sorted(n for n in os.listdir(folder) if n.startswith("cff-takes-")):
        objects = {20: stream(b"", program(name)),
                   21: b"<< /Type /FontDescriptor /Flags 4 " + box + b"/FontFile3 20 0 R >>"}
        if name.startswith("cff-takes-font-"):
            objects[22] = b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Fix /FontDescriptor 21 0 R /DW 500 >>"
            font = b"<< /Type /Font /Subtype /Type0 /BaseFont /Fix /Encoding /Identity-H /DescendantFonts [22 0 R] >>"
            s = b"<" + b"".join(b"%04x" % c for c in range(6)) + b">"
            keyed = "cid"
        else:
            font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Fix " + widths + b"/FontDescriptor 21 0 R >>"
            s = b"(ABC)"
            keyed = "symbolic"
        case("program-" + name, font, objects, s, "fonts-embedded", name, keyed)


def cases():
    del ROWS[:]
    cff_keys()
    cff_draw()
    cff_open()
    cff_takes()
    return list(ROWS)
