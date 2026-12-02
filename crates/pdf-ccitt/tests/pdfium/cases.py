"""pdf-ccitt's PDFium cases: what PDFium makes of `/CCITTFaxDecode` data,
clean and damaged, each case an image's dictionary entries (`.dict`) and
its coded bytes (`.fax`), asked as an image XObject and as an inline image
(oracle/README.md, `fax`). Every case's bytes are written here, from
literals and a small encoder of this file's own, written from ITU-T T.4
and T.6 and from no other encoder; oracle/pdfium.py's `cases` writes them
into cases/ and cases.tsv.

A `.dict` is one line, single spaces, in this order and no other form, so
that tests/pdfium.rs reads it by its words:

    /Width W /Height H [/Decode [ 1 0 ]] [/DecodeParms << [/K n] [/Columns n]
      [/Rows n] [/EndOfLine true] [/EncodedByteAlign true] [/EndOfBlock b]
      [/BlackIs1 true] [/DamagedRowsBeforeError n] >>]

Each `n` is an integer with no sign or a minus sign, and each flag `true` or
`false`, but in the few cases that ask how PDFium reads another form: an
integer written with a plus sign, a real, and a number where a flag is.

A case's name carries two rules the test reads: a case named `clean-...`
is data the crate's encoder writes too, and the test holds the encoder to
these bytes from the rows the decoder reads of them; and a name with
`-fill` is written with zeros before each end-of-line code so that it ends
on a byte, which `/DecodeParms` can't say (`/EncodedByteAlign false`), and
the test encodes it so (`Align::EndOfLine`)."""

from fractions import Fraction

# The run codes, run length to code word: T.4's Tables 2 (terminating
# codes), 3a (make-up codes) and 3b (the make-up codes both colors share,
# 1792 to 2560), which T.6's Tables 2 and 3 print again.
WHITE_CODES = {
    0: "00110101", 1: "000111", 2: "0111", 3: "1000", 4: "1011", 5: "1100",
    6: "1110", 7: "1111", 8: "10011", 9: "10100", 10: "00111", 11: "01000",
    12: "001000", 13: "000011", 14: "110100", 15: "110101", 16: "101010", 17: "101011",
    18: "0100111", 19: "0001100", 20: "0001000", 21: "0010111", 22: "0000011", 23: "0000100",
    24: "0101000", 25: "0101011", 26: "0010011", 27: "0100100", 28: "0011000", 29: "00000010",
    30: "00000011", 31: "00011010", 32: "00011011", 33: "00010010", 34: "00010011", 35: "00010100",
    36: "00010101", 37: "00010110", 38: "00010111", 39: "00101000", 40: "00101001", 41: "00101010",
    42: "00101011", 43: "00101100", 44: "00101101", 45: "00000100", 46: "00000101", 47: "00001010",
    48: "00001011", 49: "01010010", 50: "01010011", 51: "01010100", 52: "01010101", 53: "00100100",
    54: "00100101", 55: "01011000", 56: "01011001", 57: "01011010", 58: "01011011", 59: "01001010",
    60: "01001011", 61: "00110010", 62: "00110011", 63: "00110100", 64: "11011", 128: "10010",
    192: "010111", 256: "0110111", 320: "00110110", 384: "00110111", 448: "01100100", 512: "01100101",
    576: "01101000", 640: "01100111", 704: "011001100", 768: "011001101", 832: "011010010", 896: "011010011",
    960: "011010100", 1024: "011010101", 1088: "011010110", 1152: "011010111", 1216: "011011000", 1280: "011011001",
    1344: "011011010", 1408: "011011011", 1472: "010011000", 1536: "010011001", 1600: "010011010", 1664: "011000",
    1728: "010011011", 1792: "00000001000", 1856: "00000001100", 1920: "00000001101", 1984: "000000010010",
    2048: "000000010011", 2112: "000000010100", 2176: "000000010101", 2240: "000000010110", 2304: "000000010111",
    2368: "000000011100", 2432: "000000011101", 2496: "000000011110", 2560: "000000011111",
}
BLACK_CODES = {
    0: "0000110111", 1: "010", 2: "11", 3: "10", 4: "011", 5: "0011",
    6: "0010", 7: "00011", 8: "000101", 9: "000100", 10: "0000100", 11: "0000101",
    12: "0000111", 13: "00000100", 14: "00000111", 15: "000011000", 16: "0000010111", 17: "0000011000",
    18: "0000001000", 19: "00001100111", 20: "00001101000", 21: "00001101100", 22: "00000110111", 23: "00000101000",
    24: "00000010111", 25: "00000011000", 26: "000011001010", 27: "000011001011", 28: "000011001100", 29: "000011001101",
    30: "000001101000", 31: "000001101001", 32: "000001101010", 33: "000001101011", 34: "000011010010", 35: "000011010011",
    36: "000011010100", 37: "000011010101", 38: "000011010110", 39: "000011010111", 40: "000001101100", 41: "000001101101",
    42: "000011011010", 43: "000011011011", 44: "000001010100", 45: "000001010101", 46: "000001010110", 47: "000001010111",
    48: "000001100100", 49: "000001100101", 50: "000001010010", 51: "000001010011", 52: "000000100100", 53: "000000110111",
    54: "000000111000", 55: "000000100111", 56: "000000101000", 57: "000001011000", 58: "000001011001", 59: "000000101011",
    60: "000000101100", 61: "000001011010", 62: "000001100110", 63: "000001100111", 64: "0000001111", 128: "000011001000",
    192: "000011001001", 256: "000001011011", 320: "000000110011", 384: "000000110100", 448: "000000110101",
    512: "0000001101100", 576: "0000001101101", 640: "0000001001010", 704: "0000001001011", 768: "0000001001100",
    832: "0000001001101", 896: "0000001110010", 960: "0000001110011", 1024: "0000001110100", 1088: "0000001110101",
    1152: "0000001110110", 1216: "0000001110111", 1280: "0000001010010", 1344: "0000001010011", 1408: "0000001010100",
    1472: "0000001010101", 1536: "0000001011010", 1600: "0000001011011", 1664: "0000001100100", 1728: "0000001100101",
    1792: "00000001000", 1856: "00000001100", 1920: "00000001101", 1984: "000000010010", 2048: "000000010011",
    2112: "000000010100", 2176: "000000010101", 2240: "000000010110", 2304: "000000010111", 2368: "000000011100",
    2432: "000000011101", 2496: "000000011110", 2560: "000000011111",
}


def check_codes(color, codes):
    """A table held to what the Recommendations' tables are, so that a code
    word mistyped stops the generator: a code for each run of 0 to 63 and
    for each multiple of 64 to 2560; no word a prefix of another; their
    lengths' Kraft sum 255/256, as a prefix code whose words are the run
    codes alone, the end-of-line code and the extensions left out; and no
    word opening with eleven zeros, which are an end-of-line code's."""
    if sorted(codes) != list(range(64)) + list(range(64, 2561, 64)):
        raise SystemExit("cases.py: the %s run codes aren't a code for each run" % color)
    words = sorted(codes.values())
    for a, b in zip(words, words[1:]):
        if b.startswith(a):
            raise SystemExit("cases.py: %s's %s is a prefix of %s" % (color, a, b))
    if sum(Fraction(1, 2 ** len(w)) for w in words) != Fraction(255, 256):
        raise SystemExit("cases.py: the %s run codes' Kraft sum isn't 255/256" % color)
    if any(w.startswith("0" * 11) for w in words):
        raise SystemExit("cases.py: a %s run code opens with an end-of-line code's zeros" % color)


check_codes("white", WHITE_CODES)
check_codes("black", BLACK_CODES)

# The end-of-line code (T.4, 4.1.2), and the mode codes of a row coded
# against the row above (T.6, Table 1; T.4, Table 4): pass, horizontal,
# and vertical by a1's place from b1.
EOL = "000000000001"
PASS = "0001"
HORIZONTAL = "001"
VERTICAL = {0: "1", 1: "011", 2: "000011", 3: "0000011", -1: "010", -2: "000010", -3: "0000010"}


def run(n, black):
    """A run's code words (T.4, 4.1.1 and Table 3b's note): the 2560 code
    while 2560 or more is left, a make-up code where 64 or more is, then a
    terminating code, always."""
    codes = BLACK_CODES if black else WHITE_CODES
    out = ""
    while n >= 2560:
        out += codes[2560]
        n -= 2560
    if n >= 64:
        out += codes[n // 64 * 64]
        n %= 64
    return out + codes[n]


def one_d(row):
    """A row coded alone, its pixels 0 white and 1 black: its runs, white
    and black in turn from a white run, of none where it starts black (T.4,
    4.1.1)."""
    out, i, color = "", 0, 0
    while i < len(row):
        j = i
        while j < len(row) and row[j] == color:
            j += 1
        out += run(j - i, color)
        i, color = j, 1 - color
    return out


def two_d(row, above):
    """A row coded against the row above it (T.6, 2.2.4; T.4, 4.2.1.3.3): a
    pass code where b2 is left of a1, a vertical code where a1 is within 3
    of b1, else a horizontal code and the two runs. a0 starts on an
    imaginary white pixel before the row, and each row ends at an imaginary
    change after its last pixel (T.6, 2.2.5.1 and 2.2.5.2)."""
    width = len(row)

    def changes(line):
        return [i for i in range(width) if line[i] != (line[i - 1] if i else 0)]

    here, there = changes(row), changes(above)
    out, a0, color = "", -1, 0
    while a0 < width:
        a1 = next((x for x in here if x > a0), width)
        a2 = next((x for x in here if x > a1), width)
        b1 = next((x for x in there if x > a0 and above[x] != color), width)
        b2 = next((x for x in there if x > b1), width)
        if b2 < a1:
            out += PASS
            a0 = b2
        elif abs(a1 - b1) <= 3:
            out += VERTICAL[a1 - b1]
            a0, color = a1, 1 - color
        else:
            out += HORIZONTAL + run(a1 - max(a0, 0), color) + run(a2 - a1, 1 - color)
            a0 = a2
    return out


def to_byte(bits):
    """Zero bits to a whole byte."""
    return bits + "0" * (-len(bits) % 8)


def pack(bits):
    """Bits as bytes, the first in a byte's high bit, the last byte padded
    with zeros (ISO 32000-2, 7.4.6; T.6, 2.4.1.2)."""
    bits = to_byte(bits)
    return bytes(int(bits[i:i + 8], 2) for i in range(0, len(bits), 8))


def group4(rows, eob=True):
    """Group 4: each row against the row above it, the first against a
    white row (T.6, 2.2.1), and with `eob` the end-of-facsimile block, two
    end-of-line codes (2.4.1.1)."""
    out, above = "", [0] * len(rows[0])
    for row in rows:
        out += two_d(row, above)
        above = row
    return out + (EOL * 2 if eob else "")


def group3(rows, k=0, eol=False, align=None, eob=True):
    """Group 3, in twelve framings. `k` 0 is each row coded alone; above 0,
    the mixed coding, row i coded alone where i is a multiple of `k` and
    the rest against the row above (T.4, 4.2.1.1). `eol`: an end-of-line
    code before each row and none after the last (4.1.2), in the mixed
    coding each followed by the row's tag bit, 1 for a row coded alone
    (4.2.2). `align` "row": zeros after each row to the byte, with no codes;
    "fill": zeros before each code so that it ends on a byte, which T.4's
    fill allows (4.1.3, 4.2.3). `eob`: the return to control, six codes,
    the first of them the last row's own, each tagged 1 in the mixed coding
    (4.1.4, 4.2.4); with `eol` the first is filled like any other and the
    five after it aren't, and with "row" they begin on the byte.

    The framings, as the cases number them: F1 rows alone, one after
    another; F2 F1 and the return to control; F3 each row on a byte; F4 F3
    and the return to control; F5 a code before each row; F6 F5 and the
    return to control; F7 F5 with each code filled to end on a byte; F8 F7
    and the return to control; F9 to F12 F5 to F8 in the mixed coding."""
    if (k and not eol) or (align == "row" and eol) or (align == "fill" and not eol):
        raise SystemExit("cases.py: a Group 3 framing T.4 and Table 11 don't have")
    out, above = "", None

    def code(tag):
        nonlocal out
        if align == "fill":
            out += "0" * (-(len(out) + 12) % 8)
        out += EOL + (tag if k else "")

    for i, row in enumerate(rows):
        alone = k == 0 or i % k == 0
        if eol:
            code("1" if alone else "0")
        out += one_d(row) if alone else two_d(row, above)
        above = row
        if align == "row":
            out = to_byte(out)
    if eob:
        if eol:
            code("1")
            out += (EOL + ("1" if k else "")) * 5
        else:
            out += EOL * 6
    return out


def pixels(text):
    """A row drawn as text: `#` a black pixel, `.` a white one."""
    return [1 if c == "#" else 0 for c in text]


# The pages. PAGE has a white row, a row that starts black, two rows alike
# and a black row, and against the row above it is coded in pass,
# horizontal, V0, VR1, VR2, VR3, VL2 and VL3; its width isn't a byte's.
PAGE = [pixels(r) for r in [
    "....................",
    "..###.....##........",
    "...###....###.......",
    "####........#####...",
    "####........#####...",
    "####################",
]]
W, H = 20, 6
WHITE_ROW = [0] * W
# APAGE's second row coded alone opens with four zeros (white 13 is
# 000011), and coded against the first it opens with pass: its tag and
# code are 0 and 0001. Zeros next to a code show where a reader looks for
# one.
APAGE = [pixels(r) for r in [
    "..##................",
    ".............###....",
    "..###.....##........",
    "........###.....##..",
    "####........#####...",
    "####################",
]]


def pair(white, black):
    """A horizontal code and its two runs."""
    return HORIZONTAL + run(white, 0) + run(black, 1)


# Three rows that are horizontal pairs alone, so that they read the same
# whatever the row above came to: ####............####,
# ..########..########, ####............####.
XROWS = pair(0, 4) + pair(12, 4) + pair(2, 8) + pair(2, 8) + pair(0, 4) + pair(12, 4)

# RUNS: row j of 0 to 63 a white run of 64 * (j mod 40 + 1) + j, a black
# run as long, and white to the end; then a white row and a black row. So
# every terminating and make-up code of both colors is written, and the
# 2560 code twice in a run.
RUNS_WIDTH = 5248
RUNS = []
for j in range(64):
    n = 64 * (j % 40 + 1) + j
    RUNS.append([0] * n + [1] * n + [0] * (RUNS_WIDTH - 2 * n))
RUNS += [[0] * RUNS_WIDTH, [1] * RUNS_WIDTH]

# Two rows 1728 wide, Table 11's default /Columns.
WIDE = [[0] * 100 + [1] * 100 + [0] * 1500 + [1] * 28, [0] * 103 + [1] * 96 + [0] * 1529]

CASES = []


def parms(k=None, columns=W, rows=None, eol=False, align=False, eob=None, black=False, damaged=None):
    """`/DecodeParms` as the cases write it, a key left out where it is
    None or, for the flags but `/EndOfBlock`, false. A `k`, `columns`, `rows`
    or `black` given as bytes is written as those bytes: a number in a form
    the other cases don't write."""

    def number(value):
        return value if isinstance(value, bytes) else b"%d" % value

    words = []
    if k is not None:
        words.append(b"/K " + number(k))
    if columns is not None:
        words.append(b"/Columns " + number(columns))
    if rows is not None:
        words.append(b"/Rows " + number(rows))
    if eol:
        words.append(b"/EndOfLine true")
    if align:
        words.append(b"/EncodedByteAlign true")
    if eob is not None:
        words.append(b"/EndOfBlock " + (b"true" if eob else b"false"))
    if black:
        words.append(b"/BlackIs1 " + (black if isinstance(black, bytes) else b"true"))
    if damaged is not None:
        words.append(b"/DamagedRowsBeforeError %d" % damaged)
    return b"/DecodeParms << " + b" ".join(words) + b" >>"


def case(name, decode_parms, bits, width=W, height=H, decode=False):
    """A case: its `.dict` line and its data, bits or bytes."""
    data = bits if isinstance(bits, bytes) else pack(bits)
    entries = b"/Width %d /Height %d" % (width, height)
    if decode:
        entries += b" /Decode [ 1 0 ]"
    if decode_parms:
        entries += b" " + decode_parms
    CASES.append((name, "fax", {"dict": entries, "fax": data}))


# Clean data in every coding and framing, the rows of the page whatever
# the coding (Table 11's defaults where a key is left out: /K 0, 1728
# columns, rows not known, an end-of-block pattern, a 0 bit black). Each
# is what the crate's encoder writes from the same rows. The polarity,
# /Rows and /EndOfBlock are each set on some of them, each coding seeing
# both values of each.
case("clean-g4", parms(-1), group4(PAGE))
case("clean-g4-rows", parms(-1, rows=6), group4(PAGE))
case("clean-g4-no-eob", parms(-1, eob=False), group4(PAGE, False))
case("clean-g4-no-eob-rows-black", parms(-1, rows=6, eob=False, black=True), group4(PAGE, False))
case("clean-g4-black", parms(-1, black=True), group4(PAGE))
case("clean-1d", parms(None, eob=False), group3(PAGE, eob=False))
case("clean-1d-eob", parms(0, rows=6), group3(PAGE))
case("clean-1d-row", parms(0, rows=6, align=True, eob=False), group3(PAGE, align="row", eob=False))
case("clean-1d-row-eob", parms(0, align=True, black=True), group3(PAGE, align="row"))
case("clean-1d-eol", parms(0, eol=True, eob=False), group3(PAGE, eol=True, eob=False))
case("clean-1d-eol-eob", parms(0, rows=6, eol=True), group3(PAGE, eol=True))
case("clean-1d-fill", parms(0, rows=6, eol=True, eob=False, black=True),
     group3(PAGE, eol=True, align="fill", eob=False))
case("clean-1d-fill-eob", parms(0, eol=True), group3(PAGE, eol=True, align="fill"))
case("clean-2d-eol", parms(2, rows=6, eol=True, eob=False), group3(PAGE, 2, True, None, False))
case("clean-2d-eol-eob", parms(2, eol=True), group3(PAGE, 2, True, None, True))
case("clean-2d-fill", parms(2, eol=True, eob=False), group3(PAGE, 2, True, "fill", False))
case("clean-2d-fill-eob", parms(2, rows=6, eol=True, black=True), group3(PAGE, 2, True, "fill", True))
case("clean-2d-k4", parms(4, rows=6, eol=True), group3(PAGE, 4, True, None, True))
case("clean-2d-k1", parms(1, eol=True, eob=False), group3(PAGE, 1, True, None, False))
case("clean-1d-runs", parms(0, columns=RUNS_WIDTH, eob=False), group3(RUNS, eob=False), RUNS_WIDTH, len(RUNS))
case("clean-g4-runs", parms(-1, columns=RUNS_WIDTH, rows=len(RUNS)), group4(RUNS), RUNS_WIDTH, len(RUNS))
case("clean-defaults", b"", group3(WIDE), 1728, 2)


# Rows on a byte with end-of-line codes (/EncodedByteAlign true, Table
# 11): each of three layouts of a row, its code and the zeros to a byte,
# with the codes promised and not. T.4 puts fill between a row and the
# code after it (4.1.3, 4.2.3), so that a code may end on the byte; the
# pad Table 11 puts before each row may come before the code or after it.
def pad_first(rows, k):
    """Before each row, zeros to the byte, then the code (and its tag),
    then the row."""
    out, above = "", None
    for i, row in enumerate(rows):
        alone = k == 0 or i % k == 0
        out = to_byte(out) + EOL + (("1" if alone else "0") if k else "")
        out += one_d(row) if alone else two_d(row, above)
        above = row
    return out


def pad_after(rows, k):
    """Before each row, the code (and its tag), then zeros to the byte,
    then the row."""
    out, above = "", None
    for i, row in enumerate(rows):
        alone = k == 0 or i % k == 0
        out = to_byte(out + EOL + (("1" if alone else "0") if k else ""))
        out += one_d(row) if alone else two_d(row, above)
        above = row
    return out


def code_after(rows):
    """The first row with nothing before it; before each row after it,
    zeros so that the code ends on the byte, then the code; nothing after
    the last row."""
    out = ""
    for i, row in enumerate(rows):
        if i:
            out += "0" * (-(len(out) + 12) % 8) + EOL
        out += one_d(row)
    return out


def pad_after_rows(rows):
    """The first row with nothing before it; before each row after it, the
    code, then zeros to the byte."""
    out = ""
    for i, row in enumerate(rows):
        if i:
            out = to_byte(out + EOL)
        out += one_d(row)
    return out


LAYOUTS = {
    "pad-first": pad_first,
    "code-end": lambda rows, k: group3(rows, k, True, "fill", False),
    "pad-after": pad_after,
}
for layout in ("pad-first", "code-end", "pad-after"):
    for promised in (False, True):
        case("align-1d-%s%s" % (layout, "-eol" if promised else ""),
             parms(0, rows=6, eol=promised, align=True, eob=False), LAYOUTS[layout](APAGE, 0))
for layout in ("pad-first", "code-end", "pad-after"):
    for promised in (False, True):
        case("align-2d-%s%s" % (layout, "-eol" if promised else ""),
             parms(2, rows=6, eol=promised, align=True, eob=False), LAYOUTS[layout](APAGE, 2))
# Codes that end on a byte with none promised and none opening the data.
case("align-1d-code-after", parms(0, rows=6, align=True, eob=False), code_after(APAGE))
# A code and the pad after each row, none opening the data, codes promised.
case("align-1d-pad-after-rows-eol", parms(0, rows=6, eol=True, align=True, eob=False), pad_after_rows(APAGE))


# The end-of-block pattern: T.6's end-of-facsimile block (2.4.1.1) where
# it isn't promised, with rows after it, and opening the data; T.4's return
# to control (4.1.4, 4.2.4) with rows after it and opening the data.
THEN = (group4([PAGE[1], PAGE[2], WHITE_ROW], False) + EOL * 2
        + two_d(PAGE[3], WHITE_ROW) + two_d(PAGE[4], PAGE[3]))
case("eob-g4-unpromised", parms(-1, eob=False), group4(PAGE))
case("eob-g4-then-rows", parms(-1, eob=False), THEN)
case("eob-g4-then-rows-promised", parms(-1), THEN)
case("eob-g4-first", parms(-1), EOL * 2 + group4(PAGE[:5], False))
# The end-of-facsimile block promised, each of its two codes with more
# zeros before it than its own eleven, so that the bytes after the page's
# rows are 0x00 and 0x80 alone, which PDFium's content parser reads as
# white-space: the inline image's end is then where its decoder stopped,
# and not the end of a word of the data after that.
case("eofb-ws-g4", parms(-1), pack(group4(PAGE, False)) + bytes.fromhex("0000800080"))
case("eob-1d-then-rows", parms(0),
     one_d(PAGE[1]) + one_d(PAGE[2]) + EOL * 6 + "".join(one_d(r) for r in PAGE[3:]))
case("eob-1d-first", parms(0), EOL * 6 + "".join(one_d(r) for r in PAGE[1:5]))
# Two rows with a code before each and the return to control, codes
# promised, then rows with a code before each, and rows with none.
RTC_FIRST = group3(PAGE[1:3], eol=True)
case("eob-1d-eol-then-rows", parms(0, eol=True), RTC_FIRST + "".join(EOL + one_d(r) for r in PAGE[3:]))
case("eob-1d-eol-then-bare-rows", parms(0, eol=True), RTC_FIRST + "".join(one_d(r) for r in PAGE[3:]))
case("eob-2d-then-rows", parms(2, eol=True),
     EOL + "1" + one_d(PAGE[1]) + EOL + "0" + two_d(PAGE[2], PAGE[1]) + (EOL + "1") * 6
     + EOL + "1" + one_d(PAGE[3]) + EOL + "0" + two_d(PAGE[4], PAGE[3]))


# End-of-line codes (T.4, 4.1.2 and 4.2.2): one after the last row, two to
# seven before a row, promised and not, and in the mixed coding, two to
# five at the data's end, a first row tagged 0, and codes promised and not
# there.
F5 = group3(PAGE, eol=True, eob=False)
F9 = group3(PAGE, 2, True, None, False)
case("eol-after-last-1d", parms(0, rows=6, eol=True, eob=False), F5 + EOL)
case("eol-after-last-2d", parms(2, rows=6, eol=True, eob=False), F9 + EOL + "1")
# One code after the last row, with more zeros before it than its own
# eleven, in bytes PDFium's content parser reads as white-space (as
# eofb-ws-g4's), with codes promised and not: where the decoder stops after
# the last row shows in the inline image's end.
WS_EOL = bytes.fromhex("000080")
case("eol-after-last-ws", parms(0, rows=6, eob=False), pack(F5) + WS_EOL)
case("eol-after-last-ws-flagged", parms(0, rows=6, eol=True, eob=False), pack(F5) + WS_EOL)


def repeated(n, k=0):
    """The page with a code before each row, `n` of them before row 2."""
    out, above = "", None
    for i, row in enumerate(PAGE):
        alone = k == 0 or i % k == 0
        out += (EOL + (("1" if alone else "0") if k else "")) * (n if i == 2 else 1)
        out += one_d(row) if alone else two_d(row, above)
        above = row
    return out


for n in (2, 3, 4, 5, 6, 7):
    case("eol%d-mid" % n, parms(0, rows=6, eob=False), repeated(n))
for n in (2, 3, 4, 5, 6, 7):
    case("eol%d-mid-flagged" % n, parms(0, rows=6, eol=True, eob=False), repeated(n))
for n in (2, 3, 4, 5):
    case("eol%d-end" % n, parms(0, rows=6, eol=True), F5 + EOL * n)
# The return to control after the last row, codes and the pattern promised,
# its six codes in such bytes as eol-after-last-ws's.
case("rtc-ws-flagged", parms(0, rows=6, eol=True), pack(F5) + WS_EOL + bytes.fromhex("0080") * 5)
for n in (2, 3, 4, 5, 6):
    case("eol%d-mid-2d" % n, parms(2, rows=6, eol=True, eob=False), repeated(n, 2))
# A code and a tag before each of the page's rows 1 to 5 and then row 0,
# the tags 0 0 1 0 1 0: a row tagged 0 coded against the row above, the
# first against a white row.
first_tagged_0, above = "", WHITE_ROW
for tag, row in zip([0, 0, 1, 0, 1, 0], PAGE[1:] + PAGE[:1]):
    first_tagged_0 += EOL + str(tag) + (one_d(row) if tag else two_d(row, above))
    above = row
case("first-row-tag-0", parms(2, rows=6, eol=True, eob=False), first_tagged_0)
case("eol-promised-absent-1d", parms(0, rows=6, eol=True, eob=False), group3(PAGE, eob=False))
# The mixed coding's tags with no codes: 1 and a row coded alone, 0 and a
# row coded against the row above, in turn.
tags = ""
for i, row in enumerate(PAGE):
    tags += ("1" + one_d(row)) if i % 2 == 0 else ("0" + two_d(row, PAGE[i - 1]))
case("tags-no-codes", parms(2, rows=6, eob=False), tags)
case("eol-promised-absent-2d", parms(2, rows=6, eol=True, eob=False), tags)
case("flagged-no-codes-rtc", parms(0, eol=True), group3(PAGE))
case("flagged-no-codes-rtc-damaged-1", parms(0, eol=True, damaged=1), group3(PAGE))


# /DamagedRowsBeforeError 0, 1 and 100 (Table 11) over three damaged rows,
# each row 2 of the page with a code before each row: bits that are no
# code mid-row, a row too short with its code next, and a row too long.
NO_CODE = "0000000001"


def with_row_2(bits):
    out = ""
    for i, row in enumerate(PAGE):
        out += EOL + (bits if i == 2 else one_d(row))
    return out


DAMAGED = {
    "code": with_row_2(run(3, 0) + run(3, 1) + NO_CODE + run(4, 0) + run(3, 1) + run(7, 0)),
    "short": with_row_2(run(3, 0) + run(3, 1) + run(4, 0)),
    "long": with_row_2(run(3, 0) + run(3, 1) + run(4, 0) + run(3, 1) + run(13, 0)),
}
for tolerated in (0, 1, 100):
    for damage in ("code", "short", "long"):
        case("damaged-%s-%d" % (damage, tolerated),
             parms(0, rows=6, eol=True, eob=False, damaged=tolerated), DAMAGED[damage])


# Damage in Group 4, one probe a row: rows 0 and 1 of the page as coded,
# row 2 as each says, then XROWS. Then the same few in a row coded alone,
# and the data's ends: cut mid-row and between rows, all zeros, all ones,
# none.
G4 = parms(-1, eob=False)
HEAD = group4(PAGE[:2], False)
VR1 = VERTICAL[1]


def g4_row_2(name, bits):
    case(name, G4, HEAD + bits + XROWS)


g4_row_2("g4-short-row", VR1 + VR1 + EOL)
# The extension codes (T.6, 2.4.1.3; T.4, Table 4), the entrance to
# uncompressed mode and another, where a mode code is to begin.
g4_row_2("g4-extension-111", VR1 + VR1 + "0000001111" + VERTICAL[0] + VR1 + VERTICAL[0])
g4_row_2("g4-extension-000", VR1 + VR1 + "0000001000" + VERTICAL[0] + VR1 + VERTICAL[0])
g4_row_2("g4-bad-run-white", VR1 + VR1 + HORIZONTAL + NO_CODE)
g4_row_2("g4-bad-run-black", VR1 + HORIZONTAL + NO_CODE)
g4_row_2("g4-long-run", VR1 + VR1 + HORIZONTAL + run(21, 0) + run(2, 1))
g4_row_2("g4-long-pair", VR1 + VR1 + pair(4, 15))
g4_row_2("g4-vertical-past", VR1 + VR1 + VERTICAL[0] + VR1 + VERTICAL[3])
g4_row_2("g4-vertical-equal", VR1 + VERTICAL[-2])
g4_row_2("g4-vertical-back", VR1 + VERTICAL[-3])
g4_row_2("g4-pass-no-b2", VR1 + VR1 + VERTICAL[0] + PASS)
g4_row_2("g4-zero-run", VR1 + VR1 + pair(0, 4) + VERTICAL[0])
case("1d-zero-run", parms(0, rows=6, eob=False),
     one_d(PAGE[0]) + one_d(PAGE[1])
     + run(3, 0) + run(0, 1) + run(3, 0) + run(3, 1) + run(4, 0) + run(3, 1) + run(4, 0)
     + "".join(one_d(r) for r in PAGE[3:]))
G4_PAGE = pack(group4(PAGE, False))
case("g4-cut-mid-row", G4, G4_PAGE[:3])
case("g4-cut-mid-row-black", parms(-1, eob=False, black=True), G4_PAGE[:3])
ROW_ALIGNED = pack(group3(PAGE, align="row", eob=False))
# Each row's end in ROW_ALIGNED, in bytes.
row_ends, bits = [], ""
for row in PAGE:
    bits = to_byte(bits + one_d(row))
    row_ends.append(len(bits) // 8)
case("1d-cut-mid-row", parms(0, align=True, eob=False), ROW_ALIGNED[:row_ends[3] - 1])
case("1d-cut-between-rows", parms(0, align=True, eob=False), ROW_ALIGNED[:row_ends[3]])
# A code cut by the data's end, in two rows 20 wide: in the second row, V0
# and the first two bits of VL1; and white 10 and the first bit of black 3.
# Zeros past the end would complete each code.
CUT_ROW = pixels("..####....####......")
case("g4-cut-in-vertical", parms(-1, eob=False),
     two_d(CUT_ROW, WHITE_ROW) + VERTICAL[0] + VERTICAL[-1][:2], W, 2)
case("1d-cut-in-run", parms(0, eob=False), one_d(CUT_ROW) + run(10, 0) + run(3, 1)[:1], W, 2)
case("g4-zeros", G4, bytes(16))
case("g4-ones", G4, b"\xff" * 16)
case("g4-empty", G4, b"")
case("1d-zeros", parms(0, eob=False), bytes(16))
case("1d-ones", parms(0, eob=False), b"\xff" * 16)
case("1d-empty", parms(0, eob=False), b"")
case("2d-cut-mid-row", parms(2, eol=True, eob=False), pack(group3(PAGE, 2, True, None, False))[:9])


# /K (Table 11) at the ends of 32 bits and at ordinary values, each over
# the same mixed coding's data: -1 and 0 read it otherwise, and show which
# coding a value is read as.
for name, k in [("minus-1", -1), ("0", 0), ("1", 1), ("4", 4), ("i32-max", 2 ** 31 - 1),
                ("i32-max-plus-1", 2 ** 31), ("u32-max", 2 ** 32 - 1), ("u32-max-plus-1", 2 ** 32),
                ("u32-max-plus-2", 2 ** 32 + 1), ("i32-min-minus-1", -2 ** 31 - 1)]:
    case("k-" + name, parms(k, rows=6, eol=True, eob=False), F9)
# /K written otherwise, over the same data: 2^31 with a plus sign, where the
# same integer with none is read as below 0; and a real between -1 and 0.
case("k-plus-i32-max-plus-1", parms(b"+2147483648", rows=6, eol=True, eob=False), F9)
case("k-real-above-minus-1", parms(b"-0.5", rows=6, eol=True, eob=False), F9)


# /Columns and /Rows against the image's /Width and /Height.
def columns(rows, n):
    """The page's rows cut or widened to `n` columns, `#..#.#.#` after each
    row's 20."""
    return [(row + pixels("#..#.#.#"))[:n] for row in rows]


case("columns-absent", parms(0, columns=None, eob=False), group3(PAGE, eob=False))
case("columns-absent-1728", parms(-1, columns=None), group4(WIDE), 1728, 2)
case("columns-0", parms(0, columns=0, eob=False), group3(PAGE, eob=False))
case("columns-narrower", parms(0, columns=17, eob=False), group3(columns(PAGE, 17), eob=False))
case("columns-narrower-a-byte", parms(0, columns=16, eob=False), group3(columns(PAGE, 16), eob=False))
case("columns-wider", parms(0, columns=24, eob=False), group3(columns(PAGE, 24), eob=False))
case("columns-wider-a-byte", parms(0, columns=28, eob=False), group3(columns(PAGE, 28), eob=False))
case("columns-negative", parms(0, columns=-20, eob=False), group3(PAGE, eob=False))
# /Columns 2^32, past 32 bits.
case("columns-u32-max-plus-1", parms(0, columns=2 ** 32, eob=False), group3(PAGE, eob=False))
# /Columns 2^31 with a plus sign.
case("columns-plus-i32-max-plus-1", parms(0, columns=b"+2147483648", eob=False), group3(PAGE, eob=False))
case("rows-0", parms(-1, rows=0), group4(PAGE))
case("rows-fewer", parms(-1, rows=3), group4(PAGE))
case("rows-more", parms(-1, rows=9), group4(PAGE))
case("rows-negative", parms(-1, rows=-6), group4(PAGE))
# /Rows 2^31, below 0 in 32 bits, and /Rows past 65,535.
case("rows-i32-max-plus-1", parms(-1, rows=2 ** 31), group4(PAGE))
case("rows-past-65535", parms(-1, rows=70000), group4(PAGE))
# /Rows 2^31 with a plus sign.
case("rows-plus-i32-max-plus-1", parms(-1, rows=b"+2147483648"), group4(PAGE))
case("data-more-rows", parms(-1, eob=False), group4(PAGE, False), W, 4)
case("data-fewer-rows", parms(-1, eob=False), group4(PAGE[:4], False))
case("data-fewer-rows-eob", parms(-1), group4(PAGE[:4]))


# /BlackIs1 (Table 11) with the image's /Decode [1 0], and /Decode alone.
case("black-decode", parms(-1, black=True), group4(PAGE), decode=True)
case("decode-alone", parms(-1), group4(PAGE), decode=True)
# /BlackIs1 as a number where Table 11 has a boolean: 1, and a real between
# 0 and 1.
case("black-integer", parms(-1, black=b"1"), group4(PAGE))
case("black-real-below-1", parms(-1, black=b"0.5"), group4(PAGE))


# pdf-content-streams' ccf-g4-cut and ccf-g4-damaged, the same bytes: its
# four rows 16 wide, cut to its first 2 bytes, and with its second byte
# 0x00. The rows beside the inline image's end that record has.
CROWS = [[0] * 16, pixels("..###.....##...."), pixels("...###....###..."), pixels("####............")]
C4 = pack(group4(CROWS, False))
case("inline-g4-cut", parms(-1, columns=16), C4[:2], 16, 4)
case("inline-g4-damaged", parms(-1, columns=16), C4[:1] + b"\0" + C4[2:], 16, 4)


# Where PDFium ends an inline image short of its data, it reads the bytes
# left as content, and one that opens a string, a hex string, an array or a
# comment takes the rest of the page with it, the image and the paths after
# it: an answer about the page, not the data. So no case's data holds one,
# but for the two long pages and the default width's, which hold every code
# and are read to their end, and the one case that asks it: a `(` after rows
# PDFium reads the stated count of.
OPENERS = b"(<[%"
MAY_HOLD_OPENERS = ("clean-1d-runs", "clean-g4-runs", "clean-defaults", "unread-open-string")
case("unread-open-string", parms(-1, rows=6, eob=False), pack(group4(PAGE, False)) + b"(")
for name, _, files in CASES:
    if name not in MAY_HOLD_OPENERS and any(b in files["fax"] for b in OPENERS):
        raise SystemExit("cases.py: %s's data holds a byte that opens a string, an array or a comment" % name)


def cases():
    return CASES
