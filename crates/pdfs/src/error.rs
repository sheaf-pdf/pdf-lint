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
    /// page's resources, or a stream's data. One that's past a cap the
    /// reader reads under, behind a password, or whose bytes the source
    /// didn't give is never read as none.
    #[error(transparent)]
    Unreadable(Unreadable),
    /// The page tree didn't read (pdf-semantics').
    #[error(transparent)]
    Pages(pages::Error),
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
    /// Reading the document's destinations or its open action failed
    /// (`pdf-semantics`'), as that crate gives it: a name tree past its
    /// depth or the call's budget, an action chain past its length, or an
    /// object that doesn't read for the reader's own reason
    /// ([`Pages::dests`](crate::Pages::dests),
    /// [`Pdf::open_action`](crate::Pdf::open_action)).
    #[error(transparent)]
    Semantics(pdf_semantics::Error),
    /// Reading a document's interactive form failed (pdf-forms'): its
    /// fields, widgets and items, or what's kept of them, past the call's
    /// budget, or an object of it that doesn't read for the reader's own
    /// reason ([`Pdf::form`](crate::Pdf::form)).
    #[error(transparent)]
    Forms(pdf_forms::Error),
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
    /// Reading the document outline (`/Outlines`) failed (`pdf-semantics`'s).
    #[error(transparent)]
    Outlines(outlines::Error),
    /// Writing a document outline (`/Outlines`) failed (`pdf-semantics`'s).
    #[error(transparent)]
    OutlinesWrite(outlines::WriteError),
    /// Writing a `/PageLabels` table failed (`pdf-semantics`'s).
    #[error(transparent)]
    PageLabelsWrite(labels::WriteError),
    /// Writing a name or number tree failed (`pdf-semantics`'s).
    #[error(transparent)]
    TreeWrite(tree::WriteError),
    /// The metadata stream's packet wasn't read (pdf-semantics'). Boxed, as
    /// it holds what was read, which would make every result of the facade's
    /// as large. Its `Debug` gives the claims read and the XML reader's words
    /// by their length, not the packet's text. Its words and its `source()`
    /// are pdf-semantics' error's: where the packet stopped, and why.
    #[error(transparent)]
    Xmp(Box<xmp::Error>),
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
    /// A new document's page tree wasn't written (pdf-semantics'): it has no
    /// page, or more than the tree's caps take.
    #[error(transparent)]
    PageTree(pages::WriteError),
    /// Claims that wouldn't read back as they're given, written as XMP
    /// (pdf-semantics').
    #[error(transparent)]
    Claims(xmp::WriteError),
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

impl From<pages::Error> for Error {
    fn from(error: pages::Error) -> Error {
        Error::Pages(error)
    }
}

impl From<Pushed<Unreadable>> for Error {
    fn from(pushed: Pushed<Unreadable>) -> Error {
        Error::Content(pushed)
    }
}

impl Error {
    /// The call's budget running out, where that's why the call failed:
    /// this crate's own ([`Error::Budget`]) or that of a crate below it that
    /// the call reached, its error kept as that crate gives it (pdf-gfx's,
    /// pdf-annots', pdf-semantics' destinations', pdf-forms', pdf-images',
    /// pdf-raster's, and pdf-linearize's plan's). So a caller can tell the
    /// budget it gave running out, which a larger one may not, from a
    /// constant the file was past, whichever crate ran it out. An object
    /// past the reading's own bounds ([`Options::bounds`](crate::Options::bounds))
    /// is no budget's: it's an [`Unreadable`] whose `why` is
    /// [`Why::Bounds`](pdf_objects::Why::Bounds), which the crate that read
    /// it gives in its own `Unreadable` arm, kept here whole (such as
    /// [`Error::Gfx`] with pdf-gfx's `Error::Unreadable`). Each such arm is
    /// the `Unreadable`, its words and its `source()`, so it's found by
    /// matching those arms, not by walking `source()`.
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
            | Error::Gfx(pdf_gfx::Error::Budget(spent))
            | Error::Annots(pdf_annots::Error::Budget(spent))
            | Error::Semantics(pdf_semantics::Error::Dest(pdf_semantics::dest::Error::Budget(
                spent,
            )))
            | Error::Forms(pdf_forms::Error::Budget(spent))
            | Error::Linearize(pdf_linearize::family::Error::Plan(
                pdf_linearize::plan::Error::Budget(spent),
            )) => Some(spent),
            #[cfg(feature = "images")]
            Error::Images(pdf_images::Error::Budget(spent)) => Some(spent),
            #[cfg(feature = "raster")]
            Error::Raster(
                pdf_raster::Error::Budget(spent)
                | pdf_raster::Error::Gfx(pdf_gfx::Error::Budget(spent))
                | pdf_raster::Error::Annot(pdf_annots::Error::Budget(spent))
                | pdf_raster::Error::Form(pdf_forms::Error::Budget(spent)),
            ) => Some(spent),
            _ => None,
        }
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

impl From<xmp::Error> for Error {
    fn from(error: xmp::Error) -> Error {
        Error::Xmp(Box::new(error))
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

impl From<pages::WriteError> for Error {
    fn from(error: pages::WriteError) -> Error {
        Error::PageTree(error)
    }
}

impl From<outlines::Error> for Error {
    fn from(error: outlines::Error) -> Error {
        Error::Outlines(error)
    }
}

impl From<outlines::WriteError> for Error {
    fn from(error: outlines::WriteError) -> Error {
        Error::OutlinesWrite(error)
    }
}

impl From<labels::WriteError> for Error {
    fn from(error: labels::WriteError) -> Error {
        Error::PageLabelsWrite(error)
    }
}

impl From<tree::WriteError> for Error {
    fn from(error: tree::WriteError) -> Error {
        Error::TreeWrite(error)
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
}
