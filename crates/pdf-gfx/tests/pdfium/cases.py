"""pdf-gfx's PDFium oracle cases (`gfx-geom` and `gfx`).

Written using Python's standard library alone; `pdfium-oracle cases --write`
materializes `cases/*.pdf` and `cases.tsv`, and `pdfium-oracle record`
records `chromium-8152.txt`."""

ROWS = []

COURIER = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>"
HELVETICA = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"


def stream(dict_entries, data):
    head = (b"<< " + dict_entries + b" " if dict_entries else b"<< ")
    return head + b"/Length %d >>\nstream\n" % len(data) + data + b"\nendstream"


def build_pdf(page_entries=b"/MediaBox [0 0 200 200]", pages_entries=b"", content=None, resources=b"<< >>", extra=None):
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1" + (b" " + pages_entries if pages_entries else b"") + b" >>",
    }
    page = bytearray(b"<< /Type /Page /Parent 2 0 R")
    if page_entries:
        page += b" " + page_entries
    if content is not None:
        page += b" /Contents 4 0 R"
        objects[4] = stream(b"", content)
    if resources is not None:
        page += b" /Resources " + resources
    page += b" >>"
    objects[3] = bytes(page)
    if extra:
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
        if number in offsets:
            out += b"%010d 00000 n \n" % offsets[number]
        else:
            out += b"0000000000 65535 f \n"
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (size, xref)
    return bytes(out)


def add_geom(name, page_entries=b"", pages_entries=b"", extra=None):
    pdf = build_pdf(page_entries=page_entries, pages_entries=pages_entries, content=None, resources=b"<< >>", extra=extra)
    ROWS.append((name, "gfx-geom", {"pdf": pdf}))


def add_gfx(name, content, resources=b"<< >>", extra=None, page_entries=b"/MediaBox [0 0 200 200]"):
    pdf = build_pdf(page_entries=page_entries, content=content, resources=resources, extra=extra)
    ROWS.append((name, "gfx", {"pdf": pdf}))


def add_gfx_text(
    name,
    content,
    resources=None,
    extra=None,
    page_entries=b"/MediaBox [0 0 400 800]",
    queries=None,
):
    if resources is None:
        resources = b"<< /Font << /F1 " + HELVETICA + b" /F2 " + COURIER + b" >> >>"
    files = {
        "pdf": build_pdf(
            page_entries=page_entries,
            content=content,
            resources=resources,
            extra=extra,
        )
    }
    if queries:
        files["queries"] = ("\n".join("%s\t%d" % (q, fl) for q, fl in queries) + "\n").encode("utf-8")
    ROWS.append((name, "gfx-text", files))


def geom_cases():
    add_geom("geom-letter-default", b"/MediaBox [0 0 612 792]")
    add_geom("geom-rotate-90", b"/MediaBox [0 0 200 300] /Rotate 90")
    add_geom("geom-rotate-180", b"/MediaBox [0 0 200 300] /Rotate 180")
    add_geom("geom-rotate-270", b"/MediaBox [0 0 200 300] /Rotate 270")
    add_geom("geom-rotate-neg90", b"/MediaBox [0 0 200 300] /Rotate -90")
    add_geom("geom-rotate-450", b"/MediaBox [0 0 200 300] /Rotate 450")
    add_geom("geom-rotate-45-nonquarter", b"/MediaBox [0 0 200 300] /Rotate 45")
    add_geom("geom-cropbox-inside", b"/MediaBox [0 0 400 500] /CropBox [20 30 220 330] /Rotate 270")
    add_geom("geom-cropbox-clipped", b"/MediaBox [10 20 210 320] /CropBox [-50 0 250 400] /Rotate 90")
    add_geom("geom-reversed-coords", b"/MediaBox [220 330 20 30] /Rotate 180")
    add_geom(
        "geom-inherited-media-and-rotate",
        page_entries=b"/CropBox [20 30 220 330]",
        pages_entries=b"/MediaBox [0 0 400 500] /Rotate 90",
    )
    add_geom("geom-missing-boxes-fallback", b"")
    add_geom("geom-zero-area-crop-fallback", b"/MediaBox [0 0 300 400] /CropBox [50 50 50 100]")


def path_and_state_cases():
    add_gfx(
        "ctm-compose-and-stack",
        b"q 2 0 0 3 10 20 cm 1 0 0 1 5 6 cm 1 2 3 4 re f Q 10 20 5 5 re f Q 30 40 5 5 re f",
    )
    add_gfx(
        "path-survives-save-restore",
        b"10 20 m q 2 0 0 2 50 60 cm 30 40 l Q 2 w S",
    )
    add_gfx(
        "path-curves-and-paint-modes",
        b"10 10 m 20 30 40 30 50 10 c 60 25 70 10 v 80 25 90 10 y h B "
        b"0 0 m 20 0 l 10 20 l b* "
        b"100 100 m 120 100 l 110 120 l 100 100 l b*",
    )
    add_gfx(
        "path-fast-buffer-reuse",
        b"10 20 m 1 2 3 4 30 40 c 50 l S",
    )
    add_gfx(
        "path-single-point-caps",
        b"q 4 w 1 J 50 50 m h S Q "
        b"q 4 w 0 J 60 60 m h S Q "
        b"q 4 w 2 J 70 70 m h S Q "
        b"q 4 w 1 J 80 80 m S Q",
    )
    add_gfx(
        "path-stroke-styles-dash-and-gs",
        b"q 3 w 2 J 1 j [4 2] 1 d 10 10 m 40 10 l 40 30 l S Q "
        b"q /GS1 gs 10 50 m 40 50 l S Q",
        resources=b"<< /ExtGState << /GS1 << /Type /ExtGState /LW 5 /LC 1 /LJ 2 /D [[6 3] 2] >> >> >>",
    )


def clip_cases():
    add_gfx(
        "clip-rect-and-evenodd-polygon",
        b"10 20 80 90 re W n 0 0 m 100 0 l 50 100 l h W* n 0 0 200 200 re f",
    )
    add_gfx(
        "clip-auto-merge-inner-replaces-outer",
        b"10 20 100 100 re W n 30 40 40 40 re W n 0 0 200 200 re f",
    )
    add_gfx(
        "clip-auto-merge-outer-keeps-inner",
        b"30 40 40 40 re W n 10 20 100 100 re W n 0 0 200 200 re f",
    )
    add_gfx(
        "clip-wholly-inside-single-rect",
        b"10 20 100 100 re W n 30 40 10 10 re f",
    )
    add_gfx(
        "clip-single-point-degenerate",
        b"40 50 m W n 0 0 200 200 re f",
    )
    add_gfx(
        "clip-line-zero-area",
        b"10 20 m 50 20 l W n 0 0 200 200 re f",
    )
    add_gfx(
        "clip-text-render-modes",
        b"q BT /F0 12 Tf 4 Tr 10 20 Td (Hi) Tj ET 0 0 200 200 re f Q "
        b"q BT /F0 12 Tf 7 Tr 10 60 Td ( Clip ) Tj ET 0 0 200 200 re f Q",
        resources=b"<< /Font << /F0 " + COURIER + b" >> >>",
    )


def text_cases():
    font_res = b"<< /Font << /F0 " + COURIER + b" /F1 " + HELVETICA + b" >> >>"
    add_gfx(
        "text-line-moves-and-quotes",
        b"BT /F0 10 Tf 14 TL 20 160 Td (AB) Tj 5 -12 TD (CD) Tj T* (EF) Tj (GH) ' 2 1 (IJ) \" ET",
        resources=font_res,
    )
    add_gfx(
        "text-matrix-scale-spacing-rise",
        b"BT /F0 10 Tf 1 Tc 3 Tw 150 Tz 4 Ts 1 0 0 1 15 80 Tm (A B) Tj 80 999 Tz (C) Tj ET",
        resources=font_res,
    )
    add_gfx(
        "text-tj-empty-string-quirk",
        b"BT /F0 10 Tf 10 100 Td [(A) 200 () 300 (B) 500 ()] TJ (C) Tj ET",
        resources=font_res,
    )
    add_gfx(
        "text-tj-kerning-and-empty-ops",
        b"BT /F0 10 Tf 10 100 Td [() 100 ()] TJ () Tj [(A) 50 (B) -50 (C)] TJ ET",
        resources=font_res,
    )
    add_gfx(
        "text-show-name-operands",
        b"BT /F0 10 Tf 14 TL 10 160 Td /AB Tj /CD ' 1 2 /EF \" [(G) /HI (J)] TJ /K#4CM Tj ET",
        resources=font_res,
    )
    add_gfx(
        "text-show-boolean-operands",
        b"BT true 10 Tf 14 TL 10 160 Td true Tj false ' 1 2 true \" [(A) true (B) false] TJ ET",
        resources=b"<< /Font << /true " + COURIER + b" >> >>",
    )
    add_gfx(
        "text-missing-font-uses-stock-helvetica",
        b"BT /Missing 10 Tf 10 50 Td (Hello) Tj ET",
        resources=b"<< >>",
    )
    add_gfx(
        "text-extgstate-font-and-unloaded-tf",
        b"BT /GSRef gs 10 140 Td (AB) Tj /GSName gs 0 -20 Td (CD) Tj /Bad 9 Tf 0 -20 Td (EF) Tj /GSBad gs (GH) Tj ET",
        resources=(
            b"<< /Font << /F0 " + COURIER + b" /Bad << /Type /Font /Subtype /Type0 /BaseFont /Bad >> >> "
            b"/ExtGState << /GSRef << /Font [10 0 R 14] >> /GSName << /Font [/F0 12] >> /GSBad << /Font [/Bad 8] >> >> >>"
        ),
        extra={
            10: COURIER,
        },
    )
    add_gfx(
        "text-vertical-identity-v",
        b"BT /FV 10 Tf 60 180 Td <00410042> Tj ET",
        resources=b"<< /Font << /FV 10 0 R >> >>",
        extra={
            10: (
                b"<< /Type /Font /Subtype /Type0 /BaseFont /VertFont "
                b"/Encoding /Identity-V /DescendantFonts [11 0 R] >>"
            ),
            11: (
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /VertFont "
                b"/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> "
                b"/DW2 [880 -1000] >>"
            ),
        },
    )


def xobject_and_marked_cases():
    shading_dict = (
        b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 10] "
        b"/Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >> >>"
    )
    add_gfx(
        "form-nested-matrix-marks-and-shading",
        b"/Outer BMC q 1 0 0 1 5 6 cm /Fm1 Do Q EMC",
        resources=(
            b"<< /Font << /F0 " + COURIER + b" >> "
            b"/Shading << /Sh1 " + shading_dict + b" >> "
            b"/XObject << /Fm1 10 0 R >> >>"
        ),
        extra={
            10: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [2 0 0 2 10 20]",
                b"/Inner << /MCID 3 >> BDC 2 w 1 J 1 j 0 0 m 10 0 l S BT /F0 10 Tf 3 4 Td (AB) Tj ET /Sh1 sh EMC",
            ),
        },
    )
    add_gfx(
        "form-explicit-empty-resources-no-inherit",
        b"BT /F0 10 Tf 10 150 Td (MM) Tj ET /Fm1 Do",
        resources=b"<< /Font << /F0 " + COURIER + b" >> /XObject << /Fm1 10 0 R >> >>",
        extra={
            10: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << >>",
                b"BT /F0 10 Tf 10 100 Td (MM) Tj ET",
            ),
        },
    )
    chain_extra = {}
    for idx in range(42):
        obj_num = 10 + idx
        if idx + 1 < 42:
            body = (
                b"0 0 2 2 re f /Fm%d Do" % (idx + 1)
            )
            res = b" /Resources << /XObject << /Fm%d %d 0 R >> >>" % (idx + 1, obj_num + 1)
        else:
            body = b"0 0 2 2 re f"
            res = b""
        chain_extra[obj_num] = stream(
            b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Matrix [1 0 0 1 3 0]" + res,
            body,
        )
    add_gfx(
        "form-depth-chain-cap",
        b"/Fm0 Do",
        resources=b"<< /XObject << /Fm0 10 0 R >> >>",
        extra=chain_extra,
    )
    add_gfx(
        "form-self-and-mutual-cycles",
        b"/Self Do /MutualA Do",
        resources=b"<< /XObject << /Self 10 0 R /MutualA 11 0 R /MutualB 12 0 R >> >>",
        extra={
            10: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 200 200]",
                b"1 2 3 4 re f /Self Do",
            ),
            11: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Matrix [1 0 0 1 10 0]",
                b"5 5 2 2 re f /MutualB Do",
            ),
            12: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Matrix [1 0 0 1 0 10]",
                b"8 8 2 2 re f /MutualA Do",
            ),
        },
    )
    add_gfx(
        "images-xobject-and-inline",
        b"q 20 0 0 30 15 25 cm /Im1 Do Q "
        b"q 12 0 0 18 50 60 cm BI /W 2 /H 3 /BPC 8 /CS /G ID abcdef EI Q",
        resources=b"<< /XObject << /Im1 10 0 R >> >>",
        extra={
            10: stream(
                b"/Type /XObject /Subtype /Image /Width 4 /Height 5 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x00" * 20,
            ),
        },
    )
    add_gfx(
        "images-inline-broken-filter",
        b"q 10 0 0 10 90 90 cm BI /W 1 /H 1 /BPC 8 /CS /G /F /UnknownFilter ID x EI Q",
    )
    add_gfx(
        "marks-named-props-bad-bdc-and-unclosed",
        b"/Span BMC /P /P1 BDC /Bad (notadict) BDC 10 10 5 5 re f EMC 20 20 5 5 re f EMC /Unclosed << /MCID 9 >> BDC 30 30 5 5 re f",
        resources=b"<< /Properties << /P1 << /MCID 4 >> >> >>",
    )


def text_layout_cases():
    add_gfx_text(
        "layout-two-lines-and-search",
        b"BT /F1 12 Tf 72 700 Td (Hello) Tj 0 -16 Td (World) Tj ET",
        queries=[("hello world", 0), ("Hello", 1), ("hello", 1), ("Hell", 2), ("World", 2)],
    )
    add_gfx_text(
        "layout-tj-space-threshold-below",
        b"BT /F1 10 Tf 72 700 Td [(A) -138 (B)] TJ ET",
    )
    add_gfx_text(
        "layout-tj-space-threshold-at",
        b"BT /F1 10 Tf 72 700 Td [(A) -139 (B)] TJ ET",
    )
    add_gfx_text(
        "layout-separate-tm-word-gap",
        b"BT /F1 12 Tf 1 0 0 1 72 700 Tm (Hi) Tj 1 0 0 1 90 700 Tm (There) Tj ET",
        queries=[("hi there", 0)],
    )
    add_gfx_text(
        "layout-two-columns-table-row",
        b"BT /F1 12 Tf 1 0 0 1 72 700 Tm (Item) Tj 1 0 0 1 250 700 Tm ($10.00) Tj ET",
        queries=[("item $10.00", 0)],
    )
    add_gfx_text(
        "layout-same-line-reverse-x",
        b"BT /F1 12 Tf 1 0 0 1 120 700 Tm (World) Tj 1 0 0 1 72 700 Tm (Hello) Tj ET",
        queries=[("Hello World", 1)],
    )
    add_gfx_text(
        "layout-faux-bold-across-tj",
        b"BT /F1 12 Tf 1 0 0 1 72 700 Tm (AB) Tj 1 0 0 1 72.3 700 Tm (AB) Tj ET",
    )
    add_gfx_text(
        "layout-consecutive-spaces-collapsed",
        b"BT /F1 12 Tf 72 700 Td (A   B) Tj ET",
    )
    add_gfx_text(
        "layout-actual-text-single-and-multi-op",
        b"/Span << /ActualText (Replaced) >> BDC BT /F1 12 Tf 72 700 Td (Orig) Tj ET EMC "
        b"/Span << /ActualText (fi) >> BDC BT /F1 12 Tf 140 700 Td (f) Tj 5 0 Td (i) Tj ET EMC",
        queries=[("replaced fi", 0)],
    )
    add_gfx_text(
        "layout-hyphen-wrap-alpha-vs-digit",
        b"BT /F1 12 Tf 72 700 Td (inter-) Tj 0 -16 Td (national) Tj 0 -16 Td (2024-) Tj 0 -16 Td (2025) Tj ET",
        queries=[("inter", 0), ("national", 0), ("2024-", 0)],
    )
    add_gfx_text(
        "layout-soft-hyphen-wrap",
        b"BT /F1 12 Tf 72 700 Td (inter\\255) Tj 0 -16 Td (national) Tj ET",
    )
    add_gfx_text(
        "layout-rotated-90-two-lines",
        b"BT /F1 12 Tf 0 1 -1 0 100 200 Tm (Rot1) Tj 0 1 -1 0 116 200 Tm (Rot2) Tj ET",
        queries=[("rot1 rot2", 0)],
    )
    add_gfx_text(
        "layout-consecutive-overlap-search",
        b"BT /F1 12 Tf 72 700 Td (aaaa) Tj ET",
        queries=[("aa", 0), ("aa", 4)],
    )
    heb_cmap = stream(
        b"",
        b"1 begincodespacerange <00> <FF> endcodespacerange\n"
        b"9 beginbfchar\n"
        b"<01> <05DD>\n<02> <05D5>\n<03> <05DC>\n<04> <05E9>\n"
        b"<20> <0020>\n<31> <0031>\n<32> <0032>\n<33> <0033>\n<41> <0041>\n"
        b"endbfchar",
    )
    heb_widths = b"[" + b" ".join([b"500"] * 66) + b"]"
    heb_font = (
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Widths "
        + heb_widths
        + b" /FirstChar 0 /LastChar 65 /ToUnicode 10 0 R >>"
    )
    add_gfx_text(
        "layout-bidi-rtl-and-numbers",
        b"BT /F1 12 Tf 72 700 Td <01020304> Tj 0 -16 Td <3132332001020304> Tj 0 -16 Td <4120010203042041> Tj ET",
        resources=b"<< /Font << /F1 " + heb_font + b" >> >>",
        extra={10: heb_cmap},
        queries=[("\u05e9\u05dc\u05d5\u05dd 123", 0)],
    )


def read_through_cases():
    """What each entry the interpreter reads is read as: a form's `/Matrix` of
    another length, by reference and through a chain, and its elements so; a
    form's `/Resources`, a resource category and a property list through two
    references and as a stream's dictionary; an image's `/Width` and
    `/Height` as a real, by reference and through a chain; an `/ExtGState`'s
    numbers, dash and dictionary each written another way; a shading through
    a chain."""
    forms = {}
    names = []
    matrices = [
        b"[2 0 0 2 10]",
        b"[2 0 0 2 10 20 30]",
        b"30 0 R",
        b"31 0 R",
        b"[2 0 0 2 33 0 R 20]",
        b"[2 0 0 2 34 0 R 20]",
        b"[2 0 0 2 /x 20.5]",
    ]
    for i, matrix in enumerate(matrices):
        names.append(b"/Fm%d %d 0 R" % (i, 10 + i))
        forms[10 + i] = stream(
            b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Matrix " + matrix,
            b"0 %d m 10 %d l S" % (10 * i, 10 * i),
        )
    forms.update({
        30: b"[2 0 0 2 10 20]",
        31: b"32 0 R",
        32: b"[2 0 0 2 10 20]",
        33: b"15",
        34: b"35 0 R",
        35: b"15",
    })
    add_gfx(
        "form-matrix-of-other-lengths-and-references",
        b" ".join(b"/Fm%d Do" % i for i in range(len(matrices))),
        resources=b"<< /XObject << " + b" ".join(names) + b" >> >>",
        extra=forms,
    )
    image = stream(
        b"/Type /XObject /Subtype /Image /Width 4 /Height 5 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        b"\x00" * 20,
    )
    add_gfx(
        "resources-through-two-references-and-a-stream",
        b"/Fm1 Do /Fm2 Do q 10 0 0 10 100 100 cm /Im2 Do Q "
        b"/Span /P BDC 0 0 5 5 re f EMC /Sh sh",
        resources=(
            b"<< /XObject 40 0 R /Properties << /P 42 0 R >> "
            b"/Shading << /Sh 44 0 R >> >>"
        ),
        extra={
            10: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 20 0 R",
                b"q 10 0 0 10 10 10 cm /Im Do Q",
            ),
            11: stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 22 0 R",
                b"q 10 0 0 10 50 50 cm /Im Do Q",
            ),
            20: b"21 0 R",
            21: b"<< /XObject << /Im 30 0 R >> >>",
            22: stream(b"/XObject << /Im 30 0 R >>", b""),
            30: image,
            40: b"41 0 R",
            41: b"<< /Fm1 10 0 R /Fm2 11 0 R /Im2 30 0 R >>",
            42: b"43 0 R",
            43: b"<< /MCID 5 >>",
            44: b"45 0 R",
            45: (
                b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 10] "
                b"/Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >> >>"
            ),
        },
    )
    add_gfx(
        "images-header-reals-references-and-chains",
        b"q 20 0 0 30 10 10 cm /Im1 Do Q q 20 0 0 30 40 10 cm /Im2 Do Q "
        b"q 20 0 0 30 70 10 cm /Im3 Do Q",
        resources=b"<< /XObject << /Im1 10 0 R /Im2 11 0 R /Im3 12 0 R >> >>",
        extra={
            10: stream(
                b"/Type /XObject /Subtype /Image /Width 4.7 /Height 5.2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x00" * 20,
            ),
            11: stream(
                b"/Type /XObject /Subtype /Image /Width 20 0 R /Height 21 0 R /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x00" * 20,
            ),
            12: stream(
                b"/Type /XObject /Subtype /Image /Width true /Height 5 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x00" * 5,
            ),
            20: b"4",
            21: b"22 0 R",
            22: b"5",
        },
    )
    states = [
        b"/LW /x",
        b"/LW 20 0 R",
        b"/LW 22 0 R",
        b"/LW 99 0 R",
        b"/LC 1.7 /LJ true",
        b"/D [[3 /x 23 0 R] 24 0 R]",
        b"/D [[4 2]]",
    ]
    gs = b" ".join(b"/GS%d << %s >>" % (i, entries) for i, entries in enumerate(states))
    content = b" ".join(
        b"q 3 w /GS%d gs 10 %d m 50 %d l S Q" % (i, 10 + 15 * i, 10 + 15 * i)
        for i in range(len(states))
    )
    content += b" q 3 w /GSs gs 10 150 m 50 150 l S Q q 3 w /GSc gs 10 165 m 50 165 l S Q"
    add_gfx(
        "extgstate-entries-as-pdfium-reads-them",
        content,
        resources=b"<< /ExtGState << " + gs + b" /GSs 25 0 R /GSc 26 0 R >> >>",
        extra={
            20: b"21 0 R",
            21: b"7",
            22: b"20 0 R",
            23: b"2",
            24: b"1.5",
            25: stream(b"/LW 9", b""),
            26: b"27 0 R",
            27: b"<< /LW 9 >>",
        },
    )


def contents_hidden_by_a_filter():
    """A page whose /Contents is [4 0 R 5 0 R 6 0 R], 4 and 6 streams that each
    fill a square, and 5 an object in object stream 9, whose /Filter is one no
    reader takes, each listed by a cross-reference stream, object 10: PDFium
    finds no object for 5, and draws 4 and 6."""
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] "
        b"/Contents [4 0 R 5 0 R 6 0 R] /Resources << >> >>",
        4: stream(b"", b"10 10 20 20 re f"),
        6: stream(b"", b"50 50 20 20 re f"),
        9: stream(b"/Type /ObjStm /N 1 /First 5 /Filter /JBIG2Decode", b"5 0 [ ]"),
    }
    out = bytearray(b"%PDF-1.7\n")
    rows = [(0, 0, 0)] * 11
    for number in sorted(objects):
        rows[number] = (1, len(out), 0)
        out += b"%d 0 obj\n" % number + objects[number] + b"\nendobj\n"
    rows[5] = (2, 9, 0)
    rows[10] = (1, len(out), 0)
    body = b"".join(bytes([t]) + b.to_bytes(2, "big") + bytes([c]) for t, b, c in rows)
    xref = len(out)
    out += b"10 0 obj\n" + stream(b"/Type /XRef /W [1 2 1] /Size 11 /Root 1 0 R", body) + b"\nendobj\n"
    out += b"startxref\n%d\n%%%%EOF\n" % xref
    ROWS.append(("contents-element-hidden-by-a-filter", "gfx", {"pdf": bytes(out)}))


def stored(*blocks):
    """Zlib data of `blocks`, each stored as it is, with no checksum."""
    out = b"\x78\x01"
    for i, block in enumerate(blocks):
        out += bytes([i == len(blocks) - 1]) + len(block).to_bytes(2, "little")
        out += (0xFFFF - len(block)).to_bytes(2, "little") + block
    return out


def broken_forms():
    """A page that fills a square, draws a form whose stream is broken, and
    fills another: by its data, or by a filter that isn't one PDFium decodes
    there, whose data it reads as content as it's written."""
    square = b"5 5 5 5 re f "
    for name, filter_name, data in [
        ("form-flate-no-header", b"FlateDecode", b"not zlib at all"),
        ("form-flate-empty", b"FlateDecode", b""),
        ("form-flate-cut-short", b"FlateDecode", stored(square * 3)[:-13]),
        ("form-flate-corrupt-block", b"FlateDecode", stored(square, b"")[:-4] + b"\xff" * 4),
        ("form-ascii85-invalid", b"ASCII85Decode", b"\x01\x02zzz{|}~"),
        ("form-lzw-invalid", b"LZWDecode", b"\xff\xff\xff"),
        ("form-unknown-filter", b"Foo", square),
        ("form-jbig2-filter", b"JBIG2Decode", square),
        ("form-dct-filter", b"DCTDecode", square),
    ]:
        add_gfx(
            name,
            b"0 0 10 10 re f /X1 Do 20 20 10 10 re f",
            resources=b"<< /XObject << /X1 20 0 R >> >>",
            extra={
                20: stream(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /" + filter_name,
                    data,
                )
            },
        )


def cases():
    del ROWS[:]
    geom_cases()
    path_and_state_cases()
    clip_cases()
    text_cases()
    xobject_and_marked_cases()
    text_layout_cases()
    read_through_cases()
    contents_hidden_by_a_filter()
    broken_forms()
    return list(ROWS)
