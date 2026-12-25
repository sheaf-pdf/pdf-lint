//! A file's signatures ([`Pdf::signatures`]), each held to the file's bytes
//! and to the revision it signed ([`Pdf::check_signatures`]), and what each
//! permits by that revision, asked without a byte hashed
//! ([`Pdf::signature_permits`]).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::ops::Range;
use std::sync::Arc;

use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, chain};
use pdf_semantics::pages::PageTable;
use pdf_signatures::{
    Covered, Fault, FileError, Integrity, Layout, Permits, RevisionEnd, Shape, Signature,
    Signatures, SignedFile, Unproven, UsageRights,
};
use pdf_structure::read::{self, ByteSource, Reading};
use pdf_structure::{Encryption, Source};

use crate::error::Error;
use crate::pdf::{Pdf, form_of, page_table, pages_if_any};
use crate::phases::phase;

/// What a file's bytes say of a signature ([`Pdf::check_signature`]): each an
/// answer of its own, to be read together.
///
/// **None of it, nor all of it, says that the signature is valid,** or whose
/// it is: the signer's key, its certificate and whom you trust are asked
/// nowhere here. Anyone can make a file whose answers are all good ones.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SignatureCheck {
    /// Whether its `/ByteRange` leaves out its own value alone, and where it
    /// ends: [`Shape::covers`] says what it covers whole, the file or a
    /// revision of it. Counted from what [`integrity`](Self::integrity)
    /// matched by, where that's told, so both are of the same bytes.
    pub shape: Shape,
    /// Whether the bytes its `/ByteRange` names are as they were when its
    /// digest was made, whatever bytes those are.
    pub integrity: Integrity,
    /// What it permits after it, read from the revision it covers: from the
    /// file as it is, where it covers all of it. It permits nothing where it
    /// covers no revision whole ([`Permits::why_nothing`]).
    ///
    /// It's what that revision says, and only
    /// [`Integrity::Intact`] says that the revision is as it was signed: of
    /// one that's broken, or can't be told, it's what the bytes there say
    /// now.
    pub permits: Permits,
}

/// What a signature permits after it, by the revision it covers
/// ([`Pdf::signature_permits`]).
///
/// **It's what that revision says, and nothing says that the revision is as
/// it was signed:** no byte of it was hashed. Only
/// [`Integrity::Intact`], of [`Pdf::check_signatures`], says that.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SignaturePermits {
    /// Whether its `/ByteRange` leaves out its own value alone, and where it
    /// ends: which revision [`permits`](Self::permits) was read from.
    pub shape: Shape,
    /// What it permits, as [`SignatureCheck::permits`] is.
    pub permits: Permits,
}

impl<S: ByteSource> Pdf<S> {
    /// Its signatures, of its form's signature fields and its catalog's
    /// `/Perms` (ISO 32000-2, 12.8), as the file has them now, read by its
    /// rules (pdf-signatures' [`Signatures::read`]) from its form on its pages
    /// ([`Pdf::form`]), within one budget of the file's
    /// [`Options::bounds`](crate::Options::bounds). One whose dictionary
    /// doesn't read is among them. Nothing departing from the clause is told:
    /// [`Pdf::signatures_with`] tells it.
    ///
    /// That there are some says nothing of whether they're good, and what each
    /// says of itself is the file's word: [`Pdf::check_signatures`] holds them
    /// to the file's bytes. Where there's none, [`Signatures::missing`] says
    /// whether the file claims one.
    ///
    /// [`Signature::field`] is the index of its field in the form's, and
    /// [`Pdf::form`] gives the same fields each time it's asked, so
    /// [`Form::full_name`](pdf_forms::Form::full_name) names it. A caller that
    /// has the form gives it to [`Pdf::signatures_in`], and it isn't read
    /// again.
    ///
    /// ```
    /// use pdfs::pdf_objects::dict;
    /// use pdfs::prelude::*;
    ///
    /// // A file whose form has a signature field, its value no more than a name.
    /// let mut doc = Document::new();
    /// doc.add_page(Rect::LETTER);
    /// let objects = doc.structure_mut();
    /// let value = objects.add(dict! { "Type" => Object::name("Sig") });
    /// let field = objects.add(dict! {
    ///     "FT" => Object::name("Sig"), "T" => Object::text("approval"), "V" => value,
    /// });
    /// let form = objects.add(dict! { "Fields" => vec![Object::from(field)], "SigFlags" => 1 });
    /// objects.catalog_mut().unwrap().set("AcroForm", form);
    /// let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
    ///
    /// let signatures = pdf.signatures().unwrap();
    /// assert_eq!(signatures.signed().len(), 1);
    /// // It's there, and signs nothing.
    /// let check = pdf.check_signature(&signatures.signed()[0]).unwrap();
    /// assert_eq!(check.shape.covers(), None);
    /// assert!(check.permits.why_nothing.is_some());
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Pdf::form`] fails; and [`Error::Signatures`] where the signatures
    /// are past what's left of the budget, or an object of one doesn't read
    /// for the reader's own reason. A file that takes a password is an error
    /// so, and never one with no signature.
    pub fn signatures(&self) -> Result<Signatures<'_>, Error> {
        self.signatures_with(&mut ())
    }

    /// [`Pdf::signatures`], what departs from the clause told to `sink`
    /// (pdf-signatures' [`Fault`]s); what the form says wrong is told by
    /// [`Pdf::form_with`].
    ///
    /// # Errors
    ///
    /// As [`Pdf::signatures`] fails.
    pub fn signatures_with<K: Sink<Fault> + ?Sized>(
        &self,
        sink: &mut K,
    ) -> Result<Signatures<'_>, Error> {
        phase!(DEBUG, "signatures");
        self.signatures_within(&mut self.budget(), sink)
    }

    /// [`Pdf::signatures_with`] of a form that's read already: `form` is this
    /// file's own, as [`Pdf::form`] gives it, none where that gives none. So
    /// one form names the signatures' fields and is read once.
    ///
    /// ```
    /// use pdfs::{Error, Pdf};
    ///
    /// /// The full name of each field that's signed.
    /// fn signed(pdf: &Pdf) -> Result<Vec<String>, Error> {
    ///     let Some(form) = pdf.form()? else {
    ///         return Ok(Vec::new());
    ///     };
    ///     let signatures = pdf.signatures_in(Some(&form), &mut ())?;
    ///     let fields = signatures.signed().iter().filter_map(|s| s.field());
    ///     Ok(fields.filter_map(|field| form.full_name(field)).collect())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Signatures`] as [`Pdf::signatures`] fails.
    pub fn signatures_in<'p, K: Sink<Fault> + ?Sized>(
        &'p self,
        form: Option<&pdf_forms::Form<'p>>,
        sink: &mut K,
    ) -> Result<Signatures<'p>, Error> {
        phase!(DEBUG, "signatures");
        let (reading, catalog) = (self.reading(), self.catalog()?);
        let budget = &mut self.budget();
        let read = Signatures::read(reading, catalog, form, self.rules(), budget, sink);
        Ok(read?)
    }

    fn signatures_within<K: Sink<Fault> + ?Sized>(
        &self,
        budget: &mut Budget,
        sink: &mut K,
    ) -> Result<Signatures<'_>, Error> {
        let (reading, catalog) = (self.reading(), self.catalog()?);
        let table = pages_if_any(self.cached_page_table())?;
        signatures_of(reading, catalog, table, self.rules(), budget, sink)
    }

    /// What this file's bytes say of `signature`, one of its own
    /// ([`Pdf::signatures`]): what its `/ByteRange` covers, whether the bytes
    /// are as they were signed, and what it permits, read from the revision it
    /// covers. Of several, [`Pdf::check_signatures`] costs less.
    ///
    /// Usage rights ([`Signatures::usage_rights`]) are checked alike but for
    /// what they permit, which is nothing: what they grant is
    /// what [`Pdf::usage_rights`] says.
    ///
    /// # Errors
    ///
    /// As [`Pdf::check_signatures`] fails.
    pub fn check_signature(&self, signature: &Signature<'_>) -> Result<SignatureCheck, Error> {
        phase!(DEBUG, "check_signature", bytes = self.reading().size());
        let checks = self.checked(std::slice::from_ref(signature))?;
        let check = checks.into_iter().next().expect("one of the one asked for");
        Ok(Arc::unwrap_or_clone(check))
    }

    /// What this file's bytes say of each of `signatures`, its own
    /// ([`Pdf::signatures`]), in the order of [`Signatures::signed`]. A
    /// dictionary that several fields hold is checked once, and its answer
    /// shared. The file's usage rights aren't among them:
    /// [`Pdf::check_signature`] checks their signature, and
    /// [`Pdf::usage_rights`] says what it grants.
    ///
    /// The file is hashed over for each signature, so that a file of many can
    /// cost its length many times: all of it is within one budget of the
    /// file's [`Options::bounds`](crate::Options::bounds). An earlier
    /// revision that signatures cover whole is opened as a file of its own
    /// ([`Reading::prefix`]), once for all that do, for what each permits:
    /// what it says there and not what the file has said since. One that
    /// can't be opened as it was written (its cross-references don't read, so
    /// that it's scanned for objects, or it takes a password of its own)
    /// proves nothing, and what signed it permits nothing.
    ///
    /// **It doesn't say that a signature is valid** ([`SignatureCheck`]).
    ///
    /// ```
    /// use pdfs::signatures::{Covered, Integrity};
    /// use pdfs::{Error, Pdf};
    ///
    /// /// The signatures over all of the file but their own values, by a digest
    /// /// that still holds and isn't a weak one: not those that are valid.
    /// fn whole(pdf: &Pdf) -> Result<Vec<usize>, Error> {
    ///     let checks = pdf.check_signatures(&pdf.signatures()?)?;
    ///     let whole = checks.iter().enumerate().filter(|(_, check)| {
    ///         let Integrity::Intact(checked) = &check.integrity else {
    ///             return false;
    ///         };
    ///         check.shape.covers() == Some(Covered::File) && !checked.digest.is_weak()
    ///     });
    ///     Ok(whole.map(|(index, _)| index).collect())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Signatures`] where what's hashed, opened and read is past the
    /// budget, or an object doesn't read for the reader's own reason;
    /// [`Error::Read`] where the source doesn't give its bytes; and as
    /// [`Pdf::form`] fails, of this file or of a revision's.
    pub fn check_signatures(
        &self,
        signatures: &Signatures<'_>,
    ) -> Result<Vec<Arc<SignatureCheck>>, Error> {
        phase!(DEBUG, "check_signatures", bytes = self.reading().size());
        self.checked(signatures.signed())
    }

    fn checked(&self, signatures: &[Signature<'_>]) -> Result<Vec<Arc<SignatureCheck>>, Error> {
        let budget = &mut self.budget();
        let (asked, each) = distinct(signatures, size_of::<SignatureCheck>(), budget)?;
        let ends = self.revision_ends();
        let layout = self.layout(&ends);
        let file = Bytes::of(self.reading().source());
        let (mut shapes, mut matched) = (Vec::new(), Vec::new());
        for signature in &asked {
            let integrity = file.asked(signature.integrity(&file, &layout, budget))?;
            // By the origin the digest was held to: a range can fit by the
            // other, over other bytes.
            let shape = match &integrity {
                Integrity::Intact(checked) | Integrity::Broken(checked) => {
                    signature.shape_at(checked.origin, &file, &layout, budget)
                }
                _ => signature.shape(&file, &layout, budget),
            };
            shapes.push(file.asked(shape)?);
            matched.push(integrity);
        }
        let permits = self.permitted(&asked, &shapes, budget)?;
        let checks: Vec<Arc<SignatureCheck>> = (shapes.into_iter().zip(matched).zip(permits))
            .map(|((shape, integrity), permits)| {
                Arc::new(SignatureCheck {
                    shape,
                    integrity,
                    permits,
                })
            })
            .collect();
        Ok(each.into_iter().map(|at| Arc::clone(&checks[at])).collect())
    }

    /// What each of `signatures`, this file's own ([`Pdf::signatures`]),
    /// permits after it, in the order of [`Signatures::signed`], read from the
    /// revision it covers as [`Pdf::check_signatures`] reads it, and with
    /// nothing hashed: what to ask before a change is made
    /// ([`sig_impact`](pdf_signatures::sig_impact)). A dictionary that several
    /// fields hold is read once, and its answer shared.
    ///
    /// **Whether a revision is as it was signed isn't asked,** so what this
    /// says a signature permits is what the file's bytes say now, and one
    /// that's broken permits as one that isn't. Bytes before the file's header
    /// are counted, or not, by which way its range fits its value, where a
    /// check goes by which its digest matched: a signature that a check finds
    /// to be of other bytes than it seems permits nothing there.
    ///
    /// ```
    /// use pdfs::signatures::{Change, Changes, Impact, Written, sig_impact};
    /// use pdfs::{Error, Pdf};
    ///
    /// /// Whether the field named `field` can be filled, in an update, within
    /// /// what every signature is known to permit.
    /// fn may_fill(pdf: &Pdf, field: &str) -> Result<bool, Error> {
    ///     let signatures = pdf.signatures()?;
    ///     let fields = [field];
    ///     let fill = Change::new(Written::Appended, Changes::FILL, &fields);
    ///     let mut permits = pdf.signature_permits(&signatures)?.into_iter();
    ///     Ok(!signatures.missing()
    ///         && permits.all(|of| sig_impact(&of.permits, &fill) <= Impact::Noted))
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Pdf::check_signatures`] fails, but for what's hashed.
    pub fn signature_permits(
        &self,
        signatures: &Signatures<'_>,
    ) -> Result<Vec<Arc<SignaturePermits>>, Error> {
        phase!(DEBUG, "signature_permits");
        let budget = &mut self.budget();
        let size = size_of::<SignaturePermits>();
        let (asked, each) = distinct(signatures.signed(), size, budget)?;
        let shapes = self.shapes(&asked, budget)?;
        let permits = self.permitted(&asked, &shapes, budget)?;
        let permits: Vec<Arc<SignaturePermits>> = (shapes.into_iter().zip(permits))
            .map(|(shape, permits)| Arc::new(SignaturePermits { shape, permits }))
            .collect();
        Ok(each
            .into_iter()
            .map(|at| Arc::clone(&permits[at]))
            .collect())
    }

    /// What the file's usage rights ([`Signatures::usage_rights`], of
    /// `signatures`, its own) grant; none where the file has none. They're
    /// read from the revision their signature covers, as
    /// [`Pdf::signature_permits`] reads what another permits: nothing is
    /// hashed, and whether that revision is as it was signed isn't asked,
    /// which [`Pdf::check_signature`] of the signature says. They grant
    /// nothing, and say why ([`UsageRights::why_none`]), where it covers no
    /// revision whole, or one that can't be opened as it was written.
    ///
    /// # Errors
    ///
    /// As [`Pdf::signature_permits`] fails.
    pub fn usage_rights(&self, signatures: &Signatures<'_>) -> Result<Option<UsageRights>, Error> {
        phase!(DEBUG, "usage_rights");
        let Some(signature) = signatures.usage_rights() else {
            return Ok(None);
        };
        let budget = &mut self.budget();
        let rights = match covered(&self.shapes(&[signature], budget)?[0]) {
            Some(revision) => self.by_revision(revision, budget, |objects, signed, budget| {
                Ok(signature.rights_in(objects, signed, self.rules(), budget, &mut ())?)
            })?,
            None => None,
        };
        Ok(Some(
            rights.unwrap_or(UsageRights::none(Unproven::NoRevision)),
        ))
    }

    /// Where each of its revisions ends, as pdf-signatures has it.
    fn revision_ends(&self) -> Vec<Option<RevisionEnd>> {
        let revisions = self.reading().revisions().iter();
        let end = |end: pdf_structure::RevisionEnd| RevisionEnd {
            eof: end.eof() as u64,
            line: end.line() as u64,
        };
        revisions.map(|revision| revision.end.map(end)).collect()
    }

    fn layout<'e>(&self, revisions: &'e [Option<RevisionEnd>]) -> Layout<'e> {
        Layout {
            header: self.reading().facts().header_offset.unwrap_or(0) as u64,
            revisions,
        }
    }

    /// The shape of each of `signatures`, by the origin its gap is exact by.
    fn shapes(
        &self,
        signatures: &[&Signature<'_>],
        budget: &mut Budget,
    ) -> Result<Vec<Shape>, Error> {
        let ends = self.revision_ends();
        let layout = self.layout(&ends);
        let file = Bytes::of(self.reading().source());
        (signatures.iter())
            .map(|signature| file.asked(signature.shape(&file, &layout, budget)))
            .collect()
    }

    /// What each of `asked`, whose shapes are `shapes`, permits by the
    /// revision it covers, each revision opened once.
    fn permitted(
        &self,
        asked: &[&Signature<'_>],
        shapes: &[Shape],
        budget: &mut Budget,
    ) -> Result<Vec<Permits>, Error> {
        // Which of them each revision is to answer for: none, the file.
        let mut covering: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        for (at, shape) in shapes.iter().enumerate() {
            if let Some(revision) = covered(shape) {
                covering.entry(revision).or_default().push(at);
            }
        }
        let mut permits = vec![Permits::nothing(Unproven::NoRevision); asked.len()];
        for (revision, of) in covering {
            self.by_revision(revision, budget, |objects, signed, budget| {
                for at in of {
                    let rules = self.rules();
                    permits[at] = asked[at].permits_in(objects, signed, rules, budget, &mut ())?;
                }
                Ok(())
            })?;
        }
        Ok(permits)
    }

    /// What `read` gives of the revision of index `revision`, or of the file
    /// where that's none: its objects, and its own signatures. None where the
    /// revision can't be had as it was written.
    fn by_revision<T>(
        &self,
        revision: Option<usize>,
        budget: &mut Budget,
        read: impl for<'r> FnOnce(
            &'r (dyn Source + 'r),
            &Signatures<'r>,
            &mut Budget,
        ) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        let Some(index) = revision else {
            let signed = self.signatures_within(budget, &mut ())?;
            return read(self.reading(), &signed, budget).map(Some);
        };
        let Some(end) = self.reading().revisions()[index].end else {
            return Ok(None);
        };
        // Opened under a budget of its own: what it costs is charged here, by
        // its length before, and by what it has once it's open.
        budget.charge_work((end.line() as u64).div_ceil(OPENED))?;
        let reading = self.reading().prefix(end.line(), self.bounds())?;
        budget.charge_work(ENTRY * reading.entries().count() as u64)?;
        let answer = if as_written(&reading, index, self.reading())
            && let Some(catalog) = pdf_semantics::catalog(&reading, reading.trailer().dict())?
        {
            let rules = self.rules();
            let table = pages_if_any(page_table(&reading, catalog, rules))?;
            let table = table.as_ref();
            budget.charge_work(PAGE * table.map_or(0, PageTable::len) as u64)?;
            let signed = signatures_of(&reading, catalog, table, rules, budget, &mut ())?;
            Some(read(&reading, &signed, budget)?)
        } else {
            None
        };
        budget.charge_work((reading.memory_used() as u64).div_ceil(OPENED))?;
        Ok(answer)
    }
}

/// The revision `shape` covers whole, by its index, none within for the file;
/// none where it covers neither.
fn covered(shape: &Shape) -> Option<Option<usize>> {
    match shape.covers()? {
        Covered::File => Some(None),
        Covered::Revision(index) => Some(Some(index)),
        _ => None,
    }
}

/// Each dictionary of `signatures` once, by where it is, and which of those
/// each signature's is: what's kept of each is `size` bytes, and an [`Arc`] a
/// signature.
fn distinct<'a, 'o>(
    signatures: &'a [Signature<'o>],
    size: usize,
    budget: &mut Budget,
) -> Result<(Vec<&'a Signature<'o>>, Vec<usize>), Error> {
    let mut met: HashMap<*const Dict, usize> = HashMap::new();
    let mut each = Vec::new();
    let mut asked = Vec::new();
    let kept = size_of::<(*const Dict, usize, usize, Arc<()>)>();
    for signature in signatures {
        budget.charge_work(1)?;
        budget.charge_memory(kept)?;
        let new = asked.len();
        let at = match signature.dict() {
            Some(dict) => *met.entry(std::ptr::from_ref(dict)).or_insert(new),
            None => new,
        };
        if at == new {
            budget.charge_memory(size)?;
            asked.push(signature);
        }
        each.push(at);
    }
    Ok((asked, each))
}

/// How many bytes of a revision opened as a file, or of what its object
/// streams decode to, are a unit of work: fewer than the
/// [`WORK_BYTES`](pdf_objects::limits::WORK_BYTES) of those hashed, as
/// they're read as objects, which costs more a byte.
const OPENED: u64 = 8;

/// The units of work each object a revision's cross-references list costs,
/// opened again there, and each of its pages. With [`OPENED`] they come to
/// about what opening one was measured to take, at the pace of a unit of
/// hashing; one made to be a single array of numbers takes some ten times it.
const ENTRY: u64 = 64;
const PAGE: u64 = 8;

/// Whether `prefix`, `file` up to where its revision `index` ends, is that
/// revision as it was written: it has the same revisions to there, the last
/// ending where it does. One scanned for its objects has none, and one that
/// takes a password this file wasn't opened by doesn't read.
fn as_written<P: ByteSource, S: ByteSource>(
    prefix: &Reading<P>,
    index: usize,
    file: &Reading<S>,
) -> bool {
    let ends = |revisions: &[pdf_structure::Revision]| revisions.last().and_then(|last| last.end);
    let known = &file.revisions()[..=index];
    let opens = matches!(
        prefix.encryption(),
        Encryption::None | Encryption::Opened { .. }
    );
    opens && prefix.revisions().len() == known.len() && ends(prefix.revisions()) == ends(known)
}

/// The signatures of the file `reading` reads, whose catalog is `catalog` and
/// whose pages are `table`'s, found as [`Pdf::signatures`] finds a file's.
fn signatures_of<'r, S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &'r Reading<S>,
    catalog: &'r Dict,
    table: Option<&'r PageTable>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Signatures<'r>, Error> {
    let form = form_of(reading, catalog, table, rules, budget, &mut ())?;
    let form = form.as_ref();
    let read = Signatures::read(reading, catalog, form, rules, budget, sink);
    Ok(read?)
}

/// A reading's source as the signed file it is; and the error it last gave,
/// which a [`FileError`] has the words of alone.
struct Bytes<'a, S> {
    source: &'a S,
    failed: RefCell<Option<io::Error>>,
}

impl<'a, S: ByteSource> Bytes<'a, S> {
    fn of(source: &'a S) -> Self {
        Self {
            source,
            failed: RefCell::new(None),
        }
    }

    /// `answer`, a source that failed said as the reading says it.
    fn asked<T>(&self, answer: Result<T, pdf_signatures::Error>) -> Result<T, Error> {
        answer.map_err(|error| match (error, self.failed.take()) {
            (pdf_signatures::Error::File(_), Some(failed)) => read::Error::Io(failed).into(),
            (error, _) => error.into(),
        })
    }
}

impl<S: ByteSource> SignedFile for Bytes<'_, S> {
    fn len(&self) -> u64 {
        self.source.len() as u64
    }

    fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
        let place = |at| {
            usize::try_from(at).map_err(|_| FileError::new("a place in the file past memory's"))
        };
        let range = place(range.start)?..place(range.end)?;
        self.source.read_at(range).map_err(|error| {
            let words = chain(&error).to_string();
            *self.failed.borrow_mut() = Some(error);
            FileError::new(words)
        })
    }
}
