"""pdf-semantics' PDFium cases: page trees as PDFium walks them, by the kind
pdfium-oracle's README describes: a whole file, asked for its count and each
page's size and turns. A page's width is its object's number, so an answer
names the pages it found. Every case's bytes are written here, from literals;
pdfium-oracle's `cases` writes them into cases/ and cases.tsv."""


def build(objects, info=None):
    """A file of `objects`, {number: its body}, with a cross-reference table,
    its catalog object 1, and its trailer's /Info object `info` where there
    is one."""
    out = bytearray(b"%PDF-1.7\n")
    offsets = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += b"%d 0 obj\n" % number + objects[number] + b"\nendobj\n"
    xref = len(out)
    top = max(objects) + 1
    out += b"xref\n0 %d\n0000000000 65535 f \n" % top
    for number in range(1, top):
        if number in offsets:
            out += b"%010d 00000 n \n" % offsets[number]
        else:
            out += b"0000000000 00000 f \n"
    extra = b"" if info is None else b" /Info %d 0 R" % info
    out += b"trailer\n<< /Size %d /Root 1 0 R%s >>\nstartxref\n%d\n%%%%EOF\n" % (top, extra, xref)
    return bytes(out)


CATALOG = b"<< /Type /Catalog /Pages 2 0 R >>"


def page(number, parent=2, more=b""):
    """A page whose width is its number."""
    return b"<< /Type /Page /Parent %d 0 R /MediaBox [0 0 %d 200]%s >>" % (parent, number, more)


def bare(parent=2, more=b""):
    """A page with no box of its own."""
    return b"<< /Type /Page /Parent %d 0 R%s >>" % (parent, more)


def tree(root, **more):
    """A file whose root is `root`, with pages 3, 4 and 5."""
    objects = {1: CATALOG, 2: root, 3: page(3), 4: page(4), 5: page(5)}
    objects.update({int(k[1:]): v for k, v in more.items()})
    return objects


def one(kid, root_keys=b"", **more):
    """A file whose root lists object 3 alone, `kid`."""
    objects = {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 " + root_keys + b">>", 3: kid}
    objects.update({int(k[1:]): v for k, v in more.items()})
    return objects


def deep(levels):
    """A chain of `levels` nodes from the root down, each listing the next and
    naming no /Parent, and a page under the last."""
    objects = {1: CATALOG}
    number = 2
    for _ in range(levels):
        objects[number] = b"<< /Type /Pages /Kids [%d 0 R] /Count 1 >>" % (number + 1)
        number += 1
    objects[number] = b"<< /Type /Page /MediaBox [0 0 3 200] >>"
    return objects


def deep_past_the_count(levels):
    """A page, then a chain of `levels` nodes with no page under them, under a
    root with no /Count."""
    objects = {1: CATALOG, 2: b"<< /Kids [3 0 R 4 0 R] >>", 3: page(3)}
    number = 4
    for _ in range(levels):
        objects[number] = b"<< /Kids [%d 0 R] >>" % (number + 1)
        number += 1
    objects[number] = b"<< /Kids [] >>"
    return objects


def linearized():
    """A file whose first object is a linearization header naming two pages,
    where its tree lists three: a document opened whole doesn't read it."""
    objects = [
        (9, b"<< /Linearized 1 /L @@@@@@@@@@ /H [ 0 0 ] /O 3 /E 0 /N 2 /T ########## >>"),
        (1, CATALOG),
        (2, b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>"),
        (3, page(3)),
        (4, page(4)),
        (5, page(5)),
    ]
    out = bytearray(b"%PDF-1.7\n")
    offsets = {}
    for number, body in objects:
        offsets[number] = len(out)
        out += b"%d 0 obj\n" % number + body + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 10\n0000000000 65535 f \n"
    for number in range(1, 10):
        if number in offsets:
            out += b"%010d 00000 n \n" % offsets[number]
        else:
            out += b"0000000000 00000 f \n"
    out += b"trailer\n<< /Size 10 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % xref
    out = bytes(out).replace(b"##########", b"%010d" % xref)
    return out.replace(b"@@@@@@@@@@", b"%010d" % len(out))


def written(count, fanout):
    """A file of `count` pages, objects 2 on, under a tree laid out as the
    crate's writer lays one out under nodes of `fanout` kids: every page at
    one depth, under as few levels of nodes as hold them, each node's kids
    as even as they can be, the first ones a page more. Its nodes are
    numbered from `count + 2` in the order the writer asks for their
    numbers, the root first and each node before those under it, and each
    is /Type /Pages, /Parent but the root, /Kids and /Count, in that order."""
    height, reach = 1, fanout
    while reach < count:
        height += 1
        reach *= fanout
    nodes = []  # [parent, kids, count], a kid ("node", place) or ("page", position)
    leaf = [None] * count

    def build(first, length, height, parent):
        me = len(nodes)
        nodes.append([parent, [], length])
        if height == 1:
            kids = [("page", p) for p in range(first, first + length)]
            for p in range(first, first + length):
                leaf[p] = me
        else:
            under = fanout ** (height - 1)
            groups = max(-(-length // under), 1)
            size, more = divmod(length, groups)
            kids, at = [], 0
            for g in range(groups):
                part = size + (1 if g < more else 0)
                kids.append(("node", build(first + at, part, height - 1, me)))
                at += part
        nodes[me][1] = kids
        return me

    build(0, count, height, None)

    def number(kid):
        kind, at = kid
        return count + 2 + at if kind == "node" else 2 + at

    objects = {1: b"<< /Type /Catalog /Pages %d 0 R >>" % number(("node", 0))}
    for p in range(count):
        objects[2 + p] = page(2 + p, number(("node", leaf[p])))
    for at, (parent, kids, length) in enumerate(nodes):
        up = b"" if parent is None else b" /Parent %d 0 R" % number(("node", parent))
        listed = b" ".join(b"%d 0 R" % number(kid) for kid in kids)
        objects[number(("node", at))] = b"<< /Type /Pages%s /Kids [%s] /Count %d >>" % (up, listed, length)
    return objects


ALL = b"/Type /Pages /Kids [3 0 R 4 0 R 5 0 R]"
FOO = b"<< /Type /Foo /Parent 2 0 R /MediaBox [0 0 3 200] >>"
BOX = b"/MediaBox [0 0 21 22]"
ROOT_BOX = b"/MediaBox [0 0 2 200]"
SIX = b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R 4 0 R] "

CASES = {
    "plain": tree(b"<< " + ALL + b" /Count 3 >>"),
    # The root's /Count: what PDFium counts by, and what it doesn't.
    "count-2": tree(b"<< " + ALL + b" /Count 2 >>"),
    "count-real": tree(b"<< " + ALL + b" /Count 2.9 >>"),
    "count-past-the-tree": tree(b"<< " + ALL + b" /Count 5 >>"),
    "count-0": tree(b"<< " + ALL + b" /Count 0 >>"),
    "count-negative": tree(b"<< " + ALL + b" /Count -1 >>"),
    "count-string": tree(b"<< " + ALL + b" /Count (2) >>"),
    "count-at-the-page-cap": tree(b"<< " + ALL + b" /Count 1048575 >>"),
    "count-under-the-page-cap": tree(b"<< " + ALL + b" /Count 1048574 >>"),
    "count-none": tree(b"<< " + ALL + b" >>"),
    "count-reference": tree(b"<< " + ALL + b" /Count 9 0 R >>", o9=b"1"),
    # As GetIntegerFor reads a /Count: true is 1, a real is cut through a
    # float, and an integer past 32 bits is 0.
    "count-true": tree(b"<< " + ALL + b" /Count true >>"),
    "count-real-rounded-up": tree(b"<< " + ALL + b" /Count 1.9999999999 >>"),
    "count-past-32-bits": tree(b"<< " + ALL + b" /Count 4294967298 >>"),
    "count-reference-chain": tree(b"<< " + ALL + b" /Count 9 0 R >>", o9=b"10 0 R", o10=b"1"),
    "count-reference-to-nothing": tree(b"<< " + ALL + b" /Count 88 0 R >>"),
    "count-null": tree(b"<< " + ALL + b" /Count null >>"),
    # A kid written in place.
    "kid-direct-page": tree(b"<< /Type /Pages /Kids [3 0 R << /Type /Page /MediaBox [0 0 777 200] >> 5 0 R] /Count 3 >>"),
    "kid-direct-page-no-count": tree(b"<< /Type /Pages /Kids [3 0 R << /Type /Page /MediaBox [0 0 777 200] >> 5 0 R] >>"),
    "kid-direct-node": tree(b"<< /Type /Pages /Kids [3 0 R << /Kids [4 0 R] /Count 1 >> 5 0 R] /Count 3 >>"),
    "kid-direct-node-no-count": tree(b"<< /Type /Pages /Kids [3 0 R << /Kids [4 0 R 5 0 R] >> 5 0 R] >>"),
    "kid-direct-other-type": tree(b"<< /Type /Pages /Kids [3 0 R << /Type /Foo /MediaBox [0 0 777 200] >> 5 0 R] /Count 3 >>"),
    "kid-direct-parent-box": {1: CATALOG, 2: b"<< /Type /Pages /Kids [<< /Type /Page /Parent 2 0 R >>] /Count 1 " + BOX + b" >>"},
    "kid-direct-node-inherits-nothing": {1: CATALOG, 2: b"<< /Type /Pages /Kids [<< /Kids [3 0 R] /Count 1 /MediaBox [0 0 41 42] >>] /Count 1 >>", 3: b"<< /Type /Page >>"},
    "kid-direct-no-type": tree(b"<< /Type /Pages /Kids [3 0 R << /MediaBox [0 0 777 200] >> 5 0 R] /Count 3 >>"),
    # A kid that names no dictionary: counted out, but its place taken.
    "kid-names-an-integer": tree(b"<< /Type /Pages /Kids [3 0 R 9 0 R 5 0 R] /Count 3 >>", o9=b"1"),
    "kid-names-an-integer-no-count": tree(b"<< /Type /Pages /Kids [3 0 R 9 0 R 5 0 R] >>", o9=b"1"),
    "kid-names-nothing": tree(b"<< /Type /Pages /Kids [3 0 R 88 0 R 5 0 R] /Count 3 >>"),
    "kid-names-nothing-no-count": tree(b"<< /Type /Pages /Kids [3 0 R 88 0 R 5 0 R] >>"),
    "kid-names-null": tree(b"<< /Type /Pages /Kids [3 0 R 9 0 R 5 0 R] /Count 3 >>", o9=b"null"),
    "kid-null": tree(b"<< /Type /Pages /Kids [3 0 R null 5 0 R] /Count 3 >>"),
    "kid-null-no-count": tree(b"<< /Type /Pages /Kids [3 0 R null 5 0 R] >>"),
    "kid-integer": tree(b"<< /Type /Pages /Kids [3 0 R 7 5 0 R] /Count 3 >>"),
    "kid-name": tree(b"<< /Type /Pages /Kids [3 0 R /Page 5 0 R] /Count 3 >>"),
    "kid-by-a-chain": {1: CATALOG, 2: b"<< /Type /Pages /Kids [9 0 R] /Count 1 >>", 9: b"3 0 R", 3: page(3)},
    "kid-by-a-chain-in-the-middle": tree(b"<< /Type /Pages /Kids [3 0 R 9 0 R 5 0 R] /Count 3 >>", o9=b"4 0 R"),
    "kid-by-a-chain-no-count": tree(b"<< /Type /Pages /Kids [3 0 R 9 0 R 5 0 R] >>", o9=b"4 0 R"),
    # A reference by a wrong generation.
    "kid-wrong-generation": tree(b"<< /Type /Pages /Kids [3 5 R 4 0 R 5 0 R] /Count 3 >>"),
    "kid-wrong-generation-no-count": tree(b"<< /Type /Pages /Kids [3 5 R 4 0 R 5 0 R] >>"),
    # A leaf's /Type.
    "leaf-type-foo": one(b"<< /Type /Foo /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-type-page": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-type-pages": one(b"<< /Type /Pages /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-type-string": one(b"<< /Type (Page) /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-type-template": one(b"<< /Type /Template /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-type-reference-to-pages": one(b"<< /Type 9 0 R /Parent 2 0 R /MediaBox [0 0 3 200] >>", o9=b"/Pages"),
    "leaf-type-reference-to-page": one(b"<< /Type 9 0 R /Parent 2 0 R /MediaBox [0 0 3 200] >>", o9=b"/Page"),
    "leaf-type-null": one(b"<< /Type null /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-no-type": one(b"<< /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    "leaf-no-type-under-no-count": {1: CATALOG, 2: b"<< /Kids [3 0 R] >>", 3: b"<< /MediaBox [0 0 3 200] >>"},
    "leaf-other-type-in-the-middle": tree(b"<< " + ALL + b" /Count 3 >>", o4=b"<< /Type /Foo /Parent 2 0 R /MediaBox [0 0 4 200] >>"),
    "leaf-other-type-in-the-middle-no-count": tree(b"<< " + ALL + b" >>", o4=b"<< /Type /Foo /Parent 2 0 R /MediaBox [0 0 4 200] >>"),
    "leaf-other-type-listed-twice": tree(b"<< /Type /Pages /Kids [4 0 R 3 0 R 4 0 R] /Count 3 >>", o4=b"<< /Type /Foo /Parent 2 0 R /MediaBox [0 0 4 200] >>"),
    "leaf-stream": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /Length 1 >>\nstream\nx\nendstream"),
    "leaf-type-by-a-chain": one(b"<< /Type 9 0 R /Parent 2 0 R /MediaBox [0 0 3 200] >>", o9=b"10 0 R", o10=b"/Page"),
    "leaf-type-names-nothing": one(b"<< /Type 88 0 R /Parent 2 0 R /MediaBox [0 0 3 200] >>"),
    # With no root /Count, what the count's walk finds a page is one, whatever
    # its /Type but /Pages, and only that.
    "no-count-leaf-other-type": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: FOO, 5: page(5)},
    "no-count-leaf-string-type": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type (Pages) /MediaBox [0 0 3 200] >>", 5: page(5)},
    "no-count-leaf-null-type": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type null /MediaBox [0 0 3 200] >>", 5: page(5)},
    "no-count-leaf-type-by-reference": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type 9 0 R /MediaBox [0 0 3 200] >>", 5: page(5), 9: b"/Pages"},
    "no-count-leaf-type-pages-alone": {1: CATALOG, 2: b"<< /Kids [3 0 R] >>", 3: b"<< /Type /Pages /MediaBox [0 0 3 200] >>"},
    "no-count-leaf-type-pages-first": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type /Pages /MediaBox [0 0 3 200] >>", 5: page(5)},
    "no-count-root-count-0-leaf-other-type": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] /Count 0 >>", 3: FOO, 5: page(5)},
    "no-count-direct-leaf-other-type": {1: CATALOG, 2: b"<< /Kids [<< /Type /Foo /MediaBox [0 0 3 200] >> 4 0 R] >>", 4: page(4)},
    "no-count-node-counted-leaf-other-type": {1: CATALOG, 2: b"<< /Kids [6 0 R] >>", 6: b"<< /Kids [3 0 R] /Count 1 >>", 3: FOO},
    "no-count-node-uncounted-leaf-other-type": {1: CATALOG, 2: b"<< /Kids [6 0 R] >>", 6: b"<< /Kids [3 0 R] >>", 3: FOO},
    "count-node-uncounted-leaf-other-type": {1: CATALOG, 2: b"<< /Kids [6 0 R] /Count 1 >>", 6: b"<< /Kids [3 0 R] >>", 3: FOO},
    "no-count-leaf-under-a-counted-and-an-uncounted-node": {1: CATALOG, 2: b"<< /Kids [6 0 R 7 0 R] >>", 6: b"<< /Kids [3 0 R] /Count 1 >>", 7: b"<< /Kids [3 0 R] >>", 3: FOO},
    "no-count-leaf-other-type-listed-twice": {1: CATALOG, 2: b"<< /Kids [3 0 R 3 0 R] >>", 3: FOO},
    "no-count-type-page-kids-empty": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type /Page /Kids [] /MediaBox [0 0 3 200] >>", 5: page(5)},
    "no-count-type-page-kids-twice": {1: CATALOG, 2: b"<< /Kids [3 0 R] >>", 3: b"<< /Type /Page /Kids [4 0 R 4 0 R] >>", 4: page(4)},
    "no-count-type-page-kids-counted": {1: CATALOG, 2: b"<< /Kids [3 0 R] >>", 3: b"<< /Type /Page /Kids [4 0 R 4 0 R] /Count 9 >>", 4: page(4)},
    "no-count-other-type-kids-empty": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type /Foo /Kids [] /MediaBox [0 0 3 200] >>", 5: page(5)},
    "no-count-no-type-kids-empty": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Kids [] /MediaBox [0 0 3 200] >>", 5: page(5)},
    "no-count-type-page-by-reference-kids-empty": {1: CATALOG, 2: b"<< /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type 9 0 R /Kids [] /MediaBox [0 0 3 200] >>", 5: page(5), 9: b"/Page"},
    "no-count-stream-with-kids": {1: CATALOG, 2: b"<< /Kids [3 0 R] >>", 3: b"<< /Kids [4 0 R] /Length 1 >>\nstream\nx\nendstream", 4: page(4)},
    # A kid with /Kids is a node, whatever its /Type.
    "node-type-page": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: b"<< /Type /Page /Parent 2 0 R /Kids [4 0 R] /Count 1 >>", 4: page(4, 3)},
    "node-kids-null": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>", 3: b"<< /Type /Page /Parent 2 0 R /Kids null /MediaBox [0 0 3 200] >>", 5: page(5)},
    "node-kids-empty": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>", 3: b"<< /Type /Pages /Parent 2 0 R /Kids [] >>", 5: page(5)},
    "node-kids-empty-no-count": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type /Pages /Parent 2 0 R /Kids [] >>", 5: page(5)},
    "node-kids-not-an-array": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>", 3: b"<< /Type /Pages /Parent 2 0 R /Kids 7 >>", 5: page(5)},
    "node-kids-not-an-array-last": {1: CATALOG, 2: b"<< /Type /Pages /Kids [5 0 R 3 0 R] /Count 2 >>", 3: b"<< /Type /Page /Parent 2 0 R /Kids 7 /MediaBox [0 0 3 200] >>", 5: page(5)},
    "node-kids-reference-to-nothing": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>", 3: b"<< /Type /Page /Parent 2 0 R /Kids 88 0 R /MediaBox [0 0 3 200] >>", 5: page(5)},
    "node-kids-by-reference": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: b"<< /Type /Pages /Parent 2 0 R /Kids 9 0 R >>", 9: b"[3 0 R 4 0 R]", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    "node-listed-twice": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 6 0 R] >>", 6: b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 >>", 3: page(3, 6)},
    "page-listed-twice": tree(b"<< /Type /Pages /Kids [3 0 R 4 0 R 3 0 R] /Count 3 >>"),
    "node-stream": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R] /Count 1 >>", 6: b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /Length 1 >>\nstream\nx\nendstream", 3: page(3, 6)},
    # A node's /Count, under a root that has one.
    "node-count-low": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] /Count 3 >>", 6: SIX + b"/Count 1 >>", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    "node-count-high": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] /Count 3 >>", 6: b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 2 >>", 3: page(3, 6), 5: page(5)},
    "node-count-none": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] /Count 3 >>", 6: SIX + b">>", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    # And under a root that hasn't: the node's trusted.
    "no-count-node-count-high": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 5 >>", 3: page(3, 6), 5: page(5)},
    "no-count-node-count-0": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 0 >>", 3: page(3, 6), 5: page(5)},
    "no-count-node-count-none": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: SIX + b">>", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    "no-count-node-count-low": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: SIX + b"/Count 1 >>", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    "no-count-node-count-real": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: SIX + b"/Count 1.9 >>", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    "no-count-node-count-reference": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 5 0 R] >>", 6: SIX + b"/Count 9 0 R >>", 9: b"1", 3: page(3, 6), 4: page(4, 6), 5: page(5)},
    "no-count-node-listed-twice": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 6 0 R] >>", 6: SIX + b">>", 3: page(3, 6), 4: page(4, 6)},
    "no-count-at-the-page-cap": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R] >>", 6: SIX + b"/Count 1048574 >>", 3: page(3, 6), 4: page(4, 6)},
    "no-count-past-the-page-cap": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 7 0 R] >>", 6: SIX + b"/Count 1048574 >>", 7: SIX + b"/Count 1048574 >>", 3: page(3, 6), 4: page(4, 6)},
    # The root.
    "root-page": {1: CATALOG, 2: b"<< /Type /Page /MediaBox [0 0 2 200] >>"},
    "root-page-with-count": {1: CATALOG, 2: b"<< /Type /Page /MediaBox [0 0 2 200] /Count 5 >>"},
    "root-no-type-no-kids": {1: CATALOG, 2: b"<< /MediaBox [0 0 2 200] >>"},
    "root-other-type-no-kids": {1: CATALOG, 2: b"<< /Type /Foo /MediaBox [0 0 2 200] >>"},
    "root-pages-no-kids": {1: CATALOG, 2: b"<< /Type /Pages /MediaBox [0 0 2 200] >>"},
    "root-type-by-reference-to-pages": {1: CATALOG, 2: b"<< /Type 9 0 R /MediaBox [0 0 2 200] >>", 9: b"/Pages"},
    "root-type-string": {1: CATALOG, 2: b"<< /Type (Pages) /MediaBox [0 0 2 200] >>"},
    "root-type-null": {1: CATALOG, 2: b"<< /Type null /MediaBox [0 0 2 200] >>"},
    "root-is-the-catalog": {1: b"<< /Type /Catalog /Pages 1 0 R /MediaBox [0 0 2 200] >>"},
    "root-page-with-kids": {1: CATALOG, 2: b"<< /Type /Page /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "root-no-type-with-kids": {1: CATALOG, 2: b"<< /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "root-kids-empty": {1: CATALOG, 2: b"<< /Type /Pages /Kids [] /Count 0 >>"},
    "root-kids-empty-count-2": {1: CATALOG, 2: b"<< /Type /Pages /Kids [] /Count 2 >>"},
    "root-kids-not-an-array": {1: CATALOG, 2: b"<< /Type /Pages /Kids 3 /Count 1 >>"},
    "root-kids-not-an-array-no-count": {1: CATALOG, 2: b"<< /Type /Pages /Kids 3 >>"},
    "root-kids-null": {1: CATALOG, 2: b"<< /Type /Pages /Kids null >>"},
    "root-kids-by-reference": tree(b"<< /Type /Pages /Kids 9 0 R /Count 3 >>", o9=b"[3 0 R 4 0 R 5 0 R]"),
    "root-kids-by-a-chain": tree(b"<< /Type /Pages /Kids 9 0 R /Count 3 >>", o9=b"10 0 R", o10=b"[3 0 R 4 0 R 5 0 R]"),
    "root-kids-by-a-chain-no-count": tree(b"<< /Type /Pages /Kids 9 0 R >>", o9=b"10 0 R", o10=b"[3 0 R 4 0 R 5 0 R]"),
    # A root of /Type /Page, the name as written, whose /Kids doesn't come to an
    # array: page 0, under the count it's given, however /Kids is written.
    "root-page-kids-a-string": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 1 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-count-3": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 3 " + ROOT_BOX + b" >>"},
    "root-page-kids-null": {1: CATALOG, 2: b"<< /Type /Page /Kids null /Count 1 " + ROOT_BOX + b" >>"},
    "root-page-kids-null-count-3": {1: CATALOG, 2: b"<< /Type /Page /Kids null /Count 3 " + ROOT_BOX + b" >>"},
    "root-page-kids-names-nothing": {1: CATALOG, 2: b"<< /Type /Page /Kids 88 0 R /Count 1 " + ROOT_BOX + b" >>"},
    "root-page-kids-names-nothing-count-3": {1: CATALOG, 2: b"<< /Type /Page /Kids 88 0 R /Count 3 " + ROOT_BOX + b" >>"},
    "root-page-kids-names-an-integer": {1: CATALOG, 2: b"<< /Type /Page /Kids 9 0 R /Count 1 " + ROOT_BOX + b" >>", 9: b"7"},
    "root-page-kids-names-an-integer-count-3": {1: CATALOG, 2: b"<< /Type /Page /Kids 9 0 R /Count 3 " + ROOT_BOX + b" >>", 9: b"7"},
    "root-page-kids-by-a-chain": tree(b"<< /Type /Page /Kids 9 0 R /Count 1 " + ROOT_BOX + b" >>", o9=b"10 0 R", o10=b"[3 0 R]"),
    "root-page-kids-by-a-chain-count-3": tree(b"<< /Type /Page /Kids 9 0 R /Count 3 " + ROOT_BOX + b" >>", o9=b"10 0 R", o10=b"[3 0 R]"),
    "root-page-kids-names-itself": {1: CATALOG, 2: b"<< /Type /Page /Kids 2 0 R /Count 1 " + ROOT_BOX + b" >>"},
    # As a count is one PDFium goes by.
    "root-page-kids-a-string-count-real": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 2.5 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-count-by-reference": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 9 0 R " + ROOT_BOX + b" >>", 9: b"2"},
    "root-page-kids-a-string-count-under-the-page-cap": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 1048574 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-no-count": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-count-0": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 0 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-count-negative": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count -1 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-count-at-the-page-cap": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 1048575 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-count-by-a-chain": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 9 0 R " + ROOT_BOX + b" >>", 9: b"10 0 R", 10: b"2"},
    # However the root is reached, and it's a page as any other.
    "root-page-kids-a-string-in-place": {1: b"<< /Type /Catalog /Pages << /Type /Page /Kids (x) /Count 3 " + ROOT_BOX + b" >> >>"},
    "root-page-kids-a-string-by-a-chain-from-the-catalog": {1: b"<< /Type /Catalog /Pages 9 0 R >>", 9: b"2 0 R", 2: b"<< /Type /Page /Kids (x) /Count 3 " + ROOT_BOX + b" >>"},
    "root-page-kids-a-string-stream": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 3 " + ROOT_BOX + b" /Length 1 >>\nstream\nx\nendstream"},
    "root-page-kids-a-string-inherits": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 3 /Parent 9 0 R >>", 9: b"<< /MediaBox [0 0 41 42] /Rotate 90 >>"},
    "root-page-kids-a-string-crop-and-rotate": {1: CATALOG, 2: b"<< /Type /Page /Kids (x) /Count 3 " + ROOT_BOX + b" /CropBox [0 0 1 100] /Rotate 180 >>"},
    # Any other /Type there, even one that reads as /Page, loads none: no pages.
    "root-no-type-kids-a-string": {1: CATALOG, 2: b"<< /Kids (x) /Count 1 " + ROOT_BOX + b" >>"},
    "root-other-type-kids-a-string": {1: CATALOG, 2: b"<< /Type /Foo /Kids (x) /Count 1 " + ROOT_BOX + b" >>"},
    "root-type-string-kids-a-string": {1: CATALOG, 2: b"<< /Type (Page) /Kids (x) /Count 1 " + ROOT_BOX + b" >>"},
    "root-type-by-reference-to-page-kids-a-string": {1: CATALOG, 2: b"<< /Type 9 0 R /Kids (x) /Count 1 " + ROOT_BOX + b" >>", 9: b"/Page"},
    # And /Kids that is an array is walked, whatever's in it.
    "root-page-kids-empty-count-2": {1: CATALOG, 2: b"<< /Type /Page /Kids [] /Count 2 " + ROOT_BOX + b" >>"},
    "root-page-kids-by-reference": tree(b"<< /Type /Page /Kids 9 0 R /Count 2 " + ROOT_BOX + b" >>", o9=b"[3 0 R 4 0 R]"),
    "root-page-kids-by-reference-to-empty": {1: CATALOG, 2: b"<< /Type /Page /Kids 9 0 R /Count 2 " + ROOT_BOX + b" >>", 9: b"[]"},
    "root-not-a-dictionary": {1: CATALOG, 2: b"7"},
    "root-stream": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Length 1 >>\nstream\nx\nendstream", 3: page(3)},
    # The catalog's /Pages.
    "catalog-no-type": {1: b"<< /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "catalog-no-pages": {1: b"<< /Type /Catalog >>"},
    "catalog-pages-direct": {1: b"<< /Type /Catalog /Pages << /Type /Pages /Kids [3 0 R] /Count 1 >> >>", 3: b"<< /Type /Page /MediaBox [0 0 3 200] >>"},
    "catalog-pages-direct-no-kids": {1: b"<< /Type /Catalog /Pages << /Type /Page /MediaBox [0 0 2 200] >> >>"},
    "catalog-pages-by-a-chain": {1: b"<< /Type /Catalog /Pages 9 0 R >>", 9: b"2 0 R", 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "catalog-pages-by-a-longer-chain": {1: b"<< /Type /Catalog /Pages 9 0 R >>", 9: b"10 0 R", 10: b"2 0 R", 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "catalog-pages-names-nothing": {1: b"<< /Type /Catalog /Pages 88 0 R >>"},
    "catalog-pages-null": {1: b"<< /Type /Catalog /Pages null >>"},
    # A node listed inside itself: the walk fails here, by choice.
    "self-kid": {1: CATALOG, 2: b"<< /Type /Pages /Kids [2 0 R 3 0 R] /Count 2 >>", 3: page(3)},
    "self-kid-no-count": {1: CATALOG, 2: b"<< /Type /Pages /Kids [2 0 R 3 0 R] >>", 3: page(3)},
    "cycle": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>", 3: b"<< /Type /Pages /Parent 2 0 R /Kids [2 0 R] /Count 1 >>", 5: page(5)},
    "cycle-no-count": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 5 0 R] >>", 3: b"<< /Type /Pages /Parent 2 0 R /Kids [2 0 R] >>", 5: page(5)},
    "cycle-past-the-count": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 1 >>", 3: page(3), 4: b"<< /Type /Pages /Parent 2 0 R /Kids [2 0 R] >>"},
    "self-kid-further-down": {1: CATALOG, 2: b"<< /Type /Pages /Kids [6 0 R 4 0 R] /Count 2 >>", 6: b"<< /Kids [6 0 R 3 0 R] >>", 3: page(3), 4: page(4)},
    "self-kid-further-down-no-count": {1: CATALOG, 2: b"<< /Kids [6 0 R 4 0 R] >>", 6: b"<< /Kids [6 0 R 3 0 R] >>", 3: page(3), 4: page(4)},
    "self-kid-past-the-count": {1: CATALOG, 2: b"<< /Kids [3 0 R 6 0 R] >>", 3: page(3), 6: b"<< /Kids [6 0 R] >>"},
    "cycle-of-two-no-count": {1: CATALOG, 2: b"<< /Kids [6 0 R 4 0 R] >>", 6: b"<< /Kids [7 0 R 3 0 R] >>", 7: b"<< /Kids [6 0 R] >>", 3: page(3), 4: page(4)},
    # Inherited up /Parent, not by the path walked.
    "inherit-box-and-rotate": one(bare(), BOX + b" /Rotate 90 "),
    "inherit-by-parent-not-path": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 " + BOX + b" >>", 3: bare(4), 4: b"<< /Type /Pages /MediaBox [0 0 41 42] >>"},
    "inherit-no-parent": one(b"<< /Type /Page >>", BOX + b" "),
    "inherit-crop": one(page(3), b"/CropBox [0 0 11 12] "),
    "inherit-rotate-by-reference": one(page(3), b"/Rotate 9 0 R ", o9=b"270"),
    "inherit-rotate-by-a-chain": one(page(3), b"/Rotate 9 0 R ", o9=b"10 0 R", o10=b"270"),
    "rotate-by-a-longer-chain": one(page(3, 2, b" /Rotate 9 0 R"), o9=b"10 0 R", o10=b"11 0 R", o11=b"90"),
    "parent-direct": one(b"<< /Type /Page /Parent << /MediaBox [0 0 31 32] >> >>", BOX + b" "),
    "parent-direct-up": one(b"<< /Type /Page /Parent << /Parent 2 0 R >> >>", BOX + b" "),
    "parent-direct-up-direct": one(b"<< /Type /Page /Parent << /Parent << /Parent 2 0 R >> >> >>", BOX + b" "),
    "parent-by-a-chain": one(b"<< /Type /Page /Parent 9 0 R >>", BOX + b" ", o9=b"2 0 R"),
    "parent-by-a-chain-of-three": one(b"<< /Type /Page /Parent 9 0 R >>", BOX + b" ", o9=b"10 0 R", o10=b"2 0 R"),
    "parent-by-a-longer-chain": one(b"<< /Type /Page /Parent 9 0 R >>", BOX + b" ", o9=b"10 0 R", o10=b"11 0 R", o11=b"2 0 R"),
    "parent-of-a-parent-by-a-chain": one(b"<< /Type /Page /Parent 6 0 R >>", BOX + b" ", o6=b"<< /Parent 9 0 R >>", o9=b"2 0 R"),
    "parent-names-nothing": one(b"<< /Type /Page /Parent 88 0 R >>", BOX + b" "),
    "parent-not-a-dictionary": one(b"<< /Type /Page /Parent 7 >>", BOX + b" "),
    "parent-stream": one(b"<< /Type /Page /Parent 9 0 R >>", BOX + b" ", o9=b"<< /MediaBox [0 0 31 32] /Length 1 >>\nstream\nx\nendstream"),
    "parent-itself": one(b"<< /Type /Page /Parent 3 0 R >>", BOX + b" "),
    "parent-loop": one(b"<< /Type /Page /Parent 6 0 R >>", BOX + b" ", o6=b"<< /Parent 7 0 R >>", o7=b"<< /Parent 6 0 R >>"),
    "parent-loop-below-a-box": one(b"<< /Type /Page /Parent 6 0 R >>", BOX + b" ", o6=b"<< /Parent 7 0 R /MediaBox [0 0 41 42] >>", o7=b"<< /Parent 6 0 R >>"),
    # What stops the climb, and what doesn't.
    "box-null-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox null >>", BOX + b" "),
    "box-names-null-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R >>", BOX + b" ", o9=b"null"),
    "box-names-nothing-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 88 0 R >>", BOX + b" "),
    "box-chain-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R >>", BOX + b" ", o9=b"10 0 R", o10=b"[0 0 31 32]"),
    "box-chain-to-nothing-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R >>", BOX + b" ", o9=b"88 0 R"),
    "box-not-an-array-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 7 >>", BOX + b" "),
    "box-three-numbers-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3] >>", BOX + b" "),
    "box-five-numbers": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200 9] >>"),
    "box-empty-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 0 0] >>", BOX + b" "),
    "box-by-reference": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R >>", o9=b"[0 0 3 200]"),
    "box-number-by-reference": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 0 R 200] >>", o9=b"3"),
    "box-number-by-a-chain": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 0 R 200] >>", o9=b"10 0 R", o10=b"3"),
    "box-number-not-a-number": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 (3) 200] >>"),
    "box-number-null": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 null 200] >>"),
    "box-reversed": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [3 200 0 0] >>"),
    "box-none": one(bare()),
    "crop-null-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox null >>", b"/CropBox [0 0 1 2] "),
    "crop-outside-the-media-box": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox [700 0 900 100] >>"),
    "crop-empty": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox [0 0 0 0] >>"),
    "crop-past-the-media-box": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox [-100 -100 300 300] >>"),
    "crop-names-null-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox 9 0 R >>", b"/CropBox [0 0 1 2] ", o9=b"null"),
    "rotate-real": one(page(3, 2, b" /Rotate 90.5")),
    "rotate-not-a-quarter": one(page(3, 2, b" /Rotate 45")),
    "rotate-135": one(page(3, 2, b" /Rotate 135")),
    "rotate-negative": one(page(3, 2, b" /Rotate -90")),
    "rotate-450": one(page(3, 2, b" /Rotate 450")),
    "rotate-name": one(page(3, 2, b" /Rotate /R90")),
    "rotate-null-over-inherited": one(page(3, 2, b" /Rotate null"), b"/Rotate 90 "),
    "rotate-names-nothing-over-inherited": one(page(3, 2, b" /Rotate 88 0 R"), b"/Rotate 90 "),
    "rotate-name-over-inherited": one(page(3, 2, b" /Rotate /R90"), b"/Rotate 90 "),
    "user-unit-not-applied": one(page(3, 2, b" /UserUnit 2.5")),
    # References that loop, which PDFium reads one of where ISO's rules
    # follow the chain until it's met again.
    "kid-by-a-loop-of-references": tree(b"<< /Type /Pages /Kids [3 0 R 9 0 R 5 0 R] /Count 3 >>", o9=b"10 0 R", o10=b"9 0 R"),
    "catalog-pages-by-a-loop-of-references": {1: b"<< /Type /Catalog /Pages 9 0 R >>", 9: b"10 0 R", 10: b"9 0 R"},
    "count-by-a-loop-of-references": tree(b"<< " + ALL + b" /Count 9 0 R >>", o9=b"10 0 R", o10=b"9 0 R"),
    "parent-by-a-loop-of-references": one(b"<< /Type /Page /Parent 9 0 R >>", BOX + b" ", o9=b"10 0 R", o10=b"9 0 R"),
    "box-by-a-loop-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R >>", BOX + b" ", o9=b"10 0 R", o10=b"9 0 R"),
    "rotate-by-a-loop-over-inherited": one(page(3, 2, b" /Rotate 9 0 R"), b"/Rotate 90 ", o9=b"10 0 R", o10=b"9 0 R"),
    # A page's attributes through a chain: one reference is the value found,
    # which stops the climb up /Parent; /Rotate is read through two.
    "crop-by-a-chain-over-inherited": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox 9 0 R >>", b"/CropBox [0 0 1 2] ", o9=b"10 0 R", o10=b"[0 0 1 100]"),
    "crop-by-reference": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 3 200] /CropBox 9 0 R >>", o9=b"[0 0 1 100]"),
    "rotate-by-a-chain-over-inherited": one(page(3, 2, b" /Rotate 9 0 R"), b"/Rotate 180 ", o9=b"10 0 R", o10=b"90"),
    "rotate-by-a-chain-of-three-over-inherited": one(page(3, 2, b" /Rotate 9 0 R"), b"/Rotate 180 ", o9=b"10 0 R", o10=b"11 0 R", o11=b"90"),
    "rotate-a-string-over-inherited": one(page(3, 2, b" /Rotate (90)"), b"/Rotate 90 "),
    "box-element-by-a-loop": one(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 0 R 200] >>", o9=b"10 0 R", o10=b"9 0 R"),
    "type-by-a-loop-of-references": one(b"<< /Type 9 0 R /Parent 2 0 R /MediaBox [0 0 3 200] >>", o9=b"10 0 R", o10=b"9 0 R"),
    # Depth: 1,024 levels of nodes open, and no more.
    "depth-1024": deep(1024),
    "depth-1025": deep(1025),
    "depth-past-the-count": deep_past_the_count(1100),
    # Trees as the crate's writer writes them: 33 pages under nodes of 32,
    # leaves of 17 and 16; 64 under nodes of 3, four levels; and 1,025 under
    # nodes of 32, three levels, of which the oracle asks for the first 66.
    "written-33": written(33, 32),
    "written-64-by-3": written(64, 3),
    "written-1025": written(1025, 32),
}


def item(entries, **more):
    """A file whose outline has one item, object 5, of `entries`."""
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Outlines /First 5 0 R /Last 5 0 R /Count 1 >>",
        5: b"<< " + entries + b" /Parent 4 0 R >>",
    }
    objects.update({int(k[1:]): v for k, v in more.items()})
    return objects


def labelled(labels, **more):
    """A file of three pages whose catalog's /PageLabels is `labels`."""
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R /PageLabels " + labels + b" >>",
        2: b"<< /Type /Pages /Kids [3 0 R 3 0 R 3 0 R] /Count 3 >>",
        3: page(3),
    }
    objects.update({int(k[1:]): v for k, v in more.items()})
    return objects


def attached(spec, **more):
    """A file of one attachment, named (a), its file specification `spec`."""
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(a) 4 0 R] >> >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: spec,
    }
    objects.update({int(k[1:]): v for k, v in more.items()})
    return objects


EMBEDDED = b"<< /Type /EmbeddedFile /Subtype /text#2Fplain /Params << /Size 5 >> /Length 5 >>\nstream\nhello\nendstream"


def viewed(entries, *extra):
    """A file whose catalog has `entries` besides its own, objects 4 on
    `extra`."""
    objects = {1: b"<< /Type /Catalog /Pages 2 0 R" + entries + b" >>", 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)}
    objects.update({4 + i: body for i, body in enumerate(extra)})
    return objects


def preferences(entries):
    return b" /ViewerPreferences << " + entries + b" >>"


# An object that doesn't parse.
DAMAGED = b">>"


def stream(entries):
    """A stream of no data, its dictionary's entries `entries`."""
    return b"<< " + entries + b" /Length 0 >>\nstream\n\nendstream"


OUTLINES_CASES = {
    "absent": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "nested-dest-action-color-style": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Names << /Dests << /Names [(sec2) [4 0 R /Fit]] >> >> /Outlines 5 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        3: page(3),
        4: page(4),
        5: b"<< /Type /Outlines /First 6 0 R /Last 8 0 R /Count 2 >>",
        6: b"<< /Title <FEFF005000610072007400200031> /Parent 5 0 R /Next 8 0 R /First 7 0 R /Last 7 0 R /Count -1 /Dest [3 0 R /Fit] /C [0.25 0.5 1.0] /F 3 >>",
        7: b"<< /Title (Child 1.1) /Parent 6 0 R /Dest (sec2) /F 1 >>",
        8: b"<< /Title (Web Link) /Parent 5 0 R /Prev 6 0 R /A << /S /URI /URI (https://example.org/doc) >> /C [2.0 0 0] /F 2 >>",
    },
    "missing-title-and-bad-count": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Outlines /First 5 0 R /Last 6 0 R >>",
        5: b"<< /Next 6 0 R /First 7 0 R /Last 7 0 R >>",
        6: b"<< /Title (Leaf) /Prev 5 0 R /Count 5 >>",
        7: b"<< /Title (Sub) /A << /S /GoTo /D [3 0 R /XYZ 0 100 null] >> >>",
    },
    "sibling-cycle": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Outlines /First 5 0 R /Last 6 0 R /Count 2 >>",
        5: b"<< /Title (First) /Next 6 0 R >>",
        6: b"<< /Title (Second) /Next 5 0 R >>",
    },
    # Each entry of an item through references, and of other types: PDFium
    # reads /Title and /Dest through one (GetDirectObjectFor), /Count and /F
    # as integers (GetIntegerFor), /C as an array (GetArrayFor) of numbers
    # in place (GetNumberAt), and /A, /First and /Next as dictionaries
    # (GetDictFor, two references).
    "title-by-reference": item(b"/Title 9 0 R", o9=b"(By reference)"),
    "title-by-a-chain": item(b"/Title 9 0 R", o9=b"10 0 R", o10=b"(Chained)"),
    "title-a-name": item(b"/Title /Named"),
    "title-null": item(b"/Title null"),
    "title-dangling": item(b"/Title 88 0 R"),
    "count-by-reference": item(b"/Title (T) /Count 9 0 R", o9=b"-4"),
    "count-by-a-chain": item(b"/Title (T) /Count 9 0 R", o9=b"10 0 R", o10=b"-4"),
    "count-a-real": item(b"/Title (T) /Count 2.7"),
    "count-a-string": item(b"/Title (T) /Count (2)"),
    "flags-by-reference": item(b"/Title (T) /F 9 0 R", o9=b"2"),
    "flags-by-a-chain": item(b"/Title (T) /F 9 0 R", o9=b"10 0 R", o10=b"2"),
    "flags-a-real": item(b"/Title (T) /F 3.5"),
    "flags-a-name": item(b"/Title (T) /F /Bold"),
    "color-by-reference": item(b"/Title (T) /C 9 0 R", o9=b"[0 0.5 1]"),
    "color-by-a-chain": item(b"/Title (T) /C 9 0 R", o9=b"10 0 R", o10=b"[0 0.5 1]"),
    "color-four-numbers": item(b"/Title (T) /C [0 0.5 1 1]"),
    # No case gives /C an element that's no number written in place:
    # CPDF_Bookmark::GetColor reads each by GetNumberAt and doesn't check
    # what it gives, so PDFium crashes on one.
    "dest-by-reference": item(b"/Title (T) /Dest 9 0 R", o9=b"[3 0 R /Fit]"),
    "dest-by-a-chain": item(b"/Title (T) /Dest 9 0 R", o9=b"10 0 R", o10=b"[3 0 R /Fit]"),
    "action-by-a-chain": item(b"/Title (T) /A 9 0 R", o9=b"10 0 R", o10=b"<< /S /URI /URI (https://example.org/a) >>"),
    "action-by-a-chain-of-three": item(b"/Title (T) /A 9 0 R", o9=b"10 0 R", o10=b"11 0 R", o11=b"<< /S /URI /URI (https://example.org/a) >>"),
    "action-uri-by-reference": item(b"/Title (T) /A << /S /URI /URI 9 0 R >>", o9=b"(https://example.org/r)"),
    "action-uri-by-a-chain": item(b"/Title (T) /A << /S /URI /URI 9 0 R >>", o9=b"10 0 R", o10=b"(https://example.org/r)"),
    "action-type-by-reference": item(b"/Title (T) /A << /S 9 0 R /URI (https://example.org/s) >>", o9=b"/URI"),
    "first-by-a-chain": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Outlines /First 9 0 R >>",
        9: b"10 0 R",
        10: b"<< /Title (Through a chain) >>",
    },
    "first-by-a-chain-of-three": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Outlines /First 9 0 R >>",
        9: b"10 0 R",
        10: b"11 0 R",
        11: b"<< /Title (Through three) >>",
    },
    "next-by-a-chain": item(b"/Title (First) /Next 9 0 R", o9=b"10 0 R", o10=b"<< /Title (Second) >>"),
    "next-by-a-chain-of-three": item(b"/Title (First) /Next 9 0 R", o9=b"10 0 R", o10=b"11 0 R", o11=b"<< /Title (Second) >>"),
    "next-by-a-loop-of-references": item(b"/Title (First) /Next 9 0 R", o9=b"10 0 R", o10=b"9 0 R"),
    "outlines-by-a-chain": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        9: b"10 0 R",
        10: b"<< /Type /Outlines /First 11 0 R >>",
        11: b"<< /Title (Under a chained root) >>",
    },
}

LABELS_CASES = {
    "absent": {
        1: CATALOG,
        2: b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        3: page(3),
        4: page(4),
    },
    "styles-roman-alpha-decimal-prefix": {
        1: b"<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [0 << /S /r >> 2 << /S /D /P (Ch-) /St 10 >> 4 << /S /A /St 26 >> 6 << /P (Cover) >>] >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R 3 0 R 3 0 R 3 0 R 3 0 R 3 0 R 3 0 R] /Count 7 >>",
        3: page(3),
    },
    "missing-zero-and-negative-key": {
        1: b"<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [-2 << /S /R >> 2 << /S /R /St 4 >>] >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R 3 0 R 3 0 R 3 0 R] /Count 4 >>",
        3: page(3),
    },
    "zero-start-and-high-caps": {
        1: b"<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [0 << /S /D /St 0 >> 1 << /S /R /St 0 >> 2 << /S /A /St 0 >> 3 << /S /Foo /P (X) /St 5 >> 4 << /S /R /St 3999 >> 6 << /S /R /St 1000000 >>] >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R 3 0 R 3 0 R 3 0 R 3 0 R 3 0 R 3 0 R 3 0 R] /Count 8 >>",
        3: page(3),
    },
    # /PageLabels and its entries through references, and of other types:
    # PDFium reads /PageLabels as a dictionary (GetDictFor), a range's value
    # through two references, /S as a byte string (GetByteStringFor), /P as
    # text where it's held (GetUnicodeTextFor) and /St as an integer
    # (GetIntegerFor).
    "page-labels-by-a-chain": labelled(b"9 0 R", o9=b"10 0 R", o10=b"<< /Nums [0 << /S /R >>] >>"),
    "page-labels-by-a-chain-of-three": labelled(b"9 0 R", o9=b"10 0 R", o10=b"11 0 R", o11=b"<< /Nums [0 << /S /R >>] >>"),
    "range-by-reference": labelled(b"<< /Nums [0 9 0 R] >>", o9=b"<< /S /a >>"),
    "range-by-a-chain": labelled(b"<< /Nums [0 9 0 R] >>", o9=b"10 0 R", o10=b"<< /S /a >>"),
    "range-by-a-chain-of-three": labelled(b"<< /Nums [0 9 0 R] >>", o9=b"10 0 R", o10=b"11 0 R", o11=b"<< /S /a >>"),
    "style-by-reference": labelled(b"<< /Nums [0 << /S 9 0 R >>] >>", o9=b"/R"),
    "style-by-a-chain": labelled(b"<< /Nums [0 << /S 9 0 R >>] >>", o9=b"10 0 R", o10=b"/R"),
    "style-a-string": labelled(b"<< /Nums [0 << /S (R) >>] >>"),
    "prefix-by-reference": labelled(b"<< /Nums [0 << /S /D /P 9 0 R >>] >>", o9=b"(p-)"),
    "prefix-by-a-chain": labelled(b"<< /Nums [0 << /S /D /P 9 0 R >>] >>", o9=b"10 0 R", o10=b"(p-)"),
    "prefix-a-name": labelled(b"<< /Nums [0 << /S /D /P /Pre >>] >>"),
    "prefix-a-number": labelled(b"<< /Nums [0 << /S /D /P 7 >>] >>"),
    "prefix-null": labelled(b"<< /Nums [0 << /S /D /P null >>] >>"),
    "start-by-reference": labelled(b"<< /Nums [0 << /S /D /St 9 0 R >>] >>", o9=b"5"),
    "start-by-a-chain": labelled(b"<< /Nums [0 << /S /D /St 9 0 R >>] >>", o9=b"10 0 R", o10=b"5"),
    "start-a-real": labelled(b"<< /Nums [0 << /S /D /St 2.7 >>] >>"),
    "start-a-string": labelled(b"<< /Nums [0 << /S /D /St (5) >>] >>"),
    "start-null": labelled(b"<< /Nums [0 << /S /D /St null >>] >>"),
}

ATTACHMENTS_CASES = {
    "absent": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "uf-desc-subtype-relationship": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(01.txt) 4 0 R (02.xml) 6 0 R] >> >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Filespec /F (fallback.txt) /UF (unicode.txt) /Desc (Readme note) /AFRelationship /Source /EF << /F 5 0 R >> >>",
        5: b"<< /Type /EmbeddedFile /Subtype /text#2Fplain /Params << /Size 5 >> /Length 5 >>\nstream\nhello\nendstream",
        6: b"<< /Type /Filespec /F (data.xml) /AFRelationship /Data /EF << /UF 7 0 R >> >>",
        7: b"<< /Type /EmbeddedFile /Subtype /application#2Fxml /Length 6 >>\nstream\n<ok/>\n\nendstream",
    },
    "fallback-dos-and-missing-ef": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(a) 4 0 R (b) 5 0 R] >> >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
        4: b"<< /Type /Filespec /DOS (OLD.DAT) /EF << /DOS 6 0 R >> >>",
        5: b"<< /Type /Filespec /F (external.bin) /Desc (No stream) >>",
        6: b"<< /Type /EmbeddedFile /Length 3 >>\nstream\nxyz\nendstream",
    },
    # A file specification's entries through references, and of other
    # types: PDFium reads /UF, /F and /DOS through one reference as strings
    # alone (GetDirectObjectFor), /Desc in place (GetObjectFor), /EF as a
    # dictionary (GetDictFor, two references), each of its streams through
    # one (GetStreamFor), and /Subtype and /AFRelationship as names in place
    # (GetNameFor).
    "uf-by-reference": attached(b"<< /Type /Filespec /UF 9 0 R /EF << /UF 5 0 R >> >>", o5=EMBEDDED, o9=b"(by-reference.txt)"),
    "uf-by-a-chain": attached(b"<< /Type /Filespec /UF 9 0 R /F (plain.txt) /EF << /F 5 0 R >> >>", o5=EMBEDDED, o9=b"10 0 R", o10=b"(chained.txt)"),
    "uf-a-name": attached(b"<< /Type /Filespec /UF /named.txt /F (plain.txt) /EF << /F 5 0 R >> >>", o5=EMBEDDED),
    "f-by-a-chain": attached(b"<< /Type /Filespec /F 9 0 R /DOS (DOS.TXT) /EF << /DOS 5 0 R >> >>", o5=EMBEDDED, o9=b"10 0 R", o10=b"(chained.txt)"),
    "desc-by-reference": attached(b"<< /Type /Filespec /F (a.txt) /Desc 9 0 R /EF << /F 5 0 R >> >>", o5=EMBEDDED, o9=b"(Described)"),
    "desc-a-name": attached(b"<< /Type /Filespec /F (a.txt) /Desc /Described /EF << /F 5 0 R >> >>", o5=EMBEDDED),
    "ef-by-reference": attached(b"<< /Type /Filespec /F (a.txt) /EF 9 0 R >>", o5=EMBEDDED, o9=b"<< /F 5 0 R >>"),
    "ef-by-a-chain": attached(b"<< /Type /Filespec /F (a.txt) /EF 9 0 R >>", o5=EMBEDDED, o9=b"10 0 R", o10=b"<< /F 5 0 R >>"),
    "ef-by-a-chain-of-three": attached(b"<< /Type /Filespec /F (a.txt) /EF 9 0 R >>", o5=EMBEDDED, o9=b"10 0 R", o10=b"11 0 R", o11=b"<< /F 5 0 R >>"),
    "ef-stream-by-a-chain": attached(b"<< /Type /Filespec /F (a.txt) /EF << /F 9 0 R >> >>", o9=b"5 0 R", o5=EMBEDDED),
    "subtype-by-reference": attached(b"<< /Type /Filespec /F (a.txt) /EF << /F 5 0 R >> >>", o5=b"<< /Type /EmbeddedFile /Subtype 9 0 R /Length 5 >>\nstream\nhello\nendstream", o9=b"/text#2Fplain"),
    "subtype-a-string": attached(b"<< /Type /Filespec /F (a.txt) /EF << /F 5 0 R >> >>", o5=b"<< /Type /EmbeddedFile /Subtype (text/plain) /Length 5 >>\nstream\nhello\nendstream"),
    "relationship-by-reference": attached(b"<< /Type /Filespec /F (a.txt) /AFRelationship 9 0 R /EF << /F 5 0 R >> >>", o5=EMBEDDED, o9=b"/Data"),
    "relationship-a-string": attached(b"<< /Type /Filespec /F (a.txt) /AFRelationship (Data) /EF << /F 5 0 R >> >>", o5=EMBEDDED),
}

VIEWER_CASES = {
    "defaults": {1: CATALOG, 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>", 3: page(3)},
    "print-duplex-direction-lang": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Lang (fr-CA) /PageLayout /TwoPageLeft /PageMode /UseOutlines /ViewerPreferences << /DisplayDocTitle true /PrintScaling /None /NumCopies 4 /Duplex /DuplexFlipShortEdge /PrintPageRange [1 3 5 7] /Direction /R2L /NonFullScreenPageMode /UseOutlines /ViewArea /TrimBox /PrintArea /BleedBox >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
    },
    "invalid-types-and-appdefault": {
        1: b"<< /Type /Catalog /Pages 2 0 R /Lang 42 /ViewerPreferences << /PrintScaling /AppDefault /NumCopies -3 /Duplex /Simplex >> >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: page(3),
    },
    # The catalog's /ViewerPreferences and its entries through references
    # and of other types: PDFium reads the dictionary through two references
    # (GetDictFor), /NumCopies as an integer (GetIntegerFor), /PrintScaling,
    # /Duplex and /Direction as byte strings (GetByteStringFor, one
    # reference), the other names in place (GetObjectFor), /PrintPageRange
    # as an array (GetArrayFor) of integers (GetIntegerAt) and /Lang as text
    # (GetUnicodeTextFor).
    "copies-by-reference": viewed(preferences(b"/NumCopies 4 0 R"), b"3"),
    "copies-chained": viewed(preferences(b"/NumCopies 4 0 R"), b"5 0 R", b"3"),
    "copies-dangling": viewed(preferences(b"/NumCopies 9 0 R")),
    "copies-damaged": viewed(preferences(b"/NumCopies 4 0 R"), DAMAGED),
    "copies-real": viewed(preferences(b"/NumCopies 3.9")),
    "copies-true": viewed(preferences(b"/NumCopies true")),
    "copies-name": viewed(preferences(b"/NumCopies /Three")),
    "copies-null": viewed(preferences(b"/NumCopies null")),
    "copies-absent": viewed(preferences(b"/Duplex /Simplex")),
    "preferences-by-reference": viewed(b" /ViewerPreferences 4 0 R", b"<< /NumCopies 2 >>"),
    "preferences-chain-of-two": viewed(b" /ViewerPreferences 4 0 R", b"5 0 R", b"<< /NumCopies 2 >>"),
    "preferences-chain-of-three": viewed(b" /ViewerPreferences 4 0 R", b"5 0 R", b"6 0 R", b"<< /NumCopies 2 /PrintScaling /None >>"),
    "preferences-loop": viewed(b" /ViewerPreferences 4 0 R", b"5 0 R", b"4 0 R"),
    "preferences-stream": viewed(b" /ViewerPreferences 4 0 R", stream(b"/NumCopies 2 /PrintScaling /None")),
    "preferences-stream-chained": viewed(b" /ViewerPreferences 4 0 R", b"5 0 R", stream(b"/NumCopies 2 /PrintScaling /None")),
    "preferences-damaged": viewed(b" /ViewerPreferences 4 0 R", DAMAGED),
    "preferences-array": viewed(b" /ViewerPreferences [/NumCopies 2]"),
    "scaling-string": viewed(preferences(b"/PrintScaling (None)")),
    "scaling-by-reference": viewed(preferences(b"/PrintScaling 4 0 R"), b"/None"),
    "scaling-chained": viewed(preferences(b"/PrintScaling 4 0 R"), b"5 0 R", b"/None"),
    "duplex-string": viewed(preferences(b"/Duplex (Simplex)")),
    "duplex-by-reference": viewed(preferences(b"/Duplex 4 0 R"), b"/DuplexFlipLongEdge"),
    "duplex-chained": viewed(preferences(b"/Duplex 4 0 R"), b"5 0 R", b"/DuplexFlipLongEdge"),
    "direction-by-reference": viewed(preferences(b"/Direction 4 0 R"), b"/R2L"),
    "direction-string": viewed(preferences(b"/Direction (R2L)")),
    "view-area-by-reference": viewed(preferences(b"/ViewArea 4 0 R"), b"/TrimBox"),
    "non-full-screen-by-reference": viewed(preferences(b"/NonFullScreenPageMode 4 0 R"), b"/UseThumbs"),
    "range-by-reference": viewed(preferences(b"/PrintPageRange 4 0 R"), b"[2 4]"),
    "range-chained": viewed(preferences(b"/PrintPageRange 4 0 R"), b"5 0 R", b"[2 4]"),
    "range-element-by-reference": viewed(preferences(b"/PrintPageRange [1 4 0 R]"), b"3"),
    "range-element-chained": viewed(preferences(b"/PrintPageRange [1 4 0 R]"), b"5 0 R", b"3"),
    "range-element-real": viewed(preferences(b"/PrintPageRange [1 2.9]")),
    "range-element-name": viewed(preferences(b"/PrintPageRange [/One 2]")),
    "lang-by-reference": viewed(b" /Lang 4 0 R", b"(de)"),
    "lang-chained": viewed(b" /Lang 4 0 R", b"5 0 R", b"(de)"),
    "lang-name": viewed(b" /Lang /fr"),
    "lang-true": viewed(b" /Lang true"),
}


# The catalog's /PageMode, as FPDFDoc_GetPageMode reads it: GetObjectFor's
# entry and its GetString, which a reference answers through one reference,
# compared without case, empty UseNone.
PAGEMODE_CASES = {
    "absent": viewed(b""),
    "name": viewed(b" /PageMode /UseOutlines"),
    "by-reference": viewed(b" /PageMode 4 0 R", b"/UseOutlines"),
    "chain-of-two": viewed(b" /PageMode 4 0 R", b"5 0 R", b"/UseOutlines"),
    "string": viewed(b" /PageMode (UseThumbs)"),
    "lower-case": viewed(b" /PageMode /useoutlines"),
    "empty-string": viewed(b" /PageMode ()"),
    "unknown": viewed(b" /PageMode /UseSomething"),
    "number": viewed(b" /PageMode 3"),
    "dictionary": viewed(b" /PageMode << >>"),
    "dangling": viewed(b" /PageMode 9 0 R"),
}


def informed(trapped, *extra):
    """A file whose trailer's /Info, object 4, has `/Trapped` `trapped`,
    objects 5 on `extra`."""
    objects = viewed(b"", b"<< /Trapped " + trapped + b" >>", *extra)
    return build(objects, info=4)


# The information dictionary's /Trapped, which PDFium itself never reads:
# a caller's FPDF_GetMetaText gives its text, GetUnicodeTextFor's, through
# one reference, a name's text too.
TRAPPED_CASES = {
    "name": informed(b"/False"),
    "by-reference": informed(b"5 0 R", b"/True"),
    "chain-of-two": informed(b"5 0 R", b"6 0 R", b"/True"),
    "string": informed(b"(Unknown)"),
}


def cases():
    made = [("pages-" + name, "pages", {"pdf": build(objects)}) for name, objects in CASES.items()]
    made += [("pages-linearized-header", "pages", {"pdf": linearized()})]
    made += [("outlines-" + name, "outlines", {"pdf": build(objects)}) for name, objects in OUTLINES_CASES.items()]
    made += [("labels-" + name, "labels", {"pdf": build(objects)}) for name, objects in LABELS_CASES.items()]
    made += [("attachments-" + name, "attachments", {"pdf": build(objects)}) for name, objects in ATTACHMENTS_CASES.items()]
    made += [("viewer-" + name, "viewer", {"pdf": build(objects)}) for name, objects in VIEWER_CASES.items()]
    made += [("pagemode-" + name, "pagemode", {"pdf": build(objects)}) for name, objects in PAGEMODE_CASES.items()]
    made += [("trapped-" + name, "meta", {"pdf": pdf, "tag": b"Trapped"}) for name, pdf in TRAPPED_CASES.items()]
    return made
