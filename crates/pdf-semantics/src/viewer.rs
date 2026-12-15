//! Catalog display properties and `/ViewerPreferences`
//! (ISO 32000-2, §7.7.2 Table 29 and §12.2 Table 147).
//!
//! [`read`] inspects catalog `/PageLayout`, `/PageMode`, `/Lang`, and
//! `/ViewerPreferences`, reporting malformed entries via [`Fault`] while
//! preserving PDFium's `FPDF_VIEWERREF_*`, `FPDFDoc_GetPageMode` and
//! `FPDFCatalog_GetLanguage` defaults. A key no getter of PDFium's reads,
//! `/PageLayout` and the preferences' booleans, is read as ISO 32000-2
//! reads it by either rules. [`write_prefs`] and [`apply_catalog`] serialize them back onto a
//! catalog dictionary.

use std::fmt;

use pdf_objects::fault::{Place, Sink};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::ObjectStore;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Unreadable, dict};

use crate::info::len;
use crate::phases::phase;
use crate::{Entries, Fault};

/// Catalog `/PageLayout` page arrangement (ISO 32000-2 §7.7.2 Table 29).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PageLayout {
    /// `/SinglePage` (default): display one page at a time.
    #[default]
    SinglePage,
    /// `/OneColumn`: display pages in one continuous column.
    OneColumn,
    /// `/TwoColumnLeft`: two columns, odd-numbered pages on the left.
    TwoColumnLeft,
    /// `/TwoColumnRight`: two columns, odd-numbered pages on the right.
    TwoColumnRight,
    /// `/TwoPageLeft`: two pages at a time, odd-numbered pages on the left.
    TwoPageLeft,
    /// `/TwoPageRight`: two pages at a time, odd-numbered pages on the right.
    TwoPageRight,
}

impl PageLayout {
    /// Parses a `/PageLayout` name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"SinglePage" => Some(Self::SinglePage),
            b"OneColumn" => Some(Self::OneColumn),
            b"TwoColumnLeft" => Some(Self::TwoColumnLeft),
            b"TwoColumnRight" => Some(Self::TwoColumnRight),
            b"TwoPageLeft" => Some(Self::TwoPageLeft),
            b"TwoPageRight" => Some(Self::TwoPageRight),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::SinglePage => "SinglePage",
            Self::OneColumn => "OneColumn",
            Self::TwoColumnLeft => "TwoColumnLeft",
            Self::TwoColumnRight => "TwoColumnRight",
            Self::TwoPageLeft => "TwoPageLeft",
            Self::TwoPageRight => "TwoPageRight",
        }
    }
}

/// Catalog `/PageMode` initial panel state (ISO 32000-2 §7.7.2 Table 29).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PageMode {
    /// `/UseNone` (default): neither document outline nor thumbnail images visible.
    #[default]
    UseNone,
    /// `/UseOutlines`: document outline visible.
    UseOutlines,
    /// `/UseThumbs`: thumbnail images visible.
    UseThumbs,
    /// `/FullScreen`: full-screen mode with no menu bar or window controls.
    FullScreen,
    /// `/UseOC`: optional content group panel visible.
    UseOc,
    /// `/UseAttachments`: attachments panel visible.
    UseAttachments,
}

impl PageMode {
    /// Parses a `/PageMode` name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"UseNone" => Some(Self::UseNone),
            b"UseOutlines" => Some(Self::UseOutlines),
            b"UseThumbs" => Some(Self::UseThumbs),
            b"FullScreen" => Some(Self::FullScreen),
            b"UseOC" => Some(Self::UseOc),
            b"UseAttachments" => Some(Self::UseAttachments),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::UseNone => "UseNone",
            Self::UseOutlines => "UseOutlines",
            Self::UseThumbs => "UseThumbs",
            Self::FullScreen => "FullScreen",
            Self::UseOc => "UseOC",
            Self::UseAttachments => "UseAttachments",
        }
    }
}

/// `/NonFullScreenPageMode` in `/ViewerPreferences` (ISO 32000-2 §12.2 Table 147).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NonFullScreenPageMode {
    /// `/UseNone` (default).
    #[default]
    UseNone,
    /// `/UseOutlines`.
    UseOutlines,
    /// `/UseThumbs`.
    UseThumbs,
    /// `/UseOC`.
    UseOc,
}

impl NonFullScreenPageMode {
    /// Parses a `/NonFullScreenPageMode` name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"UseNone" => Some(Self::UseNone),
            b"UseOutlines" => Some(Self::UseOutlines),
            b"UseThumbs" => Some(Self::UseThumbs),
            b"UseOC" => Some(Self::UseOc),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::UseNone => "UseNone",
            Self::UseOutlines => "UseOutlines",
            Self::UseThumbs => "UseThumbs",
            Self::UseOc => "UseOC",
        }
    }
}

/// Predominant reading order (`/Direction`, ISO 32000-2 §12.2 Table 147).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Direction {
    /// `/L2R` (default): left-to-right.
    #[default]
    L2R,
    /// `/R2L`: right-to-left (including vertical writing systems).
    R2L,
}

impl Direction {
    /// Parses a `/Direction` name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"L2R" => Some(Self::L2R),
            b"R2L" => Some(Self::R2L),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::L2R => "L2R",
            Self::R2L => "R2L",
        }
    }
}

/// Page boundary box name (`/ViewArea`, `/ViewClip`, `/PrintArea`, `/PrintClip`,
/// ISO 32000-2 §12.2 Table 147).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PageBoundary {
    /// `/MediaBox`.
    MediaBox,
    /// `/CropBox` (default).
    #[default]
    CropBox,
    /// `/BleedBox`.
    BleedBox,
    /// `/TrimBox`.
    TrimBox,
    /// `/ArtBox`.
    ArtBox,
}

impl PageBoundary {
    /// Parses a boundary box name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"MediaBox" => Some(Self::MediaBox),
            b"CropBox" => Some(Self::CropBox),
            b"BleedBox" => Some(Self::BleedBox),
            b"TrimBox" => Some(Self::TrimBox),
            b"ArtBox" => Some(Self::ArtBox),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::MediaBox => "MediaBox",
            Self::CropBox => "CropBox",
            Self::BleedBox => "BleedBox",
            Self::TrimBox => "TrimBox",
            Self::ArtBox => "ArtBox",
        }
    }
}

/// Print scaling preference (`/PrintScaling`, ISO 32000-2 §12.2 Table 147).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PrintScaling {
    /// `/AppDefault` (default; `FPDF_VIEWERREF_GetPrintScaling` returns `true`).
    #[default]
    AppDefault,
    /// `/None`: print without page scaling (`FPDF_VIEWERREF_GetPrintScaling` returns `false`).
    None,
}

impl PrintScaling {
    /// Parses a `/PrintScaling` name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"AppDefault" => Some(Self::AppDefault),
            b"None" => Some(Self::None),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::AppDefault => "AppDefault",
            Self::None => "None",
        }
    }
}

/// Duplex paper handling (`/Duplex`, ISO 32000-2 §12.2 Table 147).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Duplex {
    /// `/Simplex` (`FPDF_DUPLEXTYPE::Simplex = 1`): print single-sided.
    Simplex,
    /// `/DuplexFlipShortEdge` (`FPDF_DUPLEXTYPE::DuplexFlipShortEdge = 2`).
    DuplexFlipShortEdge,
    /// `/DuplexFlipLongEdge` (`FPDF_DUPLEXTYPE::DuplexFlipLongEdge = 3`).
    DuplexFlipLongEdge,
}

impl Duplex {
    /// Parses a `/Duplex` name token.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"Simplex" => Some(Self::Simplex),
            b"DuplexFlipShortEdge" => Some(Self::DuplexFlipShortEdge),
            b"DuplexFlipLongEdge" => Some(Self::DuplexFlipLongEdge),
            _ => None,
        }
    }

    /// PDF name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Simplex => "Simplex",
            Self::DuplexFlipShortEdge => "DuplexFlipShortEdge",
            Self::DuplexFlipLongEdge => "DuplexFlipLongEdge",
        }
    }

    /// PDFium `FPDF_DUPLEXTYPE` integer (`1`..=`3`).
    #[must_use]
    pub const fn pdfium_code(self) -> i32 {
        match self {
            Self::Simplex => 1,
            Self::DuplexFlipShortEdge => 2,
            Self::DuplexFlipLongEdge => 3,
        }
    }
}

/// Decoded `/ViewerPreferences` dictionary (ISO 32000-2 §12.2 Table 147).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ViewerPrefs {
    /// `/HideToolbar` (`false` by default).
    pub hide_toolbar: bool,
    /// `/HideMenubar` (`false` by default).
    pub hide_menubar: bool,
    /// `/HideWindowUI` (`false` by default).
    pub hide_window_ui: bool,
    /// `/FitWindow` (`false` by default).
    pub fit_window: bool,
    /// `/CenterWindow` (`false` by default).
    pub center_window: bool,
    /// `/DisplayDocTitle` (`false` by default; required `true` by PDF/UA-1).
    pub display_doc_title: bool,
    /// `/NonFullScreenPageMode`.
    pub non_full_screen_page_mode: Option<NonFullScreenPageMode>,
    /// `/Direction`.
    pub direction: Option<Direction>,
    /// `/ViewArea`.
    pub view_area: Option<PageBoundary>,
    /// `/ViewClip`.
    pub view_clip: Option<PageBoundary>,
    /// `/PrintArea`.
    pub print_area: Option<PageBoundary>,
    /// `/PrintClip`.
    pub print_clip: Option<PageBoundary>,
    /// `/PrintScaling`.
    pub print_scaling: Option<PrintScaling>,
    /// `/Duplex`.
    pub duplex: Option<Duplex>,
    /// `/PickTrayByPDFSize`.
    pub pick_tray_by_pdf_size: Option<bool>,
    /// `/PrintPageRange` raw 1-based integers (ISO 32000-2 §12.2: pairs of
    /// 1-based `[first, last]` page numbers, capped to 4,096 elements).
    pub print_page_range: Vec<i32>,
    /// `/NumCopies` (`None` when absent; PDFium defaults `FPDF_VIEWERREF_GetNumCopies` to `1`).
    pub num_copies: Option<i32>,
}

impl ViewerPrefs {
    /// Returns whether print scaling is enabled (`true` unless
    /// `self.print_scaling == Some(PrintScaling::None)`), matching
    /// `FPDF_VIEWERREF_GetPrintScaling`.
    #[must_use]
    pub fn print_scaling_enabled(&self) -> bool {
        self.print_scaling != Some(PrintScaling::None)
    }

    /// Effective copy count: `1`, the usual default, when `/NumCopies` is
    /// absent. `FPDF_VIEWERREF_GetNumCopies` gives `0` there, where the
    /// catalog has a `/ViewerPreferences` dictionary, and `1` where it has
    /// none.
    #[must_use]
    pub fn effective_num_copies(&self) -> i32 {
        self.num_copies.unwrap_or(1)
    }
}

/// Combined catalog display settings (`/PageLayout`, `/PageMode`, `/Lang`, and
/// `/ViewerPreferences`).
///
/// Its `Debug` implementation reports `lang`'s byte length rather than the raw
/// language string.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CatalogView {
    /// Catalog `/PageLayout`, if present and valid.
    pub page_layout: Option<PageLayout>,
    /// Catalog `/PageMode`, if present and valid.
    pub page_mode: Option<PageMode>,
    /// Catalog `/Lang` BCP 47 language tag, if present.
    pub lang: Option<String>,
    /// Catalog `/ViewerPreferences`, if present and a dictionary.
    pub viewer_prefs: Option<ViewerPrefs>,
}

impl fmt::Debug for CatalogView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogView")
            .field("page_layout", &self.page_layout)
            .field("page_mode", &self.page_mode)
            .field("lang", &len(&self.lang))
            .field("viewer_prefs", &self.viewer_prefs)
            .finish()
    }
}

const MAX_PRINT_RANGE_ELEMENTS: usize = 4096;

/// Reads catalog display entries (`/PageLayout`, `/PageMode`, `/Lang`, and
/// `/ViewerPreferences`) from `catalog`.
///
/// # Errors
///
/// Returns [`Unreadable`] on reader caps, locked objects/strings, or reference
/// loops.
pub fn read<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    sink: &mut S,
) -> Result<CatalogView, Unreadable> {
    let mut read = Entries {
        objects,
        rules,
        sink,
    };
    // No getter of PDFium's reads `/PageLayout`: it's read as ISO 32000-2
    // reads it by either rules, a name through its chain of references.
    let page_layout = enum_entry_by(
        &mut read,
        catalog,
        None,
        "PageLayout",
        Rules::Iso,
        PageLayout::from_name,
    )?;
    let page_mode = page_mode(&mut read, catalog)?;
    let lang = read.text(
        catalog,
        None,
        "Lang",
        Fault::ViewerPrefWrongType { key: "Lang" },
    )?;
    let viewer_prefs =
        match read.dict(catalog, None, "ViewerPreferences", Fault::ViewerPrefInvalid)? {
            Some((dict, id)) => Some(read_prefs(&mut read, dict, id)?),
            None => None,
        };

    phase!(DEBUG, "viewer::read", has_prefs = viewer_prefs.is_some());
    Ok(CatalogView {
        page_layout,
        page_mode,
        lang,
        viewer_prefs,
    })
}

/// The entries of `/ViewerPreferences`, `dict`, each read as PDFium reads
/// it by its rules: the names it gives by `FPDF_VIEWERREF_GetName` in place
/// (`GetObjectFor`), `/PrintScaling` and `/Duplex` as byte strings
/// (`GetByteStringFor`, one reference), `/NumCopies` and each page of
/// `/PrintPageRange` as integers (`GetIntegerFor`, `GetIntegerAt`), and the
/// range as an array (`GetArrayFor`). PDFium reads none of the booleans, so
/// each is read as ISO 32000-2 reads it, through its references, by either
/// rules.
fn read_prefs<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
) -> Result<ViewerPrefs, Unreadable> {
    let flag = |read: &mut Entries<'_, R, S>, key| {
        let wrong = Fault::ViewerPrefWrongType { key };
        read.bool_by(dict, within, key, Rules::Iso, wrong)
    };
    let hide_toolbar = flag(read, "HideToolbar")?.unwrap_or(false);
    let hide_menubar = flag(read, "HideMenubar")?.unwrap_or(false);
    let hide_window_ui = flag(read, "HideWindowUI")?.unwrap_or(false);
    let fit_window = flag(read, "FitWindow")?.unwrap_or(false);
    let center_window = flag(read, "CenterWindow")?.unwrap_or(false);
    let display_doc_title = flag(read, "DisplayDocTitle")?.unwrap_or(false);
    let pick_tray_by_pdf_size = flag(read, "PickTrayByPDFSize")?;
    let non_full_screen_page_mode = enum_entry(
        read,
        dict,
        within,
        "NonFullScreenPageMode",
        NonFullScreenPageMode::from_name,
    )?;
    let direction = enum_entry(read, dict, within, "Direction", Direction::from_name)?;
    let view_area = enum_entry(read, dict, within, "ViewArea", PageBoundary::from_name)?;
    let view_clip = enum_entry(read, dict, within, "ViewClip", PageBoundary::from_name)?;
    let print_area = enum_entry(read, dict, within, "PrintArea", PageBoundary::from_name)?;
    let print_clip = enum_entry(read, dict, within, "PrintClip", PageBoundary::from_name)?;
    let print_scaling = word_entry(read, dict, within, "PrintScaling", PrintScaling::from_name)?;
    let duplex = word_entry(read, dict, within, "Duplex", Duplex::from_name)?;

    let mut print_page_range = Vec::new();
    let wrong = Fault::ViewerPrefWrongType {
        key: "PrintPageRange",
    };
    if let Some((items, id, at)) = read.array(dict, within, "PrintPageRange", wrong)? {
        if items.is_empty() || items.len() % 2 != 0 {
            say(read.sink, id, at, Fault::ViewerPrefInvalid);
        }
        for item in items.iter().take(MAX_PRINT_RANGE_ELEMENTS) {
            let Some(n) = read.integer_of(item, id, wrong)? else {
                continue;
            };
            if n < 1 {
                say(read.sink, id, item.at(), Fault::ViewerPrefInvalid);
            }
            print_page_range.push(n);
        }
    }

    let wrong = Fault::ViewerPrefWrongType { key: "NumCopies" };
    let num_copies = read.integer(dict, within, "NumCopies", wrong)?;
    if let Some(n) = num_copies
        && n < 1
    {
        let at = dict.get(b"NumCopies").and_then(Object::at);
        say(read.sink, within, at, wrong);
    }

    Ok(ViewerPrefs {
        hide_toolbar,
        hide_menubar,
        hide_window_ui,
        fit_window,
        center_window,
        display_doc_title,
        non_full_screen_page_mode,
        direction,
        view_area,
        view_clip,
        print_area,
        print_clip,
        print_scaling,
        duplex,
        pick_tray_by_pdf_size,
        print_page_range,
        num_copies,
    })
}

/// `key` as a name ([`Entries::name`]: in place by PDFium's rules, as
/// `FPDF_VIEWERREF_GetName` reads it) and what `parse` makes of it; none
/// where it's no name `parse` knows, which is told.
fn enum_entry<'o, T, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    parse: fn(&[u8]) -> Option<T>,
) -> Result<Option<T>, Unreadable> {
    let rules = read.rules;
    enum_entry_by(read, dict, within, key, rules, parse)
}

/// `key` as a name by `rules` ([`Entries::name_by`]) and what `parse` makes
/// of it, as [`enum_entry`] reads one by the entries' rules.
fn enum_entry_by<'o, T, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    rules: Rules,
    parse: fn(&[u8]) -> Option<T>,
) -> Result<Option<T>, Unreadable> {
    let wrong = Fault::ViewerPrefWrongType { key };
    let Some(name) = read.name_by(dict, within, key, rules, wrong)? else {
        return Ok(None);
    };
    let parsed = parse(name);
    if parsed.is_none() {
        let at = dict.get(key.as_bytes()).and_then(Object::at);
        say(read.sink, within, at, wrong);
    }
    Ok(parsed)
}

/// The catalog's `/PageMode` as the rules read it: by ISO 32000-2's a name
/// through its chain of references (Table 29); by PDFium's as
/// `FPDFDoc_GetPageMode` reads it (as of chromium/8152), the entry's
/// `GetString`, through one reference, a name's or a string's bytes or a
/// number's text, compared without case ([`page_mode_word`]), what gives no
/// word read as empty, `UseNone`. None where it's absent, or no mode, which
/// is told.
fn page_mode<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    catalog: &'o Dict,
) -> Result<Option<PageMode>, Unreadable> {
    let key = "PageMode";
    if read.rules == Rules::Iso {
        return enum_entry(read, catalog, None, key, PageMode::from_name);
    }
    let wrong = Fault::ViewerPrefWrongType { key };
    let word = read.byte_string(catalog, None, key, wrong)?;
    let Some(written) = catalog.get(key.as_bytes()) else {
        return Ok(None);
    };
    let mode = page_mode_word(word.as_deref().unwrap_or_default());
    if mode.is_none() {
        say(read.sink, None, written.at(), wrong);
    }
    Ok(mode)
}

/// A `/PageMode` word as `FPDFDoc_GetPageMode` compares it (as of
/// chromium/8152): a mode's name without case, and empty `UseNone`.
fn page_mode_word(word: &[u8]) -> Option<PageMode> {
    if word.is_empty() {
        return Some(PageMode::UseNone);
    }
    let modes = [
        PageMode::UseNone,
        PageMode::UseOutlines,
        PageMode::UseThumbs,
        PageMode::FullScreen,
        PageMode::UseOc,
        PageMode::UseAttachments,
    ];
    (modes.into_iter()).find(|mode| word.eq_ignore_ascii_case(mode.as_name().as_bytes()))
}

/// `key` as a word, a name's by ISO's rules and a byte string's by PDFium's
/// ([`Entries::byte_string`], as `GetByteStringFor` reads it), and what
/// `parse` makes of it; none where it's no word `parse` knows, which is told.
fn word_entry<'o, T, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    parse: fn(&[u8]) -> Option<T>,
) -> Result<Option<T>, Unreadable> {
    if read.rules == Rules::Iso {
        return enum_entry(read, dict, within, key, parse);
    }
    let wrong = Fault::ViewerPrefWrongType { key };
    let Some(word) = read.byte_string(dict, within, key, wrong)? else {
        return Ok(None);
    };
    let parsed = parse(&word);
    if parsed.is_none() {
        let at = dict.get(key.as_bytes()).and_then(Object::at);
        say(read.sink, within, at, wrong);
    }
    Ok(parsed)
}

fn say<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    id: Option<ObjectId>,
    at: Option<Span>,
    fault: Fault,
) {
    if sink.wants() {
        sink.fault(Place::new(id, at), fault);
    }
}

/// Serializes `prefs` into a `/ViewerPreferences` dictionary (omitting default
/// `false`/`None` entries).
#[must_use]
pub fn write_prefs(prefs: &ViewerPrefs) -> Dict {
    let mut d = dict! {};
    if prefs.hide_toolbar {
        d.set("HideToolbar", true);
    }
    if prefs.hide_menubar {
        d.set("HideMenubar", true);
    }
    if prefs.hide_window_ui {
        d.set("HideWindowUI", true);
    }
    if prefs.fit_window {
        d.set("FitWindow", true);
    }
    if prefs.center_window {
        d.set("CenterWindow", true);
    }
    if prefs.display_doc_title {
        d.set("DisplayDocTitle", true);
    }
    if let Some(m) = prefs.non_full_screen_page_mode {
        d.set("NonFullScreenPageMode", Object::name(m.as_name()));
    }
    if let Some(dir) = prefs.direction {
        d.set("Direction", Object::name(dir.as_name()));
    }
    if let Some(b) = prefs.view_area {
        d.set("ViewArea", Object::name(b.as_name()));
    }
    if let Some(b) = prefs.view_clip {
        d.set("ViewClip", Object::name(b.as_name()));
    }
    if let Some(b) = prefs.print_area {
        d.set("PrintArea", Object::name(b.as_name()));
    }
    if let Some(b) = prefs.print_clip {
        d.set("PrintClip", Object::name(b.as_name()));
    }
    if let Some(ps) = prefs.print_scaling {
        d.set("PrintScaling", Object::name(ps.as_name()));
    }
    if let Some(dup) = prefs.duplex {
        d.set("Duplex", Object::name(dup.as_name()));
    }
    if let Some(pt) = prefs.pick_tray_by_pdf_size {
        d.set("PickTrayByPDFSize", pt);
    }
    if !prefs.print_page_range.is_empty() {
        let arr: Vec<Object> = prefs
            .print_page_range
            .iter()
            .map(|&n| Object::from(i64::from(n)))
            .collect();
        d.set("PrintPageRange", arr);
    }
    if let Some(nc) = prefs.num_copies {
        d.set("NumCopies", i64::from(nc));
    }
    d
}

/// Applies `view`'s `/PageLayout`, `/PageMode`, `/Lang`, and `/ViewerPreferences`
/// onto `catalog`.
pub fn apply_catalog(catalog: &mut Dict, view: &CatalogView) {
    if let Some(layout) = view.page_layout {
        catalog.set("PageLayout", Object::name(layout.as_name()));
    } else {
        catalog.remove(b"PageLayout");
    }
    if let Some(mode) = view.page_mode {
        catalog.set("PageMode", Object::name(mode.as_name()));
    } else {
        catalog.remove(b"PageMode");
    }
    if let Some(lang) = &view.lang {
        catalog.set("Lang", Object::text(lang));
    } else {
        catalog.remove(b"Lang");
    }
    if let Some(prefs) = &view.viewer_prefs {
        catalog.set("ViewerPreferences", write_prefs(prefs));
    } else {
        catalog.remove(b"ViewerPreferences");
    }
}

/// Writes `view` onto the catalog of the document whose catalog is object
/// `catalog` in `store`, as [`apply_catalog`] applies it to the dictionary.
///
/// The catalog is read whole at its number by the read triage (pdf-objects'
/// [`store::dict_at`](pdf_objects::store::dict_at)), and put back whole,
/// changed.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_semantics::pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_semantics::pdf_objects::{Object, ObjectId, dict};
/// use pdf_semantics::viewer::{self, CatalogView};
///
/// let catalog = ObjectId::new(1, 0);
/// let file = BTreeMap::from([(catalog, Object::from(dict! { "Lang" => Object::text("fr") }))]);
/// let mut store = Overlay::new(&file, 1);
/// let mut view = CatalogView::default();
/// view.lang = Some("en-GB".into());
/// viewer::set(&mut store, catalog, &view).unwrap();
/// let written = store.lookup(catalog).unwrap().unwrap().as_dict().unwrap();
/// assert_eq!(written.get(b"Lang"), Some(&Object::text("en-GB")));
/// ```
///
/// # Errors
///
/// With nothing put: [`Error::NoCatalog`](crate::Error::NoCatalog) where
/// object `catalog` holds no dictionary, or one the file damaged; and
/// [`Error::Unreadable`](crate::Error::Unreadable) where it doesn't read for
/// the caller's reason.
pub fn set<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    view: &CatalogView,
) -> Result<(), crate::Error> {
    let mut object = crate::catalog_object(&*store, catalog)?;
    if let Some(dict) = object.as_dict_mut() {
        apply_catalog(dict, view);
    }
    store.put(catalog, object);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::pdf_tokenizer::Rules;
    use pdf_objects::{Object, ObjectId, dict};

    use super::{
        CatalogView, Direction, Duplex, PageLayout, PageMode, PrintScaling, ViewerPrefs,
        apply_catalog, read,
    };
    use crate::Fault;

    #[test]
    fn round_trip_catalog_view_and_debug_hygiene() {
        let prefs = ViewerPrefs {
            display_doc_title: true,
            direction: Some(Direction::R2L),
            print_scaling: Some(PrintScaling::None),
            duplex: Some(Duplex::DuplexFlipLongEdge),
            print_page_range: vec![1, 3, 5, 8],
            num_copies: Some(2),
            ..ViewerPrefs::default()
        };

        let view = CatalogView {
            page_layout: Some(PageLayout::TwoPageLeft),
            page_mode: Some(PageMode::UseOutlines),
            lang: Some("ja-JP".into()),
            viewer_prefs: Some(prefs),
        };

        let mut catalog = dict! { "Type" => Object::name("Catalog") };
        apply_catalog(&mut catalog, &view);

        let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let mut faults = Vec::new();
        let decoded = read(&objects, &catalog, Rules::Iso, &mut faults).unwrap();
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(decoded, view);
        assert!(
            !decoded
                .viewer_prefs
                .as_ref()
                .unwrap()
                .print_scaling_enabled()
        );
        assert_eq!(
            decoded
                .viewer_prefs
                .as_ref()
                .unwrap()
                .effective_num_copies(),
            2
        );

        // A `Debug` is bounded: a language past 64 bytes never whole.
        let long = CatalogView {
            lang: Some(crate::hygiene::long()),
            ..decoded
        };
        crate::hygiene::bounded("CatalogView", &format!("{long:?}"));
    }

    /// `/PageLayout`, which no getter of PDFium's reads, is read through its
    /// references by either rules; `/PageMode` by PDFium's as
    /// `FPDFDoc_GetPageMode` reads it, through one reference, a string or a
    /// name without case, and by ISO's as a name through its chain.
    #[test]
    fn page_layout_and_mode_by_reference_are_read_as_their_rules_give_them() {
        let id = |number| ObjectId::new(number, 0);
        let objects = BTreeMap::from([
            (id(5), Object::name("TwoPageLeft")),
            (id(6), Object::reference(5)),
            (id(7), Object::name("UseOutlines")),
            (id(8), Object::reference(7)),
        ]);
        let view = |layout: Object, mode: Object, rules| {
            let catalog = dict! { "PageLayout" => layout, "PageMode" => mode };
            let mut faults = Vec::new();
            let view = read(&objects, &catalog, rules, &mut faults).unwrap();
            let told: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            (view.page_layout, view.page_mode, told)
        };
        let wrong = Fault::ViewerPrefWrongType { key: "PageMode" };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let one = view(id(5).into(), id(7).into(), rules);
            assert_eq!(
                one,
                (
                    Some(PageLayout::TwoPageLeft),
                    Some(PageMode::UseOutlines),
                    vec![]
                ),
                "{rules:?}"
            );
        }
        let two = |rules| view(id(6).into(), id(8).into(), rules);
        assert_eq!(
            two(Rules::Iso),
            (
                Some(PageLayout::TwoPageLeft),
                Some(PageMode::UseOutlines),
                vec![]
            )
        );
        // Two references are none to `GetString`, read as empty, `UseNone`,
        // the mode lost told.
        assert_eq!(
            two(Rules::Pdfium),
            (
                Some(PageLayout::TwoPageLeft),
                Some(PageMode::UseNone),
                vec![wrong]
            )
        );
        let words = |mode: Object, rules| view(Object::name("OneColumn"), mode, rules).1;
        for (mode, iso, pdfium) in [
            (Object::text("UseThumbs"), None, Some(PageMode::UseThumbs)),
            (Object::name("usethumbs"), None, Some(PageMode::UseThumbs)),
            (Object::text(""), None, Some(PageMode::UseNone)),
            (Object::name("UseSomething"), None, None),
        ] {
            assert_eq!(words(mode.clone(), Rules::Iso), iso, "{mode:?}");
            assert_eq!(words(mode.clone(), Rules::Pdfium), pdfium, "{mode:?}");
        }
        let (.., told) = view(
            Object::name("OneColumn"),
            Object::name("UseSomething"),
            Rules::Pdfium,
        );
        assert_eq!(told, [wrong]);
    }

    /// PDFium reads none of the booleans, so each is read through its
    /// references by either rules, as ISO 32000-2 reads it (7.3.10), and one
    /// of another type is told.
    #[test]
    fn a_boolean_by_reference_is_read_through_it_by_either_rules() {
        let id = |number| ObjectId::new(number, 0);
        let objects = BTreeMap::from([
            (id(5), Object::from(true)),
            (id(6), Object::reference(5)),
            (id(7), Object::from(1)),
        ]);
        let prefs = dict! {
            "DisplayDocTitle" => id(5),
            "HideToolbar" => id(6),
            "FitWindow" => id(7),
        };
        let catalog = dict! { "ViewerPreferences" => prefs };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut faults = Vec::new();
            let view = read(&objects, &catalog, rules, &mut faults).unwrap();
            let prefs = view.viewer_prefs.unwrap();
            assert!(prefs.display_doc_title && prefs.hide_toolbar, "{rules:?}");
            assert!(!prefs.fit_window, "{rules:?}");
            let told: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            let wrong = Fault::ViewerPrefWrongType { key: "FitWindow" };
            assert_eq!(told, [wrong], "{rules:?}");
        }
    }
}
