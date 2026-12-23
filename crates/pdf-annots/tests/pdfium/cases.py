"""pdf-annots's PDFium oracle cases (`annots`).

Written using Python's standard library alone; `pdfium-oracle cases --write`
materializes `cases/*.pdf` and `cases.tsv`, and `pdfium-oracle record`
records `chromium-8152.txt`."""

ROWS = []


def build_doc(annots=None, catalog_extra=b"", extra_objs=None, page_count=2, page_extra=b""):
    pages_kids = b" ".join(b"%d 0 R" % (3 + i) for i in range(page_count))
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R" + (b" " + catalog_extra if catalog_extra else b"") + b" >>",
        2: b"<< /Type /Pages /Kids [" + pages_kids + b"] /Count %d >>" % page_count,
    }
    p0 = bytearray(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792]")
    if page_extra:
        p0 += b" " + page_extra
    if annots is not None:
        p0 += b" /Annots " + annots
    p0 += b" >>"
    objects[3] = bytes(p0)
    for i in range(1, page_count):
        objects[3 + i] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>"
    if extra_objs:
        objects.update(extra_objs)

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


def add(name, annots=None, catalog_extra=b"", extra_objs=None, page_count=2, kind="annots", page_extra=b""):
    ROWS.append((
        name,
        kind,
        {"pdf": build_doc(annots=annots, catalog_extra=catalog_extra, extra_objs=extra_objs, page_count=page_count, page_extra=page_extra)},
    ))


def stream_obj(header, body):
    return header + b" /Length %d >>\nstream\n" % len(body) + body + b"\nendstream"


def cases():
    del ROWS[:]

    # 1. Empty / missing / non-array / malformed /Annots slots
    add("annots-absent", annots=None)
    add("annots-empty-array", annots=b"[]")
    add("annots-not-array", annots=b"<< /Foo 1 >>")
    add(
        "annots-skip-null-scalar-and-dangling",
        annots=b"[null 42 99 0 R 5 0 R]",
        extra_objs={
            5: b"<< /Subtype /Text /Rect [10 20 30 40] /Contents (Survives) >>",
        },
    )
    add(
        "annots-indirect-array-and-duplicate-ref",
        annots=b"5 0 R",
        extra_objs={
            5: b"[6 0 R 6 0 R]",
            6: b"<< /Subtype /Stamp /Rect [50 60 150 110] /NM (dup-1) >>",
        },
    )

    # 2. Subtypes, flags, inverted/missing /Rect, and /Border
    add(
        "subtypes-core-catalog",
        annots=(
            b"[<< /Subtype /Text /Rect [10 10 30 30] /F 4 >> "
            b"<< /Subtype /FreeText /Rect [40 10 120 40] /F 68 >> "
            b"<< /Subtype /Square /Rect [10 50 60 90] >> "
            b"<< /Subtype /Circle /Rect [70 50 120 90] >> "
            b"<< /Subtype /Caret /Rect [130 50 145 70] >> "
            b"<< /Subtype /Popup /Rect [150 50 250 120] >> "
            b"<< /Subtype /FileAttachment /Rect [10 100 30 120] >> "
            b"<< /Subtype /Widget /Rect [40 100 140 125] >> "
            b"<< /Subtype /Redact /Rect [150 100 240 125] >> "
            b"<< /Subtype /CustomUnknown /Rect [0 0 5 5] >>]"
        ),
    )
    add(
        "rect-inverted-missing-and-short",
        annots=(
            b"[<< /Subtype /Highlight /Rect [200 300 50 80] >> "
            b"<< /Subtype /Text >> "
            b"<< /Subtype /Text /Rect [10 20 30] >> "
            b"<< /Rect [1 2 3 4] >>]"
        ),
    )
    add(
        "border-legacy-three-four-and-short",
        annots=(
            b"[<< /Subtype /Link /Rect [10 20 80 40] /Border [2 4 1.5] >> "
            b"<< /Subtype /Link /Rect [10 50 80 70] /Border [0 0 2 [4 2]] >> "
            b"<< /Subtype /Link /Rect [10 80 80 100] /Border [1 2] >>]"
        ),
    )

    # 3. Text decoding (/Contents, /T, /NM: ASCII, UTF-16BE BOM, PDFDocEncoding, Name)
    add(
        "strings-ascii-utf16be-and-name",
        annots=(
            b"[<< /Subtype /Text /Rect [10 10 30 30] /T (Alice) /NM (note-1) "
            b"/Contents <FEFF00480069002020140020004F004B> >> "
            b"<< /Subtype /Text /Rect [40 10 60 30] /T /NameAuthor /Contents (Plain note) >>]"
        ),
    )

    # 4. Text-markup and Link QuadPoints (including trailing incomplete elements)
    add(
        "quadpoints-text-markup-and-link",
        annots=(
            b"[<< /Subtype /Highlight /Rect [72 700 200 720] "
            b"/QuadPoints [72 720 200 720 72 700 200 700] >> "
            b"<< /Subtype /Underline /Rect [72 660 200 695] "
            b"/QuadPoints [72 695 200 695 72 680 200 680 72 675 150 675 72 660 150 660 999] >> "
            b"<< /Subtype /Squiggly /Rect [72 640 140 655] "
            b"/QuadPoints [72 655 140 655 72 640 140 640] >> "
            b"<< /Subtype /StrikeOut /Rect [72 620 140 635] "
            b"/QuadPoints [72 635 140 635 72 620 140 620] >> "
            b"<< /Subtype /Link /Rect [72 590 160 610] "
            b"/QuadPoints [72 610 160 610 72 590 160 590] /Dest [4 0 R /Fit] >>]"
        ),
    )

    # 5. Line, Polygon, PolyLine, and multi-stroke Ink geometry
    add(
        "geom-line-present-and-missing",
        annots=(
            b"[<< /Subtype /Line /Rect [10 20 110 80] /L [15 25 105 75] >> "
            b"<< /Subtype /Line /Rect [10 20 110 80] >>]"
        ),
    )
    add(
        "geom-polygon-and-polyline-vertices",
        annots=(
            b"[<< /Subtype /Polygon /Rect [10 10 90 90] /Vertices [10 10 90 10 50 85] >> "
            b"<< /Subtype /PolyLine /Rect [10 100 90 160] /Vertices [10 100 40 150 70 110 90 160] >>]"
        ),
    )
    add(
        "geom-ink-multiple-strokes",
        annots=(
            b"[<< /Subtype /Ink /Rect [0 0 200 200] "
            b"/InkList [[10 10 20 25 35 20] [50 60 80 90]] >>]"
        ),
    )

    # 6. Link explicit destinations across all fit modes + integer page target
    add(
        "link-explicit-dest-fit-modes",
        annots=(
            b"[<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /XYZ 36 720 1.25] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /XYZ null 500 null] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /Fit] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /FitH 640] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /FitV 72] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /FitR 100 200 10 20] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /FitB] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /FitBH 600] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /FitBV 48] >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /Dest [2 /Fit] >>]"
        ),
        page_count=3,
    )

    # 7. Named destinations in /Names/Dests and /Dests, including precedence & cross-lookup
    add(
        "link-named-dests-tree-and-dict",
        annots=(
            b"[<< /Subtype /Link /Rect [0 0 10 10] /Dest (chap1) >> "
            b"<< /Subtype /Link /Rect [0 0 10 10] /Dest /legacy_sec >> "
            b"<< /Subtype /Link /Rect [0 0 10 10] /Dest (shared) >> "
            b"<< /Subtype /Link /Rect [0 0 10 10] /Dest /in_tree_by_name >> "
            b"<< /Subtype /Link /Rect [0 0 10 10] /Dest (in_dict_by_str) >> "
            b"<< /Subtype /Link /Rect [0 0 10 10] /Dest (missing_dest) >>]"
        ),
        catalog_extra=(
            b"/Names << /Dests << /Names ["
            b"(chap1) << /D [4 0 R /XYZ 0 700 null] >> "
            b"(in_tree_by_name) [4 0 R /FitB] "
            b"(shared) [4 0 R /Fit]"
            b"] >> >> "
            b"/Dests << "
            b"/legacy_sec [5 0 R /FitH 500] "
            b"/shared [5 0 R /Fit] "
            b"/in_dict_by_str << /D [5 0 R /FitV 36] >> "
            b">>"
        ),
        page_count=3,
    )

    # 8. Actions (/URI, /GoTo, /GoToR, /Launch, /Named)
    add(
        "link-actions-uri-goto-gotor-launch-named",
        annots=(
            b"[<< /Subtype /Link /Rect [0 0 20 20] /A << /S /URI /URI (https://example.org/doc?a=1&b=2) >> >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /A << /S /GoTo /D [4 0 R /XYZ 10 20 0] >> >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /A << /S /GoToR /F (other.pdf) /D [0 /Fit] >> >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /A << /S /Launch /F << /Type /Filespec /UF (report.pdf) /F (rep.pdf) >> >> >> "
            b"<< /Subtype /Link /Rect [0 0 20 20] /A << /S /Named /N /NextPage >> >>]"
        ),
    )

    # 9. Page flattening (`FPDFPage_Flatten` display vs print, BBox + Matrix placement,
    #    graphics-state isolation over unclosed page CTM, and stateful /AP /AS selection)
    flatten_objs = {
        # Existing page content leaves CTM scaled by 3x without `Q`: flattening must isolate it!
        10: stream_obj(b"<<", b"3 0 0 3 0 0 cm 0 0 10 10 re f"),
        # Form with BBox [0 0 20 10] and Matrix [2 0 0 2 10 20] placed onto Rect [100 200 180 240]
        11: stream_obj(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 20 10] /Matrix [2 0 0 2 10 20]",
            b"0 0 20 10 re f",
        ),
        # Screen-only annotation (`F = 0`, no Print bit)
        12: stream_obj(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 15 15]",
            b"0 0 15 15 re S",
        ),
        # Hidden annotation (`F = 2`, Hidden bit: drawn in neither Display nor Print)
        13: stream_obj(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            b"0 0 10 10 re f",
        ),
        # Stateful checkbox `/AP /N << /Off 14 0 R /Yes 15 0 R >>` with `/AS /Yes` and `F = 4` (Print)
        14: stream_obj(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 12 12]",
            b"0 0 12 12 re S",
        ),
        15: stream_obj(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 12 12]",
            b"2 2 8 8 re f",
        ),
    }
    flatten_annots = (
        b"[<< /Subtype /Stamp /Rect [100 200 180 240] /F 4 /AP << /N 11 0 R >> >> "
        b"<< /Subtype /Square /Rect [300 300 330 330] /F 0 /AP << /N 12 0 R >> >> "
        b"<< /Subtype /Circle /Rect [400 400 420 420] /F 2 /AP << /N 13 0 R >> >> "
        b"<< /Subtype /Widget /Rect [50 400 74 424] /F 4 /AS /Yes /AP << /N << /Off 14 0 R /Yes 15 0 R >> >> >>]"
    )
    add(
        "flatten-display-matrix-isolation-and-state",
        annots=flatten_annots,
        extra_objs=flatten_objs,
        page_extra=b"/Contents 10 0 R",
        page_count=1,
        kind="annots-flatten-display",
    )
    add(
        "flatten-print-flags-and-state",
        annots=flatten_annots,
        extra_objs=flatten_objs,
        page_extra=b"/Contents 10 0 R",
        page_count=1,
        kind="annots-flatten-print",
    )

    #    ... and over content whose `Q`s restore states it didn't save, which one `q` before it
    #    doesn't isolate, that leaves `q`s open, and both.
    for shape, content in (
        ("unmatched-restores", b"Q Q 2 0 0 2 0 0 cm 0 0 10 10 re f"),
        ("open-saves", b"q 2 0 0 2 0 0 cm q 3 0 0 3 0 0 cm 0 0 10 10 re f"),
        ("both", b"Q q 2 0 0 2 0 0 cm Q Q 3 0 0 3 0 0 cm q q 0 0 10 10 re f"),
    ):
        add(
            "flatten-display-content-" + shape,
            annots=b"[<< /Subtype /Stamp /Rect [100 200 180 240] /F 4 /AP << /N 11 0 R >> >>]",
            extra_objs={10: stream_obj(b"<<", content), 11: flatten_objs[11]},
            page_extra=b"/Contents 10 0 R",
            page_count=1,
            kind="annots-flatten-display",
        )

    # 10. A redaction mark flattened by `FPDFPage_Flatten`: a `/Redact` with an `/AP /N` beside
    #     a `/Square`, both printed and shown, over page content the mark covers
    add(
        "flatten-display-redact-mark",
        annots=(
            b"[<< /Subtype /Redact /Rect [100 500 220 520] /F 4 /AP << /N 11 0 R >> >> "
            b"<< /Subtype /Square /Rect [300 500 340 540] /F 4 /AP << /N 12 0 R >> >>]"
        ),
        extra_objs={
            10: stream_obj(b"<<", b"100 500 120 20 re f"),
            11: stream_obj(
                b"<< /Type /XObject /Subtype /Form /BBox [0 0 120 20]",
                b"0 0 120 20 re S",
            ),
            12: stream_obj(
                b"<< /Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                b"0 0 40 40 re f",
            ),
        },
        page_extra=b"/Contents 10 0 R",
        page_count=1,
        kind="annots-flatten-display",
    )

    # 11. An appearance's `/BBox` and `/Matrix` written every way a file might write them:
    #     too long and too short, with what's no number among them, as no array, upside
    #     down, by a reference and by a reference to one, and with a whole number past 32
    #     bits. Each annotation's box is 80 by 40 and its appearance's 20 by 10; a `/Matrix`
    #     that turns it a quarter starts its path at another corner, and one that slants it
    #     moves two corners, so what was read of each shows in the path.
    def headers(name, forms, more=None):
        annots, objs = [], {10: stream_obj(b"<<", b"0 0 1 1 re f")}
        for i, (header, body) in enumerate(forms):
            objs[11 + i] = stream_obj(b"<< /Type /XObject /Subtype /Form " + header, body)
            annots.append(
                b"<< /Subtype /Stamp /Rect [100 %d 180 %d] /F 4 /AP << /N %d 0 R >> >>"
                % (100 + 60 * i, 140 + 60 * i, 11 + i)
            )
        objs.update(more or {})
        add(
            name,
            annots=b"[" + b" ".join(annots) + b"]",
            extra_objs=objs,
            page_extra=b"/Contents 10 0 R",
            page_count=1,
            kind="annots-flatten-display",
        )

    box = b"/BBox [0 0 20 10] "
    whole = b"0 0 20 10 re f"
    headers(
        "flatten-display-matrix-length-and-numbers",
        [
            (box + b"/Matrix [0 1 -1 0 0 0]", whole),
            (box + b"/Matrix [0 1 -1 0 0 0 9]", whole),
            (box + b"/Matrix [0 1 -1 0 0]", whole),
            (box + b"/Matrix [0 1 -1 0 /X 0]", whole),
            (box + b"/Matrix [0 1 -1 0 null 0]", whole),
            (box + b"/Matrix [1 0 2 1 0 0]", whole),
            (box + b"/Matrix [1 0 4294967298 1 0 0]", whole),
            (box + b"/Matrix 2", whole),
            (box + b"/Matrix << /A 1 >>", whole),
        ],
    )
    headers(
        "flatten-display-matrix-references",
        [
            (box + b"/Matrix 30 0 R", whole),
            (box + b"/Matrix 31 0 R", whole),
            (box + b"/Matrix [1 0 32 0 R 1 0 0]", whole),
            (box + b"/Matrix [1 0 33 0 R 1 0 0]", whole),
        ],
        more={30: b"[0 1 -1 0 0 0]", 31: b"30 0 R", 32: b"2", 33: b"32 0 R"},
    )
    half = b"0 0 10 5 re f"
    headers(
        "flatten-display-bbox-length-and-numbers",
        [
            (b"/BBox [0 5 20 10]", half),
            (b"/BBox [0 5 20 10 9]", half),
            (b"/BBox [0 5 20]", half),
            (b"/BBox [0 /X 20 10]", half),
            (b"/BBox [0 null 20 10]", half),
            (b"/BBox [20 10 0 5]", half),
            (b"/BBox [0 5 4294967296 10]", half),
            (b"/BBox 7", half),
            (b"/BBox [0 0 20 10]", half),
        ],
    )
    headers(
        "flatten-display-bbox-references",
        [
            (b"/BBox 30 0 R", half),
            (b"/BBox 31 0 R", half),
            (b"/BBox [0 32 0 R 20 10]", half),
            (b"/BBox [0 33 0 R 20 10]", half),
        ],
        more={30: b"[0 5 20 10]", 31: b"30 0 R", 32: b"5", 33: b"32 0 R"},
    )

    # 12. A number too large for a float, in an appearance's `/Matrix` and in its `/BBox`.
    #     PDFium keeps the infinity: the matrix places the appearance by NaNs, and the box
    #     has no width, so nothing shows either way. pdf-annots reads the number as 0, as
    #     pdf-gfx draws a form by it, so the first is placed turned and the second isn't
    #     placed (differ.tsv).
    huge = b"9" * 45 + b".0"
    headers(
        "flatten-display-header-not-finite",
        [
            (box + b"/Matrix [0 1 -1 0 " + huge + b" 0]", whole),
            (b"/BBox [0 5 " + huge + b" 10]", half),
        ],
    )

    # 13. An annotation's entries through references and of every type, as each
    #     getter PDFium reads it by takes them: /Subtype by `GetNameFor`, a name
    #     written in place; /F by `GetIntegerFor`, one reference, its 32 bits;
    #     /Rect by `GetRectFor`, exactly four numbers each by `GetFloatAt`;
    #     /Contents, /T and /NM by `GetUnicodeTextFor`, one reference, a
    #     string's or a name's text; /Border, /QuadPoints, /L, /Vertices and
    #     /InkList by `GetArrayFor`, one reference, each number by `GetFloatAt`
    #     (an /InkList path by `GetArrayAt`); /Annots by `GetArrayFor` and each
    #     element by `GetDirectObjectAt`, a plain dictionary. The annotation is
    #     object 5, what its entries name 6 on; object 9 is damaged.
    damaged = b">>"

    def entry(name, entries=b"", more=None, subtype=b"/Square", rect=b"[10 20 30 40]"):
        objs = {5: b"<< /Type /Annot /Subtype " + subtype + b" /Rect " + rect + b" " + entries + b" >>",
                9: damaged}
        objs.update(more or {})
        add("entry-" + name, annots=b"[5 0 R]", extra_objs=objs, page_count=1)

    entry("subtype-by-reference", subtype=b"6 0 R", more={6: b"/Text"})
    entry("subtype-chained", subtype=b"6 0 R", more={6: b"7 0 R", 7: b"/Text"})
    entry("subtype-string", subtype=b"(Text)")
    entry("subtype-null", subtype=b"null")
    entry("flags-by-reference", b"/F 6 0 R", {6: b"4"})
    entry("flags-chained", b"/F 6 0 R", {6: b"7 0 R", 7: b"4"})
    entry("flags-dangling", b"/F 8 0 R")
    entry("flags-damaged", b"/F 9 0 R")
    entry("flags-real", b"/F 4.9")
    entry("flags-real-past-i32", b"/F 3000000000.0")
    entry("flags-true", b"/F true")
    entry("flags-false", b"/F false")
    entry("flags-name", b"/F /Print")
    entry("flags-string", b"/F (4)")
    entry("flags-null", b"/F null")
    entry("flags-u32-max", b"/F 4294967295")
    entry("flags-past-32-bits", b"/F 4294967300")
    entry("rect-by-reference", rect=b"6 0 R", more={6: b"[10 20 30 40]"})
    entry("rect-chained", rect=b"6 0 R", more={6: b"7 0 R", 7: b"[10 20 30 40]"})
    entry("rect-five", rect=b"[10 20 30 40 50]")
    entry("rect-element-by-reference", rect=b"[10 6 0 R 30 40]", more={6: b"20"})
    entry("rect-element-chained", rect=b"[10 6 0 R 30 40]", more={6: b"7 0 R", 7: b"20"})
    entry("rect-element-name", rect=b"[10 /N 30 40]")
    entry("rect-element-null", rect=b"[10 null 30 40]")
    entry("rect-element-dangling", rect=b"[10 8 0 R 30 40]")
    entry("rect-null", rect=b"null")
    entry("rect-name", rect=b"/Rect")
    entry("contents-by-reference", b"/Contents 6 0 R", {6: b"(hi)"})
    entry("contents-chained", b"/Contents 6 0 R", {6: b"7 0 R", 7: b"(hi)"})
    entry("contents-name", b"/Contents /hi")
    entry("contents-name-high-bytes", b"/Contents /Caf#E9")
    entry("contents-number", b"/Contents 42")
    entry("contents-null", b"/Contents null")
    entry("author-and-name-by-reference", b"/T 6 0 R /NM 7 0 R", {6: b"(me)", 7: b"(n1)"})
    entry("author-and-name-chained", b"/T 6 0 R /NM 7 0 R", {6: b"8 0 R", 7: b"8 0 R", 8: b"(me)"})
    entry("author-and-name-names", b"/T /me /NM /n1")
    entry("border-by-reference", b"/Border 6 0 R", {6: b"[0 0 3]"})
    entry("border-chained", b"/Border 6 0 R", {6: b"7 0 R", 7: b"[0 0 3]"})
    entry("border-element-by-reference", b"/Border [0 0 6 0 R]", {6: b"3"})
    entry("border-element-chained", b"/Border [0 0 6 0 R]", {6: b"7 0 R", 7: b"3"})
    entry("border-element-name", b"/Border [0 0 /W]")
    entry("border-element-null", b"/Border [0 null 2]")
    entry("border-dangling", b"/Border 8 0 R")
    quads = b"[72 720 200 720 72 700 200 700]"
    entry("quadpoints-by-reference", subtype=b"/Highlight", entries=b"/QuadPoints 6 0 R", more={6: quads})
    entry("quadpoints-chained", subtype=b"/Highlight", entries=b"/QuadPoints 6 0 R",
          more={6: b"7 0 R", 7: quads})
    entry("quadpoints-element-by-reference", subtype=b"/Highlight",
          entries=b"/QuadPoints [72 720 200 6 0 R 72 700 200 700]", more={6: b"720"})
    entry("quadpoints-element-chained", subtype=b"/Highlight",
          entries=b"/QuadPoints [72 720 200 6 0 R 72 700 200 700]", more={6: b"7 0 R", 7: b"720"})
    entry("quadpoints-element-name", subtype=b"/Highlight",
          entries=b"/QuadPoints [72 720 200 /Y 72 700 200 700]")
    entry("quadpoints-nine", subtype=b"/Highlight", entries=b"/QuadPoints [72 720 200 720 72 700 200 700 5]")
    line = b"[15 25 105 75]"
    entry("line-by-reference", b"/L 6 0 R", {6: line}, subtype=b"/Line")
    entry("line-chained", b"/L 6 0 R", {6: b"7 0 R", 7: line}, subtype=b"/Line")
    entry("line-five", b"/L [15 25 105 75 9]", subtype=b"/Line")
    entry("line-three", b"/L [15 25 105]", subtype=b"/Line")
    entry("line-element-by-reference", b"/L [15 6 0 R 105 75]", {6: b"25"}, subtype=b"/Line")
    entry("line-element-chained", b"/L [15 6 0 R 105 75]", {6: b"7 0 R", 7: b"25"}, subtype=b"/Line")
    entry("line-element-name", b"/L [15 /Y 105 75]", subtype=b"/Line")
    verts = b"[10 10 90 10 50 85]"
    entry("vertices-by-reference", b"/Vertices 6 0 R", {6: verts}, subtype=b"/Polygon")
    entry("vertices-chained", b"/Vertices 6 0 R", {6: b"7 0 R", 7: verts}, subtype=b"/Polygon")
    entry("vertices-odd", b"/Vertices [10 10 90 10 50]", subtype=b"/Polygon")
    entry("vertices-element-name", b"/Vertices [10 10 /X 10 50 85]", subtype=b"/Polygon")
    entry("vertices-element-chained", b"/Vertices [10 10 6 0 R 10 50 85]", {6: b"7 0 R", 7: b"90"},
          subtype=b"/Polygon")
    entry("inklist-by-reference", b"/InkList 6 0 R", {6: b"[[10 10 20 25]]"}, subtype=b"/Ink")
    entry("inklist-chained", b"/InkList 6 0 R", {6: b"7 0 R", 7: b"[[10 10 20 25]]"}, subtype=b"/Ink")
    entry("inklist-path-by-reference", b"/InkList [6 0 R]", {6: b"[10 10 20 25]"}, subtype=b"/Ink")
    entry("inklist-path-chained", b"/InkList [6 0 R]", {6: b"7 0 R", 7: b"[10 10 20 25]"}, subtype=b"/Ink")
    entry("inklist-path-element-name", b"/InkList [[10 10 /X 25]]", subtype=b"/Ink")
    square = b"<< /Type /Annot /Subtype /Square /Rect [10 20 30 40] /F 4 >>"
    add("entry-annots-by-reference", annots=b"6 0 R", extra_objs={6: b"[5 0 R]", 5: square}, page_count=1)
    add("entry-annots-chained", annots=b"6 0 R", extra_objs={6: b"7 0 R", 7: b"[5 0 R]", 5: square},
        page_count=1)
    add("entry-annots-element-chained", annots=b"[6 0 R]", extra_objs={6: b"5 0 R", 5: square}, page_count=1)
    add("entry-annots-element-stream", annots=b"[5 0 R]",
        extra_objs={5: stream_obj(b"<< /Type /Annot /Subtype /Square /Rect [10 20 30 40]", b"")},
        page_count=1)
    add("entry-annots-null", annots=b"null", page_count=1)

    # 14. An appearance found through references and of every type, as PDFium's
    #     flattening finds it: /AP by `GetDictFor` (two references, a stream's
    #     dictionary), its /N by `GetDirectObjectFor` (one), a state of it by
    #     `GetStreamFor` (one), and /AS by `GetByteStringFor` (one reference, a
    #     name's or a string's bytes). Each annotation's box is 80 by 40, its
    #     appearance's 20 by 10.
    def appearances(name, annots, more):
        objs = {10: stream_obj(b"<<", b"0 0 1 1 re f"),
                11: stream_obj(b"<< /Type /XObject /Subtype /Form /BBox [0 0 20 10]", b"0 0 20 10 re f"),
                12: stream_obj(b"<< /Type /XObject /Subtype /Form /BBox [0 0 20 10]", b"0 0 10 5 re f")}
        objs.update(more)
        stamps = [b"<< /Subtype /Stamp /Rect [100 %d 180 %d] /F 4 " % (100 + 60 * i, 140 + 60 * i) + a + b" >>"
                  for i, a in enumerate(annots)]
        add(name, annots=b"[" + b" ".join(stamps) + b"]", extra_objs=objs, page_extra=b"/Contents 10 0 R",
            page_count=1, kind="annots-flatten-display")

    appearances(
        "flatten-display-ap-references",
        [b"/AP 20 0 R", b"/AP 21 0 R", b"/AP 23 0 R", b"/AP << /N 24 0 R >>", b"/AP << /N 25 0 R >>"],
        {20: b"<< /N 11 0 R >>", 21: b"22 0 R", 22: b"<< /N 11 0 R >>", 23: b"21 0 R",
         24: b"11 0 R", 25: b"24 0 R"},
    )
    appearances(
        "flatten-display-ap-states",
        [b"/AS /On /AP << /N << /On 12 0 R /Off 11 0 R >> >>",
         b"/AS (On) /AP << /N << /On 12 0 R /Off 11 0 R >> >>",
         b"/AS 30 0 R /AP << /N << /On 12 0 R /Off 11 0 R >> >>",
         b"/AS /On /AP << /N << /On 31 0 R /Off 11 0 R >> >>",
         b"/AS /On /AP << /N << /On 32 0 R /Off 11 0 R >> >>",
         b"/AS /On /AP << /N 33 0 R >>"],
        {30: b"/On", 31: b"12 0 R", 32: b"31 0 R", 33: b"<< /On 12 0 R /Off 11 0 R >>"},
    )
    appearances(
        "flatten-display-ap-types",
        [b"/AP << /N 11 0 R >> /F 40 0 R", b"/AP << /N 11 0 R >> /F 41 0 R", b"/AP 42 0 R",
         b"/AP << /N 11 0 R >> /F 2.5", b"/AP << /N [11 0 R] >>"],
        {40: b"2", 41: b"43 0 R", 43: b"2",
         42: stream_obj(b"<< /N 11 0 R", b"")},
    )

    # A state dictionary with no /AS, or an empty one, by what /V or the
    # /Parent's /V names. PDFium shows the state it names, else `Off`
    # (`GetAnnotAPInternal`), but flattens the first state by name, `Off`
    # where there's one. The `Off` appearance is 20 by 10, the other 40 by
    # 20 and half filled, so which was drawn is told by the shape.
    objs = {10: stream_obj(b"<<", b"0 0 1 1 re f"),
            11: stream_obj(b"<< /Type /XObject /Subtype /Form /BBox [0 0 20 10]", b"0 0 20 10 re f"),
            12: stream_obj(b"<< /Type /XObject /Subtype /Form /BBox [0 0 40 20]", b"0 0 20 20 re f"),
            31: b"<< /V /Yes >>"}
    for shape, entries in [
        ("v-null", b"/V /Yes /AP << /N << /Yes null /Off 11 0 R >> >>"),
        ("v-stream", b"/V /Yes /AP << /N << /Yes 12 0 R /Off 11 0 R >> >>"),
        ("v-dangling", b"/V /Yes /AP << /N << /Yes 99 0 R /Off 11 0 R >> >>"),
        ("v-number", b"/V /Yes /AP << /N << /Yes 4 /Off 11 0 R >> >>"),
        ("v-no-state", b"/V /Nope /AP << /N << /Yes 12 0 R /Off 11 0 R >> >>"),
        ("no-v", b"/AP << /N << /Yes 12 0 R /Off 11 0 R >> >>"),
        ("no-off", b"/AP << /N << /Yes 12 0 R >> >>"),
        ("parent-v", b"/Parent 31 0 R /AP << /N << /Yes 12 0 R /Off 11 0 R >> >>"),
        ("empty", b"/AS () /V /Yes /AP << /N << /Yes 12 0 R /Off 11 0 R >> >>"),
    ]:
        add("flatten-display-ap-no-as-" + shape,
            annots=b"[<< /Subtype /Widget /Rect [100 100 180 140] /F 4 " + entries + b" >>]",
            extra_objs=objs, page_extra=b"/Contents 10 0 R", page_count=1, kind="annots-flatten-display")

    # 15. /Subtype as FPDFPage_Flatten reads it, by `GetByteStringFor`: one
    #     reference, and a string's bytes, so a pop-up written as a string or
    #     through a reference is passed over as one written as a name is,
    #     where `FPDFAnnot_GetSubtype`'s `GetNameFor` reads none of them
    #     (entry-subtype-*). A stamp written as a string is drawn.
    objs = {10: stream_obj(b"<<", b"0 0 1 1 re f"),
            11: stream_obj(b"<< /Type /XObject /Subtype /Form /BBox [0 0 20 10]", b"0 0 20 10 re f"),
            30: b"/Popup", 31: b"32 0 R", 32: b"/Popup"}
    subtypes = [b"/Popup", b"(Popup)", b"30 0 R", b"31 0 R", b"(Stamp)"]
    annots = [b"<< /Subtype " + st + b" /Rect [100 %d 180 %d] /F 4 /AP << /N 11 0 R >> >>"
              % (100 + 60 * i, 140 + 60 * i) for i, st in enumerate(subtypes)]
    add("flatten-display-subtype-popup", annots=b"[" + b" ".join(annots) + b"]", extra_objs=objs,
        page_extra=b"/Contents 10 0 R", page_count=1, kind="annots-flatten-display")

    return list(ROWS)
