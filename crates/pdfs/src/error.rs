//! Unified error type (`Error`) wrapping errors from across the crate family.

use std::io;

use pdf_content_streams::Pushed;
use pdf_crypt::Unusable;
use pdf_objects::Unreadable;
use pdf_objects::limits::BudgetExhausted;
use pdf_semantics::{labels, outlines, pages, tree, xmp};
use pdf_structure::write;

/// Unified error returned by `pdfs` read, edit, and save operations.
///
/// Each variant wraps the underlying subsystem crate's typed error unchanged,
/// its words and its `source()` that error's, so pdf-objects' `chain` writes
/// each cause once; or represents a high-level facade error (such as
/// [`Error::NoCatalog`]). Marked `#[non_exhaustive]` so new variants may be
/// added in minor releases.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A path didn't take what was asked of it: a file to read didn't open,
    /// or what identifies it didn't read ([`open`](crate::open)); a path to
    /// save at didn't say whether it's the file read, or didn't take what's
    /// written ([`Document::save`](crate::Document::save) and the other saves
    /// to a path); a file an update goes after didn't open for appending, or
    /// didn't take what's appended
    /// ([`Document::save_update`](crate::Document::save_update)).
    #[error(transparent)]
    Io(io::Error),
    /// The reading's (pdf-structure's): its source didn't give the bytes
    /// asked of it. Its words and its `source()` are the reading's error's.
    #[error(transparent)]
    Read(pdf_structure::read::Error),
    /// The trailer's `/Root` names no dictionary: the file has no catalog,
    /// so no page tree and no metadata stream.
    #[error("the trailer's /Root names no catalog")]
    NoCatalog,
    /// An object on the way doesn't read, and why, as the reading says it
    /// (pdf-objects'): the catalog, the document information dictionary, a
    /// page's resources, a resources dictionary what content draws with is
    /// bound into ([`build::bind`](crate::build::bind)), or a stream's data.
    /// One that's past a cap the reader reads under, behind a password, or
    /// whose bytes the source didn't give is never read as none.
    #[error(transparent)]
    Unreadable(Unreadable),
    /// A page's streams weren't joined (pdf-content-streams'): past the
    /// file's bounds' `stream_bytes` ([`Options::bounds`](crate::Options::bounds))
    /// on what they come to, or a stream that doesn't read, its
    /// [`Why`](pdf_objects::Why) kept.
    #[error(transparent)]
    Content(Pushed<Unreadable>),
    /// What a call of this crate's keeps itself ran past what's left of its
    /// budget's memory: the images a page draws, listed
    /// ([`Page::images`](crate::Page::images)). Where a crate below ran the
    /// budget out, its own error says so (such as [`Error::Gfx`] with
    /// pdf-gfx's `Error::Budget`); [`Error::budget`] finds either.
    #[error(transparent)]
    Budget(BudgetExhausted),
    /// A page's content stream or Form XObject failed graphics interpretation
    /// or re-encoding (`pdf-gfx`'s): its error, its words and its `source()`.
    #[error(transparent)]
    Gfx(pdf_gfx::Error),
    /// Reading or flattening annotations failed (`pdf-annots`'s), the
    /// destinations and actions they name among them.
    #[error(transparent)]
    Annots(pdf_annots::Error),
    /// A read or a write of pdf-semantics' failed, as that crate gives it
    /// ([`pdf_semantics::Error`]), each arm of it its module's error, its
    /// words and its `source()`:
    /// - `Pages`, the page tree didn't read, and `PagesWrite`, a new
    ///   document's wasn't written: it has no page, or more than the tree's
    ///   caps take;
    /// - `Outlines` and `OutlinesWrite`, the document outline (`/Outlines`)
    ///   didn't read or wasn't written;
    /// - `Dest` and `Action`, the document's destinations or its open action
    ///   didn't read: a name tree past its depth or the call's budget, an
    ///   action chain past its length, or an object that doesn't read for
    ///   the reader's own reason ([`Pages::dests`](crate::Pages::dests),
    ///   [`Pdf::open_action`](crate::Pdf::open_action));
    /// - `Script`, the document's scripts, or a script's text, didn't read:
    ///   the call's budget, or an object that doesn't read for the reader's
    ///   own reason ([`Pdf::document_scripts`](crate::Pdf::document_scripts));
    /// - `Files`, `Labels` and `OptionalContent`, the embedded or associated
    ///   files, the page labels or the layers didn't read: the call's budget,
    ///   or an object that doesn't read for the reader's own reason
    ///   ([`Pdf::embedded_files`](crate::Pdf::embedded_files),
    ///   [`Pdf::associated_files`](crate::Pdf::associated_files),
    ///   [`Pdf::page_labels`](crate::Pdf::page_labels),
    ///   [`Pdf::optional_content`](crate::Pdf::optional_content));
    /// - `Xmp`, the metadata stream's packet wasn't read: where the packet
    ///   stopped, and why as its `source()`. Its `Debug` gives the claims
    ///   read and the XML reader's words by their length, not the packet's
    ///   text;
    /// - `XmpWrite`, claims that wouldn't read back as they're given weren't
    ///   written as XMP;
    /// - `LabelsWrite` and `TreeWrite`, a `/PageLabels` table or a name
    ///   or number tree wasn't written;
    /// - `Unreadable`, an object a write into the document read doesn't
    ///   read for the caller's reason: the catalog, its `/Names`, its
    ///   embedded files' tree, its `/AF`, or the page tree's root, its
    ///   `/Count` or its `/Kids`
    ///   ([`Document::add_embedded_file`](crate::Document::add_embedded_file),
    ///   a page added to a file's document, the catalog's writes); and
    ///   `Budget`, the embedded files' tree's walk ran out of the call's
    ///   budget. A catalog or a page tree those writes find none of, and
    ///   claims refused for a packet there already, are this crate's own
    ///   ([`Error::NoCatalog`], [`Error::NoPageTree`],
    ///   [`Error::HasMetadata`]).
    ///
    /// Each module's error has a `From` into this arm.
    #[error(transparent)]
    Semantics(pdf_semantics::Error),
    /// Reading a document's interactive form failed (pdf-forms'): its
    /// fields, widgets and items, or what's kept of them, past the call's
    /// budget, or an object of it that doesn't read for the reader's own
    /// reason ([`Pdf::form`](crate::Pdf::form)).
    #[error(transparent)]
    Forms(pdf_forms::Error),
    /// Reading a file's signatures, or checking one against its bytes, failed
    /// (pdf-signatures', `signatures` feature): what the call reads, hashes
    /// and opens past its budget, or an object that doesn't read for the
    /// reader's own reason, a password it takes among them
    /// ([`Pdf::signatures`](crate::Pdf::signatures),
    /// [`Pdf::check_signatures`](crate::Pdf::check_signatures)). It's never
    /// that a signature is wrong, which is an answer.
    #[cfg(feature = "signatures")]
    #[error(transparent)]
    Signatures(pdf_signatures::Error),
    /// Decoding or re-encoding a PDF Image XObject or inline image failed
    /// (`pdf-images`'s, `images` feature).
    #[cfg(feature = "images")]
    #[error(transparent)]
    Images(pdf_images::Error),
    /// Rasterizing a PDF page, tile, or content stream failed (`pdf-raster`'s,
    /// `raster` feature).
    #[cfg(feature = "raster")]
    #[error(transparent)]
    Raster(pdf_raster::Error),
    /// Opening, inspecting, or rendering through a [`crate::RenderBackend`]
    /// failed (`raster` feature).
    #[cfg(feature = "raster")]
    #[error(transparent)]
    Backend(crate::BackendError),
    /// The file's linearization wasn't checked, or a document wasn't written
    /// linearized (pdf-linearize's). Its words and its `source()` are
    /// pdf-linearize's error's.
    #[error(transparent)]
    Linearize(pdf_linearize::family::Error),
    /// A document wasn't written, whole or as an update, by pdf-structure's
    /// writer, which refused it with nothing written; or a file wasn't edited
    /// ([`Pdf::edit`](crate::Pdf::edit)), as no password opened it or its
    /// security handler is one the reader can't open, so there's nothing to
    /// write its strings and streams from. Its words and its `source()` are
    /// the writer's error's.
    #[error(transparent)]
    Write(write::Error),
    /// A protection pdf-crypt makes no encryption of.
    #[error(transparent)]
    Protection(Unusable),
    /// Claims written into a document whose catalog names a metadata stream
    /// already, whose packet the claims' alone would replace, and what else
    /// it says be lost.
    #[error("the catalog names a metadata stream already, which the claims alone would replace")]
    HasMetadata,
    /// A page added to an edited document whose catalog's `/Pages` names no
    /// page tree node to add it under: none by reference, a page, or one
    /// whose `/Count` isn't an integer, or can't count the pages added
    /// within 64 bits, or whose `/Kids` isn't an array.
    #[error("the catalog's /Pages names no page tree node a page can be added under")]
    NoPageTree,
    /// An update of a document no file was read for: it has nothing to go
    /// after.
    #[error("the document wasn't read from a file, so there's nothing for an update to go after")]
    NotRead,
    /// An update to a file that isn't the file read as it was: another, or
    /// that one since changed, so nothing was appended to it.
    #[error(
        "the file isn't the one the document was read from, as it was, so nothing was appended"
    )]
    NotTheBase,
    /// A save at the path of the file the document's reading reads by
    /// position, which would read the new bytes at the old places after:
    /// nothing was written.
    #[error("the file is the one the document is read from, by position, so it isn't written over")]
    SameFile,
    /// A font program wasn't embedded (pdf-fonts'): it isn't a TrueType
    /// program it opens, or its licence doesn't let it be embedded
    /// ([`Document::embed_font`](crate::Document::embed_font)); or, at a
    /// save, the font wasn't written, its program not cut to the glyphs
    /// drawn in it. Nothing was written.
    #[cfg(feature = "embed")]
    #[error(transparent)]
    Embed(pdf_fonts::embed::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Error {
        Error::Io(error)
    }
}

impl From<pdf_structure::read::Error> for Error {
    fn from(error: pdf_structure::read::Error) -> Error {
        Error::Read(error)
    }
}

impl From<Unreadable> for Error {
    fn from(unreadable: Unreadable) -> Error {
        Error::Unreadable(unreadable)
    }
}

impl From<Pushed<Unreadable>> for Error {
    /// The join's refusal, but for the budget run out, which is the
    /// budget's own ([`Error::Budget`]).
    fn from(pushed: Pushed<Unreadable>) -> Error {
        match pushed {
            Pushed::Budget(exhausted) => Error::Budget(exhausted),
            pushed => Error::Content(pushed),
        }
    }
}

impl Error {
    /// The call's budget running out, where that's why the call failed:
    /// this crate's own ([`Error::Budget`]) or that of a crate below it that
    /// the call reached, its error kept as that crate gives it (pdf-gfx's,
    /// pdf-annots', pdf-semantics' destinations', actions', outline's,
    /// scripts', files', page labels', layers' and metadata's, pdf-forms', pdf-signatures', pdf-images', pdf-raster's, and
    /// pdf-linearize's plan's). So a caller can tell the budget it gave running out, which a
    /// larger one may not, from a constant the file was past, whichever crate
    /// ran it out. An object past the reading's own bounds
    /// ([`Options::bounds`](crate::Options::bounds)) is no budget's: it's an
    /// [`Unreadable`] whose `why` is
    /// [`Why::Bounds`](pdf_objects::Why::Bounds), which the crate that read
    /// it gives in its own `Unreadable` arm, kept here whole (such as
    /// [`Error::Gfx`] with pdf-gfx's `Error::Unreadable`), and
    /// [`Error::unreadable`] finds.
    ///
    /// ```
    /// use pdfs::Error;
    /// use pdfs::pdf_objects::limits::Bounds;
    ///
    /// let spent = Bounds::DEFAULT.with_work(8).budget().charge_work(9).unwrap_err();
    /// assert_eq!(Error::Budget(spent).budget(), Some(&spent));
    /// let below = Error::Gfx(pdfs::gfx::Error::Budget(spent));
    /// assert_eq!(below.budget(), Some(&spent));
    /// assert_eq!(Error::NoCatalog.budget(), None);
    /// ```
    #[must_use]
    pub fn budget(&self) -> Option<&BudgetExhausted> {
        match self {
            Error::Budget(spent)
            | Error::Content(Pushed::Budget(spent))
            | Error::Gfx(pdf_gfx::Error::Budget(spent))
            | Error::Annots(pdf_annots::Error::Budget(spent))
            | Error::Semantics(
                pdf_semantics::Error::Dest(pdf_semantics::dest::Error::Budget(spent))
                | pdf_semantics::Error::Action(pdf_semantics::action::Error::Budget(spent))
                | pdf_semantics::Error::Outlines(outlines::Error::Budget(spent))
                | pdf_semantics::Error::Script(pdf_semantics::script::Error::Budget(spent))
                | pdf_semantics::Error::Files(pdf_semantics::files::Error::Budget(spent))
                | pdf_semantics::Error::Labels(pdf_semantics::labels::Error::Budget(spent))
                | pdf_semantics::Error::OptionalContent(pdf_semantics::ocg::Error::Budget(spent))
                | pdf_semantics::Error::Budget(spent),
            )
            | Error::Forms(pdf_forms::Error::Budget(spent))
            | Error::Linearize(pdf_linearize::family::Error::Plan(
                pdf_linearize::plan::Error::Budget(spent),
            )) => Some(spent),
            Error::Semantics(pdf_semantics::Error::Xmp(stopped)) => match &stopped.why {
                xmp::XmpWhy::Budget(spent) => Some(spent),
                _ => None,
            },
            #[cfg(feature = "signatures")]
            Error::Signatures(pdf_signatures::Error::Budget(spent)) => Some(spent),
            #[cfg(feature = "images")]
            Error::Images(pdf_images::Error::Budget(spent)) => Some(spent),
            #[cfg(feature = "raster")]
            Error::Raster(
                pdf_raster::Error::Budget(spent)
                | pdf_raster::Error::OptionalContent(pdf_semantics::ocg::Error::Budget(spent))
                | pdf_raster::Error::Gfx(pdf_gfx::Error::Budget(spent))
                | pdf_raster::Error::Annot(pdf_annots::Error::Budget(spent))
                | pdf_raster::Error::Form(pdf_forms::Error::Budget(spent)),
            ) => Some(spent),
            _ => None,
        }
    }

    /// The object or stream that doesn't read, where that's why the call
    /// failed, and why it doesn't, as the reading says it ([`Unreadable`]):
    /// so a caller can tell one past the reading's own bounds
    /// ([`Why::Bounds`](pdf_objects::Why::Bounds)), which the file opened
    /// again with larger [`Options::bounds`](crate::Options::bounds) reads,
    /// from one behind a password or past a constant, whichever crate met
    /// it. It finds:
    /// - an arm that is the `Unreadable`, this crate's own
    ///   ([`Error::Unreadable`]) or that of a crate below, its error kept as
    ///   that crate gives it: pdf-gfx's, pdf-annots', pdf-forms',
    ///   pdf-signatures', pdf-images' and pdf-raster's `Unreadable` arms, and
    ///   through pdf-raster's the page tree's, the layers', pdf-gfx's, pdf-annots' and
    ///   pdf-forms'; pdf-semantics' page tree's, outline's, destinations',
    ///   actions', scripts', files', page labels' and layers', and its writes
    ///   into a store's
    ///   ([`Error::Semantics`]), and its metadata packet's reason where that's
    ///   one; a page's stream that wasn't joined ([`Error::Content`]); and the
    ///   page tree's under [`Error::Linearize`]. Each such arm is the
    ///   `Unreadable`, its words and its `source()`, so walking `source()`
    ///   never gives it;
    /// - else one an error holds as its cause, the first along `source()`:
    ///   pdf-gfx's form or page stream that didn't decode, here or under
    ///   pdf-raster's, and whatever a crate below holds as a cause.
    ///
    /// One wrapped in an [`io::Error`] isn't found: a source that didn't
    /// give its bytes is [`Error::Io`]'s or [`Error::Read`]'s to say. Nor is
    /// one inside an engine's own boxed error (`Error::Backend`, with
    /// `raster`).
    ///
    /// ```
    /// use pdfs::Error;
    /// use pdfs::pdf_objects::{ObjectId, Unreadable, Why};
    ///
    /// let past = Unreadable::new(ObjectId::new(7, 0), Why::Bounds, "7 0 R is past the bounds");
    /// // This crate's own arm, and one of a crate below, are found alike.
    /// assert_eq!(Error::Unreadable(past.clone()).unreadable(), Some(&past));
    /// let below = Error::Gfx(pdfs::gfx::Error::Unreadable(past.clone()));
    /// assert_eq!(below.unreadable(), Some(&past));
    /// // So is one an error holds as its cause.
    /// let cause = Error::Gfx(pdfs::gfx::Error::PageStream(past.clone()));
    /// assert_eq!(cause.unreadable().map(|unreadable| unreadable.why), Some(Why::Bounds));
    /// assert_eq!(Error::NoCatalog.unreadable(), None);
    /// ```
    #[must_use]
    pub fn unreadable(&self) -> Option<&Unreadable> {
        let arm = match self {
            Error::Unreadable(unreadable)
            | Error::Content(Pushed::Decode(unreadable))
            | Error::Gfx(pdf_gfx::Error::Unreadable(unreadable))
            | Error::Annots(pdf_annots::Error::Unreadable(unreadable))
            | Error::Semantics(
                pdf_semantics::Error::Pages(pages::Error::Unreadable(unreadable))
                | pdf_semantics::Error::Outlines(outlines::Error::Unreadable(unreadable))
                | pdf_semantics::Error::Dest(pdf_semantics::dest::Error::Unreadable(unreadable))
                | pdf_semantics::Error::Action(pdf_semantics::action::Error::Unreadable(unreadable))
                | pdf_semantics::Error::Script(pdf_semantics::script::Error::Unreadable(unreadable))
                | pdf_semantics::Error::Files(pdf_semantics::files::Error::Unreadable(unreadable))
                | pdf_semantics::Error::Labels(pdf_semantics::labels::Error::Unreadable(unreadable))
                | pdf_semantics::Error::OptionalContent(pdf_semantics::ocg::Error::Unreadable(
                    unreadable,
                ))
                | pdf_semantics::Error::Unreadable(unreadable),
            )
            | Error::Forms(pdf_forms::Error::Unreadable(unreadable))
            | Error::Linearize(pdf_linearize::family::Error::Pages(pages::Error::Unreadable(
                unreadable,
            ))) => Some(unreadable),
            Error::Semantics(pdf_semantics::Error::Xmp(stopped)) => match &stopped.why {
                xmp::XmpWhy::Unreadable(unreadable) => Some(unreadable),
                _ => None,
            },
            #[cfg(feature = "signatures")]
            Error::Signatures(pdf_signatures::Error::Unreadable(unreadable)) => Some(unreadable),
            #[cfg(feature = "images")]
            Error::Images(pdf_images::Error::Unreadable(unreadable)) => Some(unreadable),
            #[cfg(feature = "raster")]
            Error::Raster(
                pdf_raster::Error::Unreadable(unreadable)
                | pdf_raster::Error::Pages(pages::Error::Unreadable(unreadable))
                | pdf_raster::Error::OptionalContent(pdf_semantics::ocg::Error::Unreadable(
                    unreadable,
                ))
                | pdf_raster::Error::Gfx(pdf_gfx::Error::Unreadable(unreadable))
                | pdf_raster::Error::Annot(pdf_annots::Error::Unreadable(unreadable))
                | pdf_raster::Error::Form(pdf_forms::Error::Unreadable(unreadable)),
            ) => Some(unreadable),
            _ => None,
        };
        arm.or_else(|| {
            let mut cause = std::error::Error::source(self);
            while let Some(error) = cause {
                if let Some(unreadable) = error.downcast_ref::<Unreadable>() {
                    return Some(unreadable);
                }
                cause = error.source();
            }
            None
        })
    }
}

impl From<BudgetExhausted> for Error {
    fn from(exhausted: BudgetExhausted) -> Error {
        Error::Budget(exhausted)
    }
}

impl From<pdf_gfx::Error> for Error {
    fn from(error: pdf_gfx::Error) -> Error {
        Error::Gfx(error)
    }
}

impl From<pdf_annots::Error> for Error {
    fn from(error: pdf_annots::Error) -> Error {
        Error::Annots(error)
    }
}

impl From<pdf_forms::Error> for Error {
    fn from(error: pdf_forms::Error) -> Error {
        Error::Forms(error)
    }
}

#[cfg(feature = "signatures")]
impl From<pdf_signatures::Error> for Error {
    fn from(error: pdf_signatures::Error) -> Error {
        Error::Signatures(error)
    }
}

#[cfg(feature = "images")]
impl From<pdf_images::Error> for Error {
    fn from(error: pdf_images::Error) -> Error {
        Error::Images(error)
    }
}

#[cfg(feature = "raster")]
impl From<pdf_raster::Error> for Error {
    fn from(error: pdf_raster::Error) -> Error {
        Error::Raster(error)
    }
}

#[cfg(feature = "raster")]
impl From<crate::BackendError> for Error {
    fn from(error: crate::BackendError) -> Error {
        match error {
            crate::BackendError::Raster(r) => Error::Raster(r),
            crate::BackendError::Backend(boxed) => match boxed.downcast::<Error>() {
                Ok(inner) => *inner,
                Err(other) => Error::Backend(crate::BackendError::Backend(other)),
            },
            // A refusal of the pure-Rust engine's holds the reader's own
            // error, which is what this is; another's stays a refusal.
            crate::BackendError::Refused { reason, error } => match error.downcast::<Error>() {
                Ok(inner) => *inner,
                Err(error) => Error::Backend(crate::BackendError::Refused { reason, error }),
            },
            other => Error::Backend(other),
        }
    }
}

impl From<pdf_semantics::Error> for Error {
    fn from(error: pdf_semantics::Error) -> Error {
        Error::Semantics(error)
    }
}

impl From<pdf_semantics::dest::Error> for Error {
    fn from(error: pdf_semantics::dest::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pdf_semantics::action::Error> for Error {
    fn from(error: pdf_semantics::action::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pdf_semantics::script::Error> for Error {
    fn from(error: pdf_semantics::script::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pdf_semantics::files::Error> for Error {
    fn from(error: pdf_semantics::files::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pdf_semantics::labels::Error> for Error {
    fn from(error: pdf_semantics::labels::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pdf_semantics::ocg::Error> for Error {
    fn from(error: pdf_semantics::ocg::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pages::Error> for Error {
    fn from(error: pages::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pages::WriteError> for Error {
    fn from(error: pages::WriteError) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<outlines::Error> for Error {
    fn from(error: outlines::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<outlines::WriteError> for Error {
    fn from(error: outlines::WriteError) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<labels::WriteError> for Error {
    fn from(error: labels::WriteError) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<tree::WriteError> for Error {
    fn from(error: tree::WriteError) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<xmp::Error> for Error {
    fn from(error: xmp::Error) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<xmp::WriteError> for Error {
    fn from(error: xmp::WriteError) -> Error {
        Error::Semantics(error.into())
    }
}

impl From<pdf_linearize::family::Error> for Error {
    fn from(error: pdf_linearize::family::Error) -> Error {
        Error::Linearize(error)
    }
}

impl From<write::Error> for Error {
    fn from(error: write::Error) -> Error {
        Error::Write(error)
    }
}

#[cfg(feature = "embed")]
impl From<pdf_fonts::embed::Error> for Error {
    fn from(error: pdf_fonts::embed::Error) -> Error {
        Error::Embed(error)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use pdf_objects::{ObjectId, Why, chain};

    use super::*;

    /// An error of a crate below is that error: its words, once, and its
    /// `source()`, so its chain is the one it holds.
    #[test]
    fn an_error_of_a_crate_below_is_that_error() {
        let id = ObjectId::new(7, 0);
        let unreadable = Unreadable::new(id, Why::Locked, "7 0 R takes a password");
        let form = pdf_gfx::Error::FormStream {
            form: id,
            source: unreadable.clone(),
        };
        let disk = io::Error::other(form.clone());
        #[cfg_attr(not(feature = "raster"), allow(unused_mut))]
        let mut held: Vec<(Error, Box<dyn std::error::Error>)> = vec![
            (
                Error::from(unreadable.clone()),
                Box::new(unreadable.clone()),
            ),
            (
                Error::from(pages::Error::Unreadable(unreadable.clone())),
                Box::new(unreadable.clone()),
            ),
            (Error::from(io::Error::other(form.clone())), Box::new(disk)),
            (
                Error::from(pdf_annots::Error::Unreadable(unreadable.clone())),
                Box::new(unreadable.clone()),
            ),
            (
                Error::from(pdf_semantics::action::Error::TooLong),
                Box::new(pdf_semantics::action::Error::TooLong),
            ),
        ];
        #[cfg(feature = "raster")]
        held.push((
            Error::from(pdf_raster::Error::Gfx(form.clone())),
            Box::new(form.clone()),
        ));
        for (error, inner) in &held {
            assert_eq!(error.to_string(), inner.to_string());
            assert_eq!(chain(error).to_string(), chain(&**inner).to_string());
            assert_eq!(
                error.source().map(ToString::to_string),
                inner.source().map(ToString::to_string)
            );
        }
        #[cfg(feature = "raster")]
        assert_eq!(
            chain(&held[5].0).to_string(),
            "form XObject 7 0 stream failed to decode: 7 0 R takes a password"
        );
    }

    /// A destination's or an action's error is pdf-semantics', whatever its
    /// kind, where pdf-annots' named some; the budget's running out found
    /// there.
    #[test]
    fn destinations_and_actions_are_pdf_semantics_errors() {
        let spent = pdf_objects::limits::Bounds::DEFAULT
            .with_work(0)
            .budget()
            .charge_work(1)
            .unwrap_err();
        let error = Error::from(pdf_semantics::dest::Error::Budget(spent));
        assert!(matches!(
            error,
            Error::Semantics(pdf_semantics::Error::Dest(
                pdf_semantics::dest::Error::Budget(_)
            ))
        ));
        assert_eq!(error.budget(), Some(&spent));
        let error = Error::from(pdf_semantics::dest::Error::TooManyDests);
        assert!(matches!(
            error,
            Error::Semantics(pdf_semantics::Error::Dest(
                pdf_semantics::dest::Error::TooManyDests
            ))
        ));
        assert_eq!(error.budget(), None);
        let unreadable = Unreadable::new(ObjectId::new(3, 0), Why::Source, "gone");
        let error = Error::from(pdf_semantics::action::Error::Unreadable(unreadable));
        assert!(matches!(
            error,
            Error::Semantics(pdf_semantics::Error::Action(
                pdf_semantics::action::Error::Unreadable(_)
            ))
        ));
    }
    /// Every arm the finders reach, an error built for each: the budget
    /// running out is found by [`Error::budget`] and an object that doesn't
    /// read by [`Error::unreadable`], as it was given, each under the
    /// features that have its arm, and neither by the other. An error that
    /// holds neither is found by neither, one wrapped in an `io::Error`
    /// among them, as `unreadable`'s doc says.
    #[test]
    fn the_finders_find_what_every_arm_they_reach_holds() {
        use pdf_objects::{Budget, Object, WithStreams, dict, resolve_fn};

        let id = ObjectId::new(7, 0);
        let unreadable = Unreadable::new(id, Why::Bounds, "7 0 R is past the reading's bounds");
        let u = || unreadable.clone();
        let spent = pdf_objects::limits::Bounds::DEFAULT
            .with_work(0)
            .budget()
            .charge_work(1)
            .unwrap_err();

        // A metadata packet whose stream doesn't read, as pdf-semantics
        // gives it: its error is made by its read alone.
        let stream = Object::stream(dict! { "Type" => Object::name("Metadata") });
        let objects = resolve_fn(|at: ObjectId| (at == id).then_some(&stream));
        let file = WithStreams::new(objects, |_: ObjectId, _: usize| Err(u()));
        let catalog = dict! { "Metadata" => Object::reference(7) };
        let packet = xmp::read_from(file, &catalog, &mut Budget::default(), &mut ()).unwrap_err();
        assert_eq!(packet.why, xmp::XmpWhy::Unreadable(u()));
        // And one longer than the call's memory.
        let file = WithStreams::new(objects, |_: ObjectId, _: usize| Ok(vec![b' '; 8]));
        let mut small = pdf_objects::limits::Bounds::DEFAULT.with_memory(4).budget();
        let cut = xmp::read_from(file, &catalog, &mut small, &mut ()).unwrap_err();
        let xmp::XmpWhy::Budget(past) = cut.why else {
            panic!("{cut:?}");
        };

        let form_stream = || pdf_gfx::Error::FormStream {
            form: id,
            source: u(),
        };
        #[cfg_attr(
            not(any(feature = "signatures", feature = "images", feature = "raster")),
            allow(unused_mut)
        )]
        let mut unread: Vec<(&str, Error)> = vec![
            ("its own", Error::from(u())),
            ("content", Error::from(Pushed::Decode(u()))),
            ("gfx", Error::from(pdf_gfx::Error::Unreadable(u()))),
            ("gfx, a form's stream", Error::from(form_stream())),
            (
                "gfx, a page's stream",
                Error::from(pdf_gfx::Error::PageStream(u())),
            ),
            ("annots", Error::from(pdf_annots::Error::Unreadable(u()))),
            ("forms", Error::from(pdf_forms::Error::Unreadable(u()))),
            ("pages", Error::from(pages::Error::Unreadable(u()))),
            ("outlines", Error::from(outlines::Error::Unreadable(u()))),
            (
                "dests",
                Error::from(pdf_semantics::dest::Error::Unreadable(u())),
            ),
            (
                "actions",
                Error::from(pdf_semantics::action::Error::Unreadable(u())),
            ),
            (
                "scripts",
                Error::from(pdf_semantics::script::Error::Unreadable(u())),
            ),
            (
                "files",
                Error::from(pdf_semantics::files::Error::Unreadable(u())),
            ),
            (
                "labels",
                Error::from(pdf_semantics::labels::Error::Unreadable(u())),
            ),
            (
                "layers",
                Error::from(pdf_semantics::ocg::Error::Unreadable(u())),
            ),
            ("xmp", Error::from(packet)),
            (
                "semantics' writes",
                Error::from(pdf_semantics::Error::Unreadable(u())),
            ),
            (
                "linearize",
                Error::from(pdf_linearize::family::Error::Pages(
                    pages::Error::Unreadable(u()),
                )),
            ),
        ];
        #[cfg(feature = "signatures")]
        unread.push((
            "signatures",
            Error::from(pdf_signatures::Error::Unreadable(u())),
        ));
        #[cfg(feature = "images")]
        unread.push(("images", Error::from(pdf_images::Error::Unreadable(u()))));
        #[cfg(feature = "raster")]
        unread.extend([
            ("raster", Error::from(pdf_raster::Error::Unreadable(u()))),
            (
                "raster, pages",
                Error::from(pdf_raster::Error::Pages(pages::Error::Unreadable(u()))),
            ),
            (
                "raster, layers",
                Error::from(pdf_raster::Error::OptionalContent(
                    pdf_semantics::ocg::Error::Unreadable(u()),
                )),
            ),
            (
                "raster, gfx",
                Error::from(pdf_raster::Error::Gfx(pdf_gfx::Error::Unreadable(u()))),
            ),
            (
                "raster, gfx, a form's stream",
                Error::from(pdf_raster::Error::Gfx(form_stream())),
            ),
            (
                "raster, gfx, a page's stream",
                Error::from(pdf_raster::Error::Gfx(pdf_gfx::Error::PageStream(u()))),
            ),
            (
                "raster, annots",
                Error::from(pdf_raster::Error::Annot(pdf_annots::Error::Unreadable(u()))),
            ),
            (
                "raster, forms",
                Error::from(pdf_raster::Error::Form(pdf_forms::Error::Unreadable(u()))),
            ),
        ]);
        for (name, error) in &unread {
            assert_eq!(error.unreadable(), Some(&unreadable), "{name}: {error:?}");
            assert_eq!(error.budget(), None, "{name}: {error:?}");
        }

        #[cfg_attr(
            not(any(feature = "signatures", feature = "images", feature = "raster")),
            allow(unused_mut)
        )]
        let mut out: Vec<(&str, Error)> = vec![
            ("its own", Error::from(spent)),
            ("gfx", Error::from(pdf_gfx::Error::Budget(spent))),
            ("annots", Error::from(pdf_annots::Error::Budget(spent))),
            (
                "dests",
                Error::from(pdf_semantics::dest::Error::Budget(spent)),
            ),
            (
                "actions",
                Error::from(pdf_semantics::action::Error::Budget(spent)),
            ),
            ("outlines", Error::from(outlines::Error::Budget(spent))),
            (
                "scripts",
                Error::from(pdf_semantics::script::Error::Budget(spent)),
            ),
            (
                "files",
                Error::from(pdf_semantics::files::Error::Budget(spent)),
            ),
            (
                "labels",
                Error::from(pdf_semantics::labels::Error::Budget(spent)),
            ),
            (
                "layers",
                Error::from(pdf_semantics::ocg::Error::Budget(spent)),
            ),
            ("metadata", Error::from(pdf_semantics::Error::from(cut))),
            (
                "semantics' writes",
                Error::from(pdf_semantics::Error::Budget(spent)),
            ),
            ("forms", Error::from(pdf_forms::Error::Budget(spent))),
            (
                "linearize",
                Error::from(pdf_linearize::family::Error::Plan(
                    pdf_linearize::plan::Error::Budget(spent),
                )),
            ),
        ];
        #[cfg(feature = "signatures")]
        out.push((
            "signatures",
            Error::from(pdf_signatures::Error::Budget(spent)),
        ));
        #[cfg(feature = "images")]
        out.push(("images", Error::from(pdf_images::Error::Budget(spent))));
        #[cfg(feature = "raster")]
        out.extend([
            ("raster", Error::from(pdf_raster::Error::Budget(spent))),
            (
                "raster, layers",
                Error::from(pdf_raster::Error::OptionalContent(
                    pdf_semantics::ocg::Error::Budget(spent),
                )),
            ),
            (
                "raster, gfx",
                Error::from(pdf_raster::Error::Gfx(pdf_gfx::Error::Budget(spent))),
            ),
            (
                "raster, annots",
                Error::from(pdf_raster::Error::Annot(pdf_annots::Error::Budget(spent))),
            ),
            (
                "raster, forms",
                Error::from(pdf_raster::Error::Form(pdf_forms::Error::Budget(spent))),
            ),
        ]);
        for (name, error) in &out {
            let spent = if *name == "metadata" { past } else { spent };
            assert_eq!(error.budget(), Some(&spent), "{name}: {error:?}");
            assert_eq!(error.unreadable(), None, "{name}: {error:?}");
        }

        for error in [
            Error::NoCatalog,
            Error::HasMetadata,
            Error::from(io::Error::other(u())),
            Error::from(pdf_structure::read::Error::Io(io::Error::other(u()))),
        ] {
            assert_eq!(error.unreadable(), None, "{error:?}");
            assert_eq!(error.budget(), None, "{error:?}");
        }
    }
}
