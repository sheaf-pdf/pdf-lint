//! Creating new PDF documents and editing opened PDFs (`Document`).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io;
use std::path::Path;
#[cfg(feature = "embed")]
use std::sync::Arc;

use pdf_content_streams::{ContentWriter, Res};
use pdf_crypt::Protection;
use pdf_filters::{Backend, Level};
#[cfg(feature = "embed")]
use pdf_fonts::embed;
use pdf_linearize::family::{self, Linearized};
use pdf_objects::limits::Bounds;
use pdf_objects::store::{self, ObjectStore};
use pdf_objects::version::Version;
use pdf_objects::{Object, ObjectId, Rules, Streams, Unreadable, dict};
use pdf_semantics::pages::{self, PdfBox};
use pdf_semantics::xmp::Claims;
use pdf_structure::XrefKind;
use pdf_structure::read::Identity;
use pdf_structure::write::{self, Base, Deflate, Encryptor, Pack, ReadFrom, Written};

use crate::build;
#[cfg(feature = "embed")]
use crate::embed::{EmbeddedFont, Kept};
use crate::error::Error;
use crate::phases::phase;

/// Default PDF header version for new documents (PDF 1.7).
const NEW: Version = Version::new(1, 7);

/// Minimum PDF header version required when writing xref and object streams (PDF 1.5, ISO 32000-2 §7.5.8).
const STREAMS: Version = Version::new(1, 5);

/// A PDF document builder for creating new files or editing existing ones.
///
/// Create an empty document with [`Document::new`], or open an existing [`Pdf`](crate::Pdf)
/// for modification with [`Pdf::edit`](crate::Pdf::edit) (which borrows the source
/// reading `'p` so unchanged objects can be copied directly). Add pages with
/// [`Document::add_page`]—shared resources such as fonts are automatically
/// deduplicated across pages, and Unicode text is drawn in a TrueType or
/// CFF-outline OpenType font embedded with `Document::embed_font`
/// (`embed`)—and write output via
/// [`Document::save`], [`Document::save_linearized`], or
/// [`Document::save_update`]. For direct object manipulation, access the
/// underlying [`pdf_structure::Document`] via [`Document::structure`] and
/// [`Document::structure_mut`]; a `Document` is also an object store of
/// those objects (pdf-objects' [`ObjectStore`]), so a plan of pdf-annots' or
/// pdf-forms' is applied to it directly.
///
/// Saves serialize into memory before writing to disk so a failed save leaves any
/// target file untouched (use the `_to` methods or [`Document::to_bytes`] to write
/// into memory directly). Unencrypted saves are deterministic. `Document` is
/// `Send + Sync`, and its `Debug` output summarizes page count and save settings
/// without exposing document content.
///
/// ```
/// use pdfs::Rect;
/// use pdfs::pdf_fonts::Std14;
///
/// let mut doc = pdfs::Document::new();
/// let page = doc.add_page(Rect::new(0.0, 0.0, 612.0, 792.0));
/// page.begin_text();
/// page.font(pdfs::standard_font(Std14::Helvetica), 24.0);
/// page.text_move(72.0, 700.0);
/// page.show(&Std14::Helvetica.codes("Hello, world").unwrap());
/// page.end_text();
/// let file = doc.to_bytes().unwrap();
///
/// let pdf = pdfs::from_bytes(file).unwrap();
/// let pages = pdf.pages().unwrap();
/// assert_eq!(pages.len(), 1);
/// assert_eq!(pages.get(0).unwrap().text().unwrap().text(), "Hello, world");
/// ```
pub struct Document<'p> {
    /// pdf-structure's document, which is written.
    doc: pdf_structure::Document,
    /// The pages added since a save wrote them in, in order.
    added: VecDeque<Added>,
    /// A new document's pages written in, in order, which its page tree lists.
    placed: Vec<ObjectId>,
    /// A new document's page tree's nodes, as it was last written: their
    /// numbers taken again when it's written anew.
    nodes: Vec<ObjectId>,
    /// Whether a new document has pages its page tree doesn't list yet.
    stale: bool,
    /// Each resource written into it, by what it is: each once.
    written: HashMap<Res, ObjectId>,
    /// What it's encrypted by: none for in the clear.
    encryptor: Option<Encryptor>,
    /// The file it was read from, where it was.
    read: Option<Read<'p>>,
    /// The bounds the file it was read from was read under, which what it
    /// reads of itself is read within, a budget of them a call;
    /// [`Bounds::DEFAULT`] for a new one.
    bounds: Bounds,
    /// The fonts embedded in it, in order, each written at every save.
    #[cfg(feature = "embed")]
    fonts: Vec<Kept>,
}

/// A page added: its box, and its content's writer.
struct Added {
    media_box: PdfBox,
    writer: ContentWriter,
}

/// What an edited document keeps of the file it was read from.
struct Read<'p> {
    /// The reading, which what's as read is copied from.
    from: &'p dyn ReadFrom,
    /// Backing stream decoder for untouched `Data::At` streams in `self.doc`.
    streams: &'p (dyn Streams + Sync),
    /// The file as its last section describes it, which an update goes
    /// after; or why there's none.
    base: Result<Base, write::Error>,
    /// The file the reading reads by position, where it was opened by its
    /// path.
    identity: Option<Identity>,
}

impl fmt::Debug for Document<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut f = f.debug_struct("Document");
        f.field("added", &self.added.len())
            .field("pages", &self.placed.len())
            .field("resources", &self.written.len());
        #[cfg(feature = "embed")]
        f.field("fonts", &self.fonts.len());
        f.field("encrypted", &self.encryptor.is_some())
            .field("edited", &self.read.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for Document<'static> {
    fn default() -> Self {
        Document::new()
    }
}

impl Document<'static> {
    /// A new document of no pages yet: its catalog object 1, its header 1.7,
    /// nothing else; its streams decoded, and its annotations flattened, by
    /// PDFium's rules ([`pdf_structure::Document::set_rules`]), as a file
    /// [`Options::DEFAULT`](crate::Options::DEFAULT) opens is read. A page tree is written over its pages at each save that
    /// adds one, its nodes of 32 kids at most (pdf-semantics'
    /// [`pages::FANOUT`]), each page carrying its own attributes; no `/Info`
    /// is written unless a caller puts one in its trailer, and nothing is
    /// stamped on it. What it reads of itself is read within a budget of
    /// [`Bounds::DEFAULT`] a call ([`Document::bounds`]).
    #[must_use]
    pub fn new() -> Document<'static> {
        let trailer = dict! { "Root" => ObjectId::new(1, 0) };
        let mut doc = pdf_structure::Document::new(NEW, trailer);
        doc.set_rules(Rules::Pdfium);
        doc.insert(1, dict! { "Type" => Object::name("Catalog") });
        Document::of(doc, None, None, Bounds::DEFAULT)
    }
}

impl<'p> Document<'p> {
    /// `doc`, encrypted by `encryptor`, edited from the file `read` is of,
    /// which was read under `bounds`.
    fn of(
        doc: pdf_structure::Document,
        encryptor: Option<Encryptor>,
        read: Option<Read<'p>>,
        bounds: Bounds,
    ) -> Document<'p> {
        Document {
            doc,
            added: VecDeque::new(),
            placed: Vec::new(),
            nodes: Vec::new(),
            stale: false,
            written: HashMap::new(),
            encryptor,
            read,
            bounds,
            #[cfg(feature = "embed")]
            fonts: Vec::new(),
        }
    }

    /// `doc`, read under `bounds` from the file `from` reads, to write under
    /// `encryptor`, its encryption, after `base`, the file read, which
    /// `identity` names where that reading reads it by position.
    pub(crate) fn edited(
        doc: pdf_structure::Document,
        encryptor: Option<Encryptor>,
        from: &'p dyn ReadFrom,
        streams: &'p (dyn Streams + Sync),
        base: Result<Base, write::Error>,
        identity: Option<Identity>,
        bounds: Bounds,
    ) -> Document<'p> {
        let read = Read {
            from,
            streams,
            base,
            identity,
        };
        Document::of(doc, encryptor, Some(read), bounds)
    }

    /// The bounds what it reads of itself is read within, a budget of them
    /// a call: a page's annotations and their appearances as it's flattened
    /// ([`Document::flatten_page`]), the `/DA` of an annotation
    /// whose font is registered ([`Document::add_annot`]), the name tree an
    /// attachment is added to ([`Document::add_embedded_file`]), and a
    /// linearized save's walks of its trees and its plan
    /// ([`Document::linearize_options`]). An edited document's are the
    /// file's, as it was read ([`Pdf::bounds`](crate::Pdf::bounds)); a new
    /// one's [`Bounds::DEFAULT`]. What it writes has no limits of its own: a
    /// page tree, an outline or a tree written is the caller's, in memory,
    /// and refused where it would loop, or nest deeper or hold more than a
    /// reader reads.
    #[must_use]
    pub const fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    /// The same document, what it reads of itself read within a budget of
    /// `bounds` a call from now on ([`Document::bounds`]): for a host that
    /// builds a document and adds what it's given to it, under bounds of its
    /// own.
    ///
    /// ```
    /// use pdfs::Document;
    /// use pdfs::prelude::Bounds;
    ///
    /// let doc = Document::new().with_bounds(Bounds::DEFAULT.with_memory(1 << 20));
    /// assert_eq!(doc.bounds().memory, 1 << 20);
    /// ```
    #[must_use]
    pub const fn with_bounds(mut self, bounds: Bounds) -> Document<'p> {
        self.bounds = bounds;
        self
    }

    /// pdf-structure's document, which is written: its objects, its trailer
    /// and its header's version. Pages added are in it once a save has
    /// written them in, and so is a font embedded in it, as its glyphs drawn
    /// by then say: before, there's nothing at the number reserved for it.
    #[must_use]
    pub const fn structure(&self) -> &pdf_structure::Document {
        &self.doc
    }

    /// pdf-structure's document, to edit: an object set, changed or taken
    /// out is written so at the next save.
    pub const fn structure_mut(&mut self) -> &mut pdf_structure::Document {
        &mut self.doc
    }

    /// pdf-structure's document, taken, without the pages added since the
    /// last save, which a save writes in, nor what's drawn since in a font
    /// embedded in it: a font no save wrote is nothing at its number.
    #[must_use]
    pub fn into_structure(self) -> pdf_structure::Document {
        self.doc
    }

    /// A page of `media_box` added after its pages, and the writer of its
    /// content, which a caller draws it with until the document is saved.
    /// What the content draws with is written into the document at a save,
    /// each resource once a file however many pages draw with it, and bound
    /// in the page's own `/Resources`. To a new document, it's a page of its
    /// page tree; to an edited one, a kid of its page tree's root, with every
    /// attribute a page inherits its own (`/MediaBox`, `/CropBox` the same
    /// box, `/Rotate 0`, `/Resources`), so nothing above it changes it.
    ///
    /// The box (`media_box`, a [`Rect`](crate::Rect) or
    /// [`PdfBox`](pdf_semantics::pages::PdfBox)) is written as the content
    /// writer writes a number: a whole one within 32 bits as an integer, else a
    /// real, and one that isn't finite, NaN or an infinity, as 0, which no file
    /// can hold.
    pub fn add_page(&mut self, media_box: impl Into<PdfBox>) -> &mut ContentWriter {
        let at = self.added.len();
        self.added.push_back(Added {
            media_box: media_box.into(),
            writer: ContentWriter::new(),
        });
        &mut self.added[at].writer
    }

    /// `program`, a TrueType or OpenType font's bytes whose outlines are
    /// TrueType's or CFF's, embedded in it to draw Unicode text in, as
    /// [`Document::embed_font_with`] embeds face 0 of it under
    /// pdf-fonts' default [`embed::Options`]: cut to the glyphs drawn,
    /// without a `/CIDSet`, and refused where its licence restricts it.
    ///
    /// ```
    /// use pdfs::prelude::*;
    ///
    /// # let program = pdf_fixtures::font::sample(1000).build();
    /// // A TrueType program's bytes (a CFF-outline OpenType one's alike), embedded.
    /// let mut doc = Document::new();
    /// let font = doc.embed_font(program).unwrap();
    /// let text = "Ag \u{4E2D}\u{6587} \u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{1D11E}";
    /// let mut canvas = Canvas::new();
    /// canvas.text_at(font.res(), 24.0, Point::new(72.0, 700.0), &font.codes(text).unwrap());
    /// *doc.add_page(Rect::LETTER) = canvas.into_writer();
    /// // The font is written here, cut to the glyphs drawn.
    /// let file = doc.to_bytes().unwrap();
    ///
    /// let pdf = pdfs::from_bytes(file).unwrap();
    /// let shown = pdf.pages().unwrap().get(0).unwrap().text().unwrap();
    /// assert_eq!(shown.text(), text);
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Document::embed_font_with`] refuses.
    #[cfg(feature = "embed")]
    pub fn embed_font(&mut self, program: impl Into<Arc<[u8]>>) -> Result<EmbeddedFont, Error> {
        self.embed_font_with(program, 0, &embed::Options::default())
    }

    /// Face `index` of `program` (0 unless it's a collection, `.ttc`), a
    /// TrueType or OpenType font's bytes whose outlines are TrueType's or
    /// CFF's, embedded in it to draw Unicode text in, to be written as
    /// `options` say (pdf-fonts' [`embed::Options`]): the font a page draws in
    /// ([`EmbeddedFont`]), at a number the document reserves for it now
    /// ([`pdf_structure::Document::new_id`]). An `Arc` given is kept, never
    /// copied.
    ///
    /// The font is written at each save, before the pages added: a Type 0
    /// font over `/Identity-H`, its CIDFont's program cut to the glyphs drawn
    /// in it by then (pdf-fonts' [`embed::write`]: a CFF program's descendant
    /// a `/CIDFontType0` over its `CFF ` cut, a TrueType one's a
    /// `/CIDFontType2`), each of its streams deflated as the save deflates the
    /// rest. Its first save takes numbers for its objects past the first,
    /// which each save after writes it at again: so a save after more text is
    /// drawn rewrites the same objects, the program cut to more glyphs, and
    /// the codes drawn before still show theirs. A font embedded and never
    /// drawn in is written all the same, its `.notdef` alone.
    ///
    /// Text is drawn in it a character at a time, without shaping, and kept a
    /// glyph, not a character ([`EmbeddedFont`]); justified text in it is
    /// laid out flush left, as word spacing applies to no two-byte code
    /// (its `LayoutFont`, with `text-layout`).
    ///
    /// ```
    /// use pdfs::pdf_fonts::embed::{self, Level};
    /// use pdfs::prelude::*;
    ///
    /// # let mut fixture = pdf_fixtures::font::sample(1000);
    /// # fixture.os2.as_mut().unwrap().fs_type = 0x0002;
    /// # let program = fixture.build();
    /// // A program whose licence restricts it to its owner's leave.
    /// let mut doc = Document::new();
    /// let refused = doc.embed_font(program.clone()).unwrap_err();
    /// assert!(matches!(refused, pdfs::Error::Embed(embed::Error::Restricted(_))));
    /// // The caller has it, and says so: embedded, with a `/CIDSet`.
    /// let mut options = embed::Options::default();
    /// options.licensed = true;
    /// options.cid_set = true;
    /// let font = doc.embed_font_with(program, 0, &options).unwrap();
    /// assert_eq!(font.program().embedding().level, Level::Restricted);
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Embed`], with nothing changed: as pdf-fonts'
    /// [`Program::open`](embed::Program::open) refuses the program (bytes that
    /// aren't a TrueType or OpenType font or a collection of them, a face
    /// past its faces, outlines CFF2's or bitmaps alone, a table it needs
    /// that's malformed, or one no cut of it could take whole: a CFF program
    /// that reads with a fault, or whose glyph's charstring no cut keeps,
    /// [`embed::Error::Charstring`]), so that every save can write a font it
    /// takes ([`Document::save_with_to`]), but for a CFF program cut whole past
    /// what pdf-fonts' default budget gives a stream, as `options` may ask
    /// ([`embed::Options::whole`]); and
    /// [`embed::Error::Restricted`] for a program whose licence (its `OS/2`
    /// table's `fsType`) restricts it to its owner's leave or to its bitmaps,
    /// unless `options` says the caller has the right
    /// ([`embed::Options::licensed`]), as [`embed::write`] would refuse it at
    /// every save ([`embed::Embedding::allows`]).
    #[cfg(feature = "embed")]
    pub fn embed_font_with(
        &mut self,
        program: impl Into<Arc<[u8]>>,
        index: u32,
        options: &embed::Options,
    ) -> Result<EmbeddedFont, Error> {
        let program = embed::Program::open(program, index)?;
        let embedding = program.embedding();
        if !embedding.allows(options) {
            return Err(Error::Embed(embed::Error::Restricted(embedding)));
        }
        let (kept, font) = Kept::new(&mut self.doc, program, options);
        self.fonts.push(kept);
        Ok(font)
    }

    /// Returns the indirect `ObjectId`s of all pages currently in the document
    /// (flushing any newly added pages into the in-memory page tree first).
    /// A font embedded in it isn't written here but at a save, as the glyphs
    /// drawn by then say.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if flushing added pages fails or the catalog/page tree
    /// cannot be walked: the catalog is read by the read triage, as an edit
    /// reads it, so one that doesn't read for the caller's reason (past the
    /// reading's bounds, behind a password) is [`Error::Unreadable`], and one
    /// the file damaged [`Error::NoCatalog`].
    pub fn page_ids(&mut self) -> Result<Vec<Option<ObjectId>>, Error> {
        self.place_pages(deflate())?;
        let catalog = build::catalog_at(&self.doc)?.ok_or(Error::NoCatalog)?;
        let Some((_, catalog)) = store::dict_at(&self.doc, catalog)? else {
            return Err(Error::NoCatalog);
        };
        let table = pages::pages(
            &self.doc,
            catalog,
            pdf_objects::pdf_tokenizer::Rules::Pdfium,
            &mut (),
        )?;
        Ok(table.iter().map(|p| p.id).collect())
    }

    /// Writes `built` (and any synthesized `/AP /N` / `/RO` streams, deflated)
    /// into the document and appends it to `page_id`'s `/Annots` array
    /// ([`build::add_annot`]). A redaction's `/RO` overlay is also bound as
    /// `/AP /R`.
    ///
    /// An annotation whose text is drawn in a font embedded in this document
    /// (pdf-annots' `BuiltAnnot::free_text_with_font` and
    /// `BuiltAnnot::redact_with_font`, with the `embed` and `text-layout`
    /// features) is added the same way: its streams name the font by the
    /// number reserved for it, which a save writes with the glyphs they
    /// draw. The font is put in the form's default resources under the name
    /// its `/DA` gives, or the first free one after it, which `/DA` is then
    /// written to name, a form made where the document has none, as
    /// [`build::add_annot`] says, its `/DA` read within a budget of its
    /// bounds ([`Document::bounds`]); a font given as a resource of objects is
    /// written once a document, as a page's resources are.
    ///
    /// ```
    /// # #[cfg(all(feature = "embed", feature = "text-layout"))]
    /// # {
    /// use pdfs::prelude::*;
    ///
    /// # let program = pdf_fixtures::font::sample(1000).build();
    /// let mut doc = Document::new();
    /// doc.add_page(Rect::LETTER);
    /// let page = doc.page_ids().unwrap()[0].unwrap();
    /// // A TrueType or CFF-outline OpenType program's bytes, embedded: the label's font.
    /// let font = doc.embed_font(program).unwrap();
    /// let regions = [QuadPoints::from_rect(Rect::new(72.0, 700.0, 272.0, 720.0))];
    /// let mark = RedactMark::new()
    ///     .with_quads(&regions)
    ///     .with_overlay_text("\u{4E2D}\u{6587}");
    /// let rect = mark.bounds().unwrap();
    /// // An error here names a character the font has no glyph for.
    /// let redaction = BuiltAnnot::redact_with_font(rect, &mark, font.res(), &font).unwrap();
    /// doc.add_annot(page, redaction).unwrap();
    /// let file = doc.to_bytes().unwrap();
    ///
    /// let pdf = pdfs::from_bytes(file).unwrap();
    /// let pages = pdf.pages().unwrap();
    /// let annots = pages.get(0).unwrap().annots().unwrap();
    /// let TypedAnnot::Redact(read) = annots[0].typed() else {
    ///     panic!("a redaction");
    /// };
    /// assert_eq!(read.overlay_text.as_deref(), Some("\u{4E2D}\u{6587}"));
    /// // Its /DA names the font, which the form's default resources hold.
    /// let named = read.da.as_ref().and_then(|da| da.font_name.as_deref());
    /// assert_eq!(named, Some(&b"Helv"[..]));
    /// let form = pdf.catalog().unwrap().get("AcroForm").unwrap().as_dict().unwrap();
    /// let resources = form.get("DR").unwrap().as_dict().unwrap();
    /// assert!(resources.get("Font").unwrap().as_dict().unwrap().has("Helv"));
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`build::add_annot`] fails, or if flushing pending added pages fails.
    pub fn add_annot(
        &mut self,
        page_id: ObjectId,
        built: pdf_annots::BuiltAnnot,
    ) -> Result<ObjectId, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        build::annotate(
            &mut self.doc,
            &mut self.written,
            page_id,
            built,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// Flattens eligible annotations on `page_id` into its page content stream
    /// according to `opts` ([`build::flatten_page`]), its annotations, their
    /// appearances and the content they're drawn over read within a budget of
    /// its bounds ([`Document::bounds`]).
    ///
    /// `/Redact` marks stay on the page, undrawn, unless `opts` sets
    /// [`include_redactions`](pdf_annots::FlattenOpts::include_redactions):
    /// flattening never removes the content under a mark, so drawing one would
    /// only make the page look redacted.
    ///
    /// An annotation that doesn't read, or whose appearance doesn't, stays on the
    /// page with its pop-up, and the plan lists it
    /// ([`unread`](pdf_annots::FlattenPlan::unread)): a caller that means to
    /// leave nothing interactive on the page looks there.
    ///
    /// In a tagged document (its catalog has a `/StructTreeRoot`), ask for what's
    /// drawn to be marked as artifacts
    /// ([`with_artifact`](pdf_annots::FlattenOpts::with_artifact)): nothing here
    /// looks for one, nor changes the structure tree.
    ///
    /// # Errors
    ///
    /// As [`build::flatten_page`] fails, or if flushing pending added pages
    /// fails.
    pub fn flatten_page(
        &mut self,
        page_id: ObjectId,
        opts: pdf_annots::FlattenOpts,
    ) -> Result<pdf_annots::FlattenPlan, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        let streams = self.read.as_ref().map(|r| r.streams as &dyn Streams);
        build::flatten_page(
            &mut self.doc,
            streams,
            page_id,
            opts,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// Appends an invisible `3 Tr` text layer for flat `words` (grouped into
    /// lines in the page's visible reading frame) onto `page_id`
    /// ([`build::add_invisible_text`]).
    ///
    /// Shared resources (including [`GlyphlessFont`](pdf_fonts::GlyphlessFont))
    /// are deduplicated across all pages of the document via its resource
    /// cache. The page's own streams stay as they are, so incremental updates
    /// remain compact, with the `q`s and `Q`s around them that put the layer
    /// in the page's own space whatever they leave unbalanced: they're read
    /// for that, within a budget of [`Document::bounds`].
    ///
    /// # Errors
    ///
    /// As [`build::add_invisible_text`] fails, or if flushing pending added
    /// pages fails.
    pub fn add_invisible_text(
        &mut self,
        page_id: ObjectId,
        words: &[pdf_gfx::PlacedWord],
        opts: &pdf_gfx::InvisibleTextOpts,
    ) -> Result<build::AddedInvisibleText, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        let streams = self.read.as_ref().map(|r| r.streams as &dyn Streams);
        build::add_invisible_text_in(
            &mut self.doc,
            streams,
            &mut self.written,
            page_id,
            words,
            opts,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// Appends an invisible `3 Tr` text layer for pre-grouped `lines` onto
    /// `page_id` ([`build::add_invisible_text_lines`]).
    ///
    /// # Errors
    ///
    /// As [`build::add_invisible_text_lines`] fails, or if flushing pending
    /// added pages fails.
    pub fn add_invisible_text_lines(
        &mut self,
        page_id: ObjectId,
        lines: &[pdf_gfx::PlacedLine],
        opts: &pdf_gfx::InvisibleTextOpts,
    ) -> Result<build::AddedInvisibleText, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        let streams = self.read.as_ref().map(|r| r.streams as &dyn Streams);
        build::add_invisible_text_lines_in(
            &mut self.doc,
            streams,
            &mut self.written,
            page_id,
            lines,
            opts,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// Strips matching invisible text or marked-content layers from `page_id`
    /// according to `opts` ([`build::strip_invisible_text`]), within a budget
    /// of [`Document::bounds`].
    ///
    /// # Errors
    ///
    /// As [`build::strip_invisible_text`] fails, or if flushing pending added
    /// pages fails.
    pub fn strip_invisible_text(
        &mut self,
        page_id: ObjectId,
        opts: &pdf_gfx::StripOpts,
    ) -> Result<build::StripSummary, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        let streams = self.read.as_ref().map(|r| r.streams as &dyn Streams);
        build::strip_invisible_text(
            &mut self.doc,
            streams,
            page_id,
            opts,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// Strips matching invisible text from `page_id` according to `strip_opts`
    /// and appends a fresh invisible text layer for `lines` according to
    /// `emit_opts` ([`build::replace_invisible_text`]), deduplicating shared
    /// resources across the document.
    ///
    /// # Errors
    ///
    /// As [`build::replace_invisible_text`] fails, or if flushing pending added
    /// pages fails.
    pub fn replace_invisible_text(
        &mut self,
        page_id: ObjectId,
        lines: &[pdf_gfx::PlacedLine],
        strip_opts: &pdf_gfx::StripOpts,
        emit_opts: &pdf_gfx::InvisibleTextOpts,
    ) -> Result<build::ReplaceSummary, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        let streams = self.read.as_ref().map(|r| r.streams as &dyn Streams);
        build::replace_invisible_text_in(
            &mut self.doc,
            streams,
            &mut self.written,
            page_id,
            lines,
            strip_opts,
            emit_opts,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// What `claims` says written as its catalog's metadata stream, an XMP
    /// packet, as [`build::claim`] writes it.
    ///
    /// ```
    /// use pdfs::prelude::*;
    ///
    /// let mut claims = Claims::default();
    /// claims.pdfua_part = Some("1".into());
    /// let mut doc = Document::new();
    /// doc.add_page(Rect::LETTER);
    /// doc.claim(&claims).unwrap();
    /// // A second packet would replace the first: refused.
    /// assert!(matches!(doc.claim(&claims), Err(pdfs::Error::HasMetadata)));
    /// let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
    /// assert_eq!(pdf.claims().unwrap(), Some(claims));
    /// ```
    ///
    /// # Errors
    ///
    /// As [`build::claim`] refuses, with nothing changed: no catalog, a
    /// catalog that names a `/Metadata` already ([`Error::HasMetadata`]),
    /// whose packet the claims' alone would replace, and a claim that
    /// wouldn't read back as it's given.
    pub fn claim(&mut self, claims: &Claims) -> Result<(), Error> {
        build::claim(&mut self.doc, claims).map(|_| ())
    }

    /// Writes `info` as an indirect `/Info` dictionary and binds it in the
    /// trailer ([`build::set_info`]).
    pub fn set_info(&mut self, info: &pdf_semantics::info::Info) -> ObjectId {
        build::set_info(&mut self.doc, info)
    }

    /// Writes `meta` as the catalog's `/Metadata` XMP packet stream
    /// ([`build::set_metadata`]).
    ///
    /// # Errors
    ///
    /// As [`build::set_metadata`] fails.
    pub fn set_metadata(&mut self, meta: &pdf_semantics::xmp::Metadata) -> Result<ObjectId, Error> {
        build::set_metadata(&mut self.doc, meta)
    }

    /// Flushes any pending added pages and writes `items` as the catalog's
    /// `/Outlines` bookmark hierarchy ([`build::set_outlines`]).
    ///
    /// # Errors
    ///
    /// As [`build::set_outlines`] fails, or if flushing pending pages fails.
    pub fn set_outlines(
        &mut self,
        items: &[pdf_semantics::outlines::OutlineNode],
    ) -> Result<ObjectId, Error> {
        if !self.added.is_empty() {
            self.place_pages(deflate())?;
        }
        build::set_outlines(&mut self.doc, items)
    }

    /// Writes `ranges` as the catalog's `/PageLabels` number tree
    /// ([`build::set_page_labels`]).
    ///
    /// # Errors
    ///
    /// As [`build::set_page_labels`] fails.
    pub fn set_page_labels(
        &mut self,
        ranges: &[pdf_semantics::labels::LabelRange],
    ) -> Result<(), Error> {
        build::set_page_labels(&mut self.doc, ranges)
    }

    /// Applies `view` (`/PageLayout`, `/PageMode`, `/Lang`, and
    /// `/ViewerPreferences`) onto the catalog ([`build::set_catalog_view`]).
    ///
    /// # Errors
    ///
    /// As [`build::set_catalog_view`] fails.
    pub fn set_catalog_view(
        &mut self,
        view: &pdf_semantics::viewer::CatalogView,
    ) -> Result<(), Error> {
        build::set_catalog_view(&mut self.doc, view)
    }

    /// Embeds `data` into the document under `/Names /EmbeddedFiles` (and `/AF`
    /// when `spec.relationship.is_some()`), returning the `/Filespec`
    /// [`ObjectId`] ([`build::add_embedded_file`]).
    ///
    /// # Errors
    ///
    /// As [`build::add_embedded_file`] fails.
    pub fn add_embedded_file(
        &mut self,
        spec: &pdf_semantics::files::NewEmbeddedFile,
        data: Vec<u8>,
    ) -> Result<ObjectId, Error> {
        build::add_embedded_file(
            &mut self.doc,
            spec,
            data,
            deflate(),
            &mut self.bounds.budget(),
        )
    }

    /// Each save after this encrypted as `protection` says, under a new
    /// encryption of revision 6, AES-256, its key and salts from the operating
    /// system (pdf-structure's [`Encryptor::create`]), whatever it was
    /// encrypted by before. An update can't change a file's encryption, so
    /// [`Document::save_update`] of an edited document is then refused.
    ///
    /// Revision 6 is PDF 2.0's (ISO 32000-2, 7.6.4.2). A save under it keeps
    /// the document's own version all the same, 1.7 for a new one, as PDFium
    /// and qpdf read it. So a checker that holds a file to its version finds
    /// four entries too new for 1.7: `/V 5`, `/R 6` and `/Length 256` in the
    /// encryption dictionary, and `/CFM /AESV3` in its crypt filter. Adobe's
    /// extension level 8 to PDF 1.7 defines them. A caller may declare it in
    /// the catalog's `/Extensions` (ISO 32000-2, 7.12), as
    /// `/ADBE << /BaseVersion /1.7 /ExtensionLevel 8 >>`; nothing here does.
    /// Or a caller saves the file as PDF 2.0 ([`Document::save_with`]), which
    /// then asks more ([`Document::save_with_to`]).
    ///
    /// # Errors
    ///
    /// [`Error::Protection`], where pdf-crypt makes no encryption of it: a
    /// password that isn't prepared, or is empty or too long, no password,
    /// permissions withheld where the owner's password is the user's, and the
    /// operating system's random number generator failing. Nothing changes.
    pub fn encrypt(&mut self, protection: &Protection<'_>) -> Result<(), Error> {
        self.encryptor = Some(Encryptor::create(protection).map_err(Error::Protection)?);
        Ok(())
    }

    /// Each save after this in the clear, whatever it was encrypted by: an
    /// edited document is saved under its file's own encryption unless this
    /// says otherwise.
    ///
    /// Nothing here holds a caller to what the file permits: an encrypted
    /// file opened by its user's password alone, which withholds changes or
    /// copying ([`Encryption::Opened`](pdf_structure::Encryption::Opened)'s
    /// `permissions`), is edited, saved, and saved in the clear by this: the
    /// encryption itself can't stop it, and ISO 32000-2 asks what processes a
    /// file to honour them (7.6.4.1), which here is the caller, which reads
    /// them, and which password opened the file (`by`), before it edits it.
    ///
    /// ```
    /// use pdfs::prelude::*;
    ///
    /// // A file encrypted by a password, opened by it and saved in the clear.
    /// let password = Password("secret").prepared().unwrap();
    /// let mut doc = Document::new();
    /// doc.add_page(Rect::LETTER);
    /// doc.encrypt(&Protection::new(&password)).unwrap();
    /// let file = doc.to_bytes().unwrap();
    /// let mut options = Options::DEFAULT;
    /// options.passwords = &[Password("secret")];
    /// let pdf = options.from_bytes(file).unwrap();
    /// let mut edited = pdf.edit().unwrap();
    /// edited.decrypt();
    /// let clear = pdfs::from_bytes(edited.to_bytes().unwrap()).unwrap();
    /// assert_eq!(*clear.encryption(), Encryption::None);
    /// ```
    pub fn decrypt(&mut self) {
        self.encryptor = None;
    }

    /// Each save after this under an edited file's own RC4 encryption writing
    /// what would put new plaintext under a keystream the file used, which is
    /// refused unless the caller says so: an update's object whose strings or
    /// data are new where the file's revisions had others, which leaks their
    /// XOR to whoever holds the file; what's so written is listed
    /// ([`Written::keystreams_reused`]). pdf-structure's
    /// [`Encryptor::reusing_rc4_keystreams`] says what that means. Under AES,
    /// or in the clear, it changes nothing. A whole file needs none of it, as
    /// it writes each object it writes anew at a fresh generation, but of a
    /// file whose later sections don't read, which this lets it write too,
    /// listed. It's how [`Document::save_linearized`] is told to reuse them
    /// too: it writes under the document's encryptor, as pdf-linearize's
    /// [`family::linearize`] writes under the one it's given, so neither
    /// reads [`family::Options::rc4`].
    pub fn reuse_rc4_keystreams(&mut self) {
        self.encryptor = self.encryptor.take().map(Encryptor::reusing_rc4_keystreams);
    }

    /// How [`Document::save`] writes it, for a caller to change one field and
    /// save with ([`Document::save_with`]): a cross-reference stream, what may
    /// go in an object stream in one, deflated by zlib-rs at level 6, on as
    /// many threads as the machine runs, and its header the document's own
    /// version, 1.7 for a new one, at least 1.5, which a cross-reference
    /// stream and object streams need (ISO 32000-2, 7.5.8); so a file of PDF
    /// 2.0 is written 2.0. A new encryption doesn't raise it
    /// ([`Document::encrypt`] says what that means). The rest as
    /// pdf-structure's [`write::Options::DEFAULT`].
    ///
    /// ```
    /// use pdfs::prelude::*;
    ///
    /// let mut doc = Document::new();
    /// doc.add_page(Rect::LETTER);
    /// // Saved as PDF 2.0, with every object at the top level.
    /// let mut options = doc.save_options();
    /// options.version = Version::new(2, 0);
    /// options.pack = None;
    /// let mut file = Vec::new();
    /// doc.save_with_to(&mut file, &options).unwrap();
    /// assert!(file.starts_with(b"%PDF-2.0"));
    /// assert_eq!(pdfs::from_bytes(file).unwrap().pages().unwrap().len(), 1);
    /// ```
    #[must_use]
    pub fn save_options(&self) -> write::Options<'static> {
        let mut options = write::Options::DEFAULT;
        options.kind = XrefKind::Stream;
        options.pack = Some(Pack::DEFAULT);
        options.deflate = deflate();
        options.version = self.doc.header_version().map_or(NEW, |v| v.max(STREAMS));
        options
    }

    /// How [`Document::save_linearized`] lays it out, for a caller to change:
    /// as [`Document::save_options`] writes it, cross-reference streams,
    /// object streams and zlib-rs, its header the document's version, at
    /// least 1.5; the first page where `/OpenAction` says; and within its
    /// bounds ([`Document::bounds`]), its page tree, name trees and plan
    /// spending a budget of them: an edited document's file's, as it was
    /// read, or the defaults for a new one. The rest as pdf-linearize's
    /// [`family::Options::DEFAULT`].
    /// Its `rc4` isn't read: [`Document::reuse_rc4_keystreams`] says it.
    #[must_use]
    pub fn linearize_options(&self) -> family::Options<'static> {
        let mut options = family::Options::DEFAULT;
        options.kind = XrefKind::Stream;
        options.pack = true;
        options.deflate = deflate();
        options.bounds = self.bounds;
        options
    }

    /// It, saved whole as [`Document::save_options`] says, at `path`:
    /// [`Document::save_with`].
    ///
    /// # Errors
    ///
    /// As [`Document::save_with`] fails.
    pub fn save(&mut self, path: impl AsRef<Path>) -> Result<Written, Error> {
        let options = self.save_options();
        self.save_with(path, &options)
    }

    /// It, saved whole as `options` say, at `path`, as
    /// [`Document::save_with_to`] writes it: in memory first, then over what
    /// the path holds, so a save refused leaves it as it was. It isn't a
    /// durable write: a failure as the path is written leaves it in part. The
    /// file a [`Pdf`](crate::Pdf) opened by its path reads by position isn't
    /// written over: a document edited from it, saved at its path, is refused,
    /// as that reading's later reads would read the new bytes at the old
    /// places. To change a file in place, read it into memory first,
    /// `pdfs::from_bytes(std::fs::read(path)?)`, whose `Pdf` holds its own
    /// bytes, or append an update to it ([`Document::save_update`]).
    ///
    /// ```
    /// use pdfs::prelude::*;
    ///
    /// let dir = tempfile::tempdir().unwrap();
    /// let path = dir.path().join("table.pdf");
    /// let mut doc = Document::new();
    /// doc.add_page(Rect::LETTER);
    /// // Listed by a cross-reference table, nothing in an object stream.
    /// let mut options = doc.save_options();
    /// options.kind = pdfs::pdf_structure::XrefKind::Table;
    /// options.pack = None;
    /// doc.save_with(&path, &options).unwrap();
    /// let pdf = pdfs::open(&path).unwrap();
    /// assert!(pdf.reading().trailer().stream.is_none());
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Document::save_with_to`] refuses, with nothing written; and
    /// [`Error::SameFile`] where `path` is the file the document's reading
    /// reads by position, as it is, and [`Error::Io`] where what's at `path`
    /// doesn't say whether it is, or doesn't take what's written.
    pub fn save_with(
        &mut self,
        path: impl AsRef<Path>,
        options: &write::Options<'_>,
    ) -> Result<Written, Error> {
        let mut out = Vec::new();
        let written = self.save_with_to(&mut out, options)?;
        self.write_over(path.as_ref(), &out)?;
        Ok(written)
    }

    /// It, saved whole as [`Document::save_options`] says, at the end of
    /// `out`: [`Document::save_with_to`].
    ///
    /// # Errors
    ///
    /// As [`Document::save_with_to`] refuses.
    pub fn save_to(&mut self, out: &mut Vec<u8>) -> Result<Written, Error> {
        let options = self.save_options();
        self.save_with_to(out, &options)
    }

    /// It, saved whole as [`Document::save_options`] says: the file's bytes.
    ///
    /// # Errors
    ///
    /// As [`Document::save_with_to`] refuses.
    pub fn to_bytes(&mut self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.save_to(&mut out)?;
        Ok(out)
    }

    /// It, saved whole as `options` say, at the end of `out`: the pages added
    /// written in first, then every object through pdf-structure's
    /// [`write::document`], encrypted as the document is, an edited one's
    /// objects as read copied from its file where they copy. What it wrote
    /// is said ([`Written`]). Saved under a version of PDF 2.0, it can go
    /// without two things PDF 2.0 asks for and earlier versions don't: a
    /// standard 14 font's widths, where a page added draws in one
    /// ([`Std14::dict`](pdf_fonts::Std14::dict) has none), and the trailer's
    /// `/ID` (ISO 32000-2, 7.5.5), which pdf-structure's writer gives a file
    /// only where it's encrypted or had one. Under a new encryption
    /// ([`Document::encrypt`]), its encryption dictionary has `/Length 256`,
    /// which PDF 2.0 deprecates and gives only for `/V` 2 and 3 (ISO 32000-2,
    /// 7.6.2).
    ///
    /// # Errors
    ///
    /// Refused, with nothing written: [`Error::Semantics`], pdf-semantics'
    /// [`PagesWrite`](pdf_semantics::Error::PagesWrite), where a new
    /// document has no page, or more than pdf-semantics' default cap on a
    /// tree; [`Error::NoCatalog`] and [`Error::NoPageTree`] where an edited
    /// one has no page tree to add a page to, or one whose `/Count` can't
    /// count the pages added, and [`Error::Unreadable`] or
    /// [`Error::Semantics`], pdf-semantics'
    /// [`Unreadable`](pdf_semantics::Error::Unreadable), where its catalog,
    /// or its page tree's root, `/Count` or `/Kids`, doesn't read for the
    /// caller's reason (pdf-semantics' [`pages::append`]); `Error::Embed`
    /// (with `embed`) where a font embedded in it isn't written, its program
    /// not cut to the glyphs drawn in it (pdf-fonts' `embed::write`), which
    /// it has no reason to be of a program `embed_font` took: a CFF program
    /// whose cut would hold a charstring past the 65,535 bytes it may be, its
    /// subroutines' numbers written anew for the cut, is written whole. But a
    /// CFF program cut whole, as `embed_font_with`'s options asked or as a
    /// cut was too long, is past the 256 MiB pdf-fonts' default budget gives
    /// a stream (`embed::Error::Limit`), or, so written after the cut, past
    /// the work it has left, which only a program whose opening took half of
    /// it can be (`embed::Error::Budget`); and [`Error::Write`] where
    /// pdf-structure's writer refuses, its file changed since it was read
    /// among it ([`write::Error::Changed`]).
    pub fn save_with_to(
        &mut self,
        out: &mut Vec<u8>,
        options: &write::Options<'_>,
    ) -> Result<Written, Error> {
        phase!(DEBUG, "save", pages = self.added.len());
        self.place(options.deflate)?;
        let from = self.from();
        Ok(write::document(
            out,
            &self.doc,
            self.encryptor.as_ref(),
            from,
            options,
        )?)
    }

    /// It, linearized as `options` say, at `path`, as
    /// [`Document::save_linearized_to`] writes it: in memory first, as
    /// [`Document::save_with`] writes a file.
    ///
    /// # Errors
    ///
    /// As [`Document::save_linearized_to`] refuses, with nothing written, and
    /// as [`Document::save_with`] fails at its path.
    pub fn save_linearized(
        &mut self,
        path: impl AsRef<Path>,
        options: &family::Options<'_>,
    ) -> Result<Linearized, Error> {
        let mut out = Vec::new();
        let linearized = self.save_linearized_to(&mut out, options)?;
        self.write_over(path.as_ref(), &out)?;
        Ok(linearized)
    }

    /// It, linearized as `options` say, at the end of `out`, through
    /// pdf-linearize's [`family::linearize`]: the pages added written in
    /// first, then every object it reaches laid out for reading over a
    /// network, encrypted as the document is. An edited RC4 file's own
    /// encryption puts no new plaintext under a keystream the file used
    /// unless [`Document::reuse_rc4_keystreams`] said so, and then lists
    /// what it so wrote ([`Linearized::keystreams_reused`]); as
    /// [`family::linearize`] writes under the encryptor it's given, it
    /// doesn't read `options.rc4`, which is [`family::linearize_bytes`]'.
    ///
    /// # Errors
    ///
    /// Refused, with nothing written, as a whole save is
    /// ([`Document::save_with_to`]) for its pages and the fonts embedded in
    /// it (`Error::Embed`), and as
    /// [`family::linearize`] refuses ([`Error::Linearize`]), a string or
    /// stream at a keystream an RC4 file used among it.
    pub fn save_linearized_to(
        &mut self,
        out: &mut Vec<u8>,
        options: &family::Options<'_>,
    ) -> Result<Linearized, Error> {
        phase!(DEBUG, "save_linearized", pages = self.added.len());
        self.place(options.deflate)?;
        let from = self.from();
        let encryptor = self.encryptor.as_ref();
        Ok(family::linearize(out, &self.doc, encryptor, from, options)?)
    }

    /// What it changed since it was read, appended as an update to the file
    /// at `path` (ISO 32000-2, 7.5.6), as [`Document::save_update_to`] writes
    /// it: only where that file holds the file read, as long as it was and
    /// its last `startxref` the same (pdf-structure's [`Base::holds`]), so
    /// the file read itself, or a copy of it made first
    /// (`std::fs::copy(read, path)`), and never a file that changed since.
    /// None, and nothing written, where nothing changed. It isn't a durable
    /// write: a failure as it's appended leaves part of an update after the
    /// file's last `%%EOF`, which a reader reads past; and what keeps another
    /// writer off the file between its check and the append is the caller's.
    /// The file read then holds the update, so the document's base isn't it:
    /// an update after this one is made by reading the file again. Appended to
    /// the file a [`Pdf`](crate::Pdf) opened by its path reads by position, it
    /// changes that file under its reading, which reads on as it was where it
    /// was, but which no save copies from after
    /// ([`write::Error::Changed`]). Only on Unix and Windows, where a file is
    /// read by position.
    ///
    /// # Errors
    ///
    /// Refused with nothing written, as [`Document::save_update_to`] refuses,
    /// and [`Error::NotTheBase`] where the file at `path` doesn't hold the
    /// file read; [`Error::Io`] where it doesn't open, or doesn't take what's
    /// appended.
    #[cfg(any(unix, windows))]
    pub fn save_update(&mut self, path: impl AsRef<Path>) -> Result<Option<Written>, Error> {
        use std::io::Write as _;

        let base = self.base()?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(path)?;
        let there = pdf_structure::read::FileBytes::new(file.try_clone()?)?;
        if !base.holds(&there)? {
            return Err(Error::NotTheBase);
        }
        let mut out = Vec::new();
        let Some(written) = self.save_update_to(&mut out)? else {
            return Ok(None);
        };
        (&file).write_all(&out)?;
        Ok(Some(written))
    }

    /// What it changed since it was read, as an update after the file read,
    /// at the end of `out`, through pdf-structure's [`write::update`]: the
    /// pages added written in first, then each object built or changed since,
    /// what's as read passed over as the file holds it, encrypted as the file
    /// is, a section listing only those whose `/Prev` is the file's last; so
    /// `out` is the update alone, which goes after the file read, or a copy of
    /// it. None, and nothing written, where nothing changed. Its positions
    /// count from the file's start, as an update's do, wherever it starts in
    /// `out`.
    ///
    /// # Errors
    ///
    /// Refused, with nothing written: [`Error::NotRead`] for a document no
    /// file was read for; [`Error::Write`] where its file has no base an
    /// update goes after (one read by scanning, [`write::Error::Unsound`]),
    /// and where pdf-structure's writer refuses the update: under an
    /// encryption that isn't the file's ([`write::Error::Unmatched`]), as
    /// after [`Document::encrypt`], and under the file's own RC4 encryption a
    /// string or stream that would be new at a keystream the file used,
    /// unless [`Document::reuse_rc4_keystreams`] said so; and as a whole save
    /// is ([`Document::save_with_to`]) for its pages and the fonts embedded
    /// in it (`Error::Embed`).
    pub fn save_update_to(&mut self, out: &mut Vec<u8>) -> Result<Option<Written>, Error> {
        phase!(DEBUG, "save_update", pages = self.added.len());
        let base = self.base()?;
        let options = self.save_options();
        self.place(options.deflate)?;
        let bodies = write::bodies(&self.doc);
        let from = self.from();
        let encryptor = self.encryptor.as_ref();
        Ok(write::update(
            out, &base, bodies, encryptor, from, &options,
        )?)
    }

    /// It, each save after this under `encryptor`: the fuzz body's new
    /// encryption, which the test writer draws from its input.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn encrypted_by(&mut self, encryptor: Encryptor) {
        self.encryptor = Some(encryptor);
    }

    /// What its objects as read are copied from: the reading of an edited
    /// document's file.
    fn from(&self) -> Option<&'p dyn ReadFrom> {
        self.read.as_ref().map(|read| read.from)
    }

    /// The file an update goes after.
    fn base(&self) -> Result<Base, Error> {
        let read = self.read.as_ref().ok_or(Error::NotRead)?;
        read.base.clone().map_err(Error::Write)
    }

    /// `out` written over what `path` holds, unless that's the file the
    /// document's reading reads by position. A file changed in place since
    /// it was read isn't that file by its [`Identity`], but a save of the
    /// document has refused it before ([`write::Error::Changed`]), as its
    /// reading asks its source whether it changed.
    fn write_over(&self, path: &Path, out: &[u8]) -> Result<(), Error> {
        let read = self.read.as_ref().and_then(|read| read.identity.as_ref());
        if let Some(identity) = read {
            match Identity::of(path) {
                Ok(there) if there == *identity => return Err(Error::SameFile),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::Io(error)),
            }
        }
        std::fs::write(path, out)?;
        Ok(())
    }

    /// What a save writes in before it writes the file: the fonts embedded
    /// in it, each as its glyphs drawn by now say, at the numbers it was
    /// written at before (`Kept::write`); then the pages added
    /// (`place_pages`). A font refused leaves the pages added.
    fn place(&mut self, deflate: Deflate) -> Result<(), Error> {
        #[cfg(feature = "embed")]
        for font in &mut self.fonts {
            font.write(&mut self.doc, deflate)?;
        }
        self.place_pages(deflate)
    }

    /// The pages added written in, as their content deflated by `deflate`:
    /// a new document's page tree written anew over every page, or an edited
    /// one's added as kids of its page tree's root. Each page is written in
    /// alone, so one refused leaves those before it in and the rest added.
    /// The fonts embedded in it aren't written: a save writes them, as their
    /// glyphs drawn by then say.
    fn place_pages(&mut self, deflate: Deflate) -> Result<(), Error> {
        match self.read {
            None => self.place_new(deflate),
            Some(_) => self.place_edited(deflate),
        }
    }

    /// A new document's pages written in, and its page tree written anew
    /// over them all where one was added.
    fn place_new(&mut self, deflate: Deflate) -> Result<(), Error> {
        if self.placed.is_empty() && self.added.is_empty() {
            return Err(pages::WriteError::NoPages.into());
        }
        while let Some(added) = self.added.front() {
            let (doc, written) = (&mut self.doc, &mut self.written);
            let page = build::page(doc, written, added.media_box, &added.writer, deflate)?;
            self.added.pop_front();
            self.placed.push(self.doc.add(page));
            self.stale = true;
        }
        if !self.stale {
            return Ok(());
        }
        let doc = &mut self.doc;
        let mut old = self.nodes.iter().copied();
        let ids = || old.next().unwrap_or_else(|| doc.new_id());
        let tree = pages::write(&self.placed, pages::FANOUT, ids)?;
        let numbered: Vec<ObjectId> = tree.nodes.iter().map(|(id, _)| *id).collect();
        for &id in &self.nodes {
            if !numbered.contains(&id) {
                self.doc.remove(id);
            }
        }
        for (id, node) in tree.nodes {
            self.doc.set(id, node);
        }
        for (&page, &parent) in self.placed.iter().zip(&tree.parents) {
            if let Some(page) = self.doc.get_dict_mut(page) {
                page.set("Parent", parent);
            }
        }
        if let Some(catalog) = self.doc.catalog_mut() {
            catalog.set("Pages", tree.root);
        }
        self.nodes = numbered;
        self.stale = false;
        Ok(())
    }

    /// An edited document's pages written in, each a kid of its page tree's
    /// root after those it has, its `/Count` one more each, and with every
    /// attribute a page inherits its own: pdf-semantics' [`pages::append`],
    /// which finds the root and reads it by the read triage. Each page is
    /// numbered as it's made, after its content and its resources and
    /// before the next page's, as a new document's are. A tree no page can
    /// be added to, or whose catalog or root doesn't read for the caller's
    /// reason, is refused before any page is made. A page that isn't made
    /// leaves those made before it written in, and it and the rest waiting;
    /// a `/Count` that can't count those made is refused with none of them
    /// written in, all waiting.
    fn place_edited(&mut self, deflate: Deflate) -> Result<(), Error> {
        if self.added.is_empty() {
            return Ok(());
        }
        let catalog = build::catalog_at(&self.doc)?.ok_or(Error::NoCatalog)?;
        // Whether the tree takes a page, before one's made.
        pages::append(&mut self.doc, catalog, Vec::new()).map_err(build::semantics_error)?;
        let mut made = Vec::new();
        let mut failed = None;
        for added in &self.added {
            let (doc, written) = (&mut self.doc, &mut self.written);
            match build::page(doc, written, added.media_box, &added.writer, deflate) {
                Ok(mut page) => {
                    // Named where the page's `/Parent` is written, before
                    // what it would inherit; the append sets it.
                    page.set("Parent", Object::null());
                    page.set("CropBox", build::rect(added.media_box));
                    page.set("Rotate", 0);
                    made.push((self.doc.new_id(), page));
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }
        let placed = made.len();
        pages::append(&mut self.doc, catalog, made).map_err(build::semantics_error)?;
        self.added.drain(..placed);
        match failed {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
}

/// A document is an object store (pdf-objects' [`ObjectStore`]) of its
/// structure's objects as they stand ([`Document::structure`]), so a plan of
/// pdf-annots' or pdf-forms' is applied to it directly: an object is read
/// as its structure resolves it, a new number given as
/// [`pdf_structure::Document::new_id`] gives one, never a number reserved
/// for a font embedded in it, and an object put as
/// [`pdf_structure::Document::set`] puts one. It's what
/// [`Document::structure_mut`] edits: pages added are in it once
/// [`Document::page_ids`] or a save has placed them, which a caller needs
/// for a page's number anyway, and a font embedded once a save has written
/// it.
///
/// A stream put is held, and saved, as given: one that names no filter is
/// written uncompressed, where [`Document::add_annot`] and
/// [`Document::flatten_page`] deflate each new stream they write. A caller
/// that applies a plan keeps a cache of its own of the resources it writes
/// (pdf-content-streams' [`Res::object_in`]), apart from the one the
/// document keeps for its pages and its annotations, so a resource both
/// write is written once by each.
///
/// ```
/// use std::collections::HashMap;
///
/// use pdfs::annots::TextIcon;
/// use pdfs::objects::store::ObjectStore;
/// use pdfs::prelude::*;
///
/// let mut doc = Document::new();
/// doc.add_page(Rect::LETTER);
/// // The page is in the store once it's placed.
/// let page = doc.page_ids().unwrap()[0].unwrap();
/// let note = BuiltAnnot::text_note(
///     Rect::new(72.0, 700.0, 96.0, 724.0),
///     "Check this",
///     TextIcon::Comment,
///     AnnotColor::Gray(0.0),
/// );
/// // Applied straight into the document, through a cache of its own.
/// let annot = note.apply(&mut doc, page, &mut HashMap::new()).unwrap();
/// let dict = doc.lookup(annot).unwrap().unwrap().as_dict().unwrap();
/// let appearance = dict.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap();
/// let appearance = doc.lookup(appearance.as_reference().unwrap()).unwrap().unwrap();
/// // Held as given: no filter.
/// assert!(!appearance.as_stream().unwrap().dict.has(b"Filter"));
///
/// let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
/// let pages = pdf.pages().unwrap();
/// assert_eq!(pages.get(0).unwrap().annots().unwrap().len(), 1);
/// ```
impl ObjectStore for Document<'_> {
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable> {
        self.doc.lookup(id)
    }

    fn reserve(&mut self) -> ObjectId {
        self.doc.new_id()
    }

    fn put(&mut self, id: ObjectId, object: Object) {
        self.doc.set(id, object);
    }

    fn add(&mut self, object: Object) -> ObjectId {
        self.doc.add(object)
    }
}

/// The deflation a save does unless it's told otherwise: zlib-rs at level 6,
/// as PDFium's zlib inflates what it reads.
const fn deflate() -> Deflate {
    let mut deflate = Deflate::DEFAULT;
    deflate.backend = Backend::ZlibRs;
    deflate.level = Level::DEFAULT;
    deflate
}
