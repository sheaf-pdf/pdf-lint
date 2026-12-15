//! Lazy and whole-file PDF structure reader built on [`pdf_tokenizer`] and [`Parser`].
//!
//! [`Reading::open`] parses a file's header, `startxref`, cross-reference chain (`xref` tables
//! and cross-reference streams along `/Prev`), [`Revision`] boundaries, and security handler
//! under [`Options`]. Indirect objects and object streams are then parsed and decoded on demand
//! across threads, or materialized all at once into a [`Document`] ([`document`],
//! [`Reading::into_document`], [`Reading::to_document`], [`WithReading`]).
//!
//! - **Offsets & spans:** Cross-reference offsets count from `%PDF-` (ISO 32000-2, §7.5.2),
//!   ignoring leading preamble bytes, while every returned [`Span`], [`Record`], and fault
//!   offset is an exact byte index in the underlying [`ByteSource`] (see [`Facts::header_offset`]).
//!   Position-based sources such as [`FileBytes`] read growing byte windows on demand.
//! - **Reading rules ([`Rules`]):** [`Rules::Iso`] (default) reads tokens by ISO 32000-2's
//!   lexical rules, decodes filters by qpdf's reading, and locates slightly shifted
//!   cross-reference sections or entries when verified against object headers, falling back to
//!   full-file scanning (handling missing `endstream` markers via [`Fault::StreamEnd`], unclosed
//!   literal strings via [`Fault::Unclosed`] / [`Fault::Earlier`], and line-start objects inside
//!   strings via [`Fault::InString`]). [`Rules::Pdfium`] follows PDFium's lexical rules, filter
//!   reading, and cross-reference / fallback scan rules instead. Unreadable objects report
//!   structured reasons via [`Unread`] ([`Undecoded`], [`Unfiltered`], [`Unindexed`]).
//! - **Streams, encryption, and revisions:** Cross-reference streams, object streams, and general
//!   stream payloads ([`Reading::data`], [`Reading::decoded_within`]) are decrypted via
//!   [`pdf_crypt`] ([`Options::passwords`], [`Reading::unlock`], [`Document::encryption`]) and
//!   inflated via [`pdf_filters`] within [`Options::bounds`] ([`Bounds::stream_bytes`] a stream,
//!   [`Bounds::memory`] in all). Objects inside object streams carry [`Span::stream`] spans,
//!   locked strings remain [`Str::Encrypted`], and earlier revisions can be opened as standalone
//!   byte prefixes via [`Reading::prefix`] ([`Prefix`]).
//!
//! # What's Encrypted
//!
//! The rules below define which strings and streams are decrypted on read and encrypted on write
//! ([`write::Encrypting`](crate::write::Encrypting)), along with the ISO 32000-2 clauses and unit
//! tests that verify symmetry:
//!
//! - **Every string of an object read at its offset** is decrypted with
//!   the object's key, made from its number and generation, and stays
//!   where it was written; a stream's dictionary's strings too (7.6.2,
//!   7.6.3). A string that doesn't decrypt cleanly is a fault, and what
//!   decrypted is kept. Held by
//!   `each_kind_of_encryption_decrypts_its_strings_where_they_are`,
//!   `a_streams_dictionary_strings_decrypt_but_its_data_is_left_as_written`
//!   and `strings_that_dont_decrypt_cleanly_are_said_once_an_object_and_a_fault`.
//!   The writer encrypts every string of an object it writes so, in its
//!   form, AES's IV the write's own, from the operating system. Held by
//!   `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`,
//!   `objects_encrypt_as_the_lazy_reader_decrypts`,
//!   `objects_encrypt_alike_every_time` and
//!   `ivs_are_keyed_by_what_the_object_is`.
//!   But for these, which are left as written, both ways:
//!   - **The encryption dictionary's:** the trailer's `/Encrypt`, every
//!     earlier cross-reference section's along `/Prev` (an earlier
//!     update's dictionary), and the objects its entries refer to, where
//!     the reader reads them to open the file (7.6.2), which `/EFF`'s
//!     isn't: the handler doesn't open by it, so it's decrypted as any
//!     object. Held by
//!     `an_encrypted_files_strings_are_ciphertext_but_its_encryption_dictionarys`,
//!     `an_earlier_updates_encryption_dictionary_isnt_decrypted_either`,
//!     `what_an_encryption_dictionarys_values_refer_to_is_read_as_written`
//!     and `what_an_eff_refers_to_is_decrypted_as_any_object`.
//!     The writer writes those of the reading it encrypts as, by number,
//!     whole, as they are; a dictionary shaped as one at another number is
//!     encrypted. A whole file has one section, whose `/Encrypt` is the
//!     only one: there, an earlier section's, or one the writer writes
//!     elsewhere, is encrypted as any object. Held by
//!     `xref_streams_metadata_and_the_encrypt_dict_stay_plain`,
//!     `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`,
//!     `an_earlier_revision_s_encryption_dictionary_is_written_whole_as_any_object`
//!     and `an_object_at_a_moved_encryption_dictionary_s_number_is_encrypted`.
//!   - **A signature's `/Contents`,** in a dictionary with `/ByteRange` and
//!     a string `/Contents` whose `/Type` is `/Sig`, `/DocTimeStamp` or
//!     none (7.6.2): a `/Type /Sig` dictionary without `/ByteRange` isn't
//!     one. Held by
//!     `a_signatures_contents_isnt_decrypted_whatever_its_type` and
//!     `each_kind_of_encryption_decrypts_its_strings_where_they_are`; and
//!     `xref_streams_metadata_and_the_encrypt_dict_stay_plain` and
//!     `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`.
//!   - **A cross-reference stream's,** read as the trailer or as an object
//!     (7.5.8.2); not a dictionary typed `/XRef` that isn't a stream.
//!     Held by
//!     `a_cross_reference_streams_strings_are_read_as_written_in_a_file_that_opens`;
//!     and `xref_streams_metadata_and_the_encrypt_dict_stay_plain` and
//!     `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`.
//! - **An object in an object stream** isn't decrypted itself: it's read
//!   from the stream's decrypted data, its strings as they are there
//!   (7.5.7, 7.6.2). Held by
//!   `an_object_streams_own_crypt_filter_says_how_its_data_decrypts` and
//!   `an_encrypted_files_object_streams_decrypt_by_the_reader_as_through_qpdf`.
//!   Where the stream's data is in the clear, by `/StmF` or its own crypt
//!   filter `/Identity`, and strings aren't, so are its objects' strings:
//!   the reader records the stream ([`Document::in_the_clear`]), whether it
//!   decoded it or a decoder did. Held by
//!   `an_object_stream_left_in_the_clear_where_strings_arent_is_recorded`.
//!   The writer writes a member's strings as they are, and encrypts the
//!   container whole, as a stream; and makes none where streams are left
//!   in the clear and strings aren't, whose strings would then be in the
//!   clear ([`Encryptor::packs`](crate::write::Encryptor::packs)). Held by
//!   `a_container_is_encrypted_whole_where_the_method_packs`.
//! - **An object stream's data** is decrypted before it's decoded: by the
//!   stream's own `/Crypt` filter when it has one, the one its `/Name`
//!   names (`/Identity` when it names none), else as the encryption
//!   dictionary's `/StmF` says (7.6.6). Held by
//!   `an_object_streams_own_crypt_filter_says_how_its_data_decrypts`,
//!   `an_encrypted_object_stream_is_decrypted_and_decoded_without_the_decoder`
//!   and `a_file_whose_strings_and_streams_arent_encrypted_reads_whole_without_its_password`.
//!   The writer encrypts a container it writes as `/StmF` says, as it has
//!   no crypt filter of its own. Held by
//!   `a_container_is_encrypted_whole_where_the_method_packs`.
//! - **A cross-reference stream's data** is read as written, never
//!   decrypted (7.5.8.2), and **no other stream's data is read** as the
//!   file is read: it stays where it was written
//!   ([`Data::At`](pdf_objects::object::Data::At)), encrypted. Held by
//!   `a_cross_reference_streams_strings_are_read_as_written_in_a_file_that_opens`
//!   and `a_streams_dictionary_strings_decrypt_but_its_data_is_left_as_written`.
//!   A reading hands out no bytes of an encrypted file as written
//!   ([`Reading::bytes`]), so they can't pass for plaintext. Held by
//!   `an_encrypted_readings_bytes_are_refused_but_its_object_streams`.
//!   The writer writes a cross-reference stream whole as it is. Held by
//!   `xref_streams_metadata_and_the_encrypt_dict_stay_plain`.
//! - **A stream's data handed out** ([`Reading::data`], and decoded,
//!   [`Reading::decoded_within`]) is decrypted as an object stream's is: by
//!   the stream's own `/Crypt` filter when it has one, else as `/StmF` says
//!   (7.6.6). Data that doesn't decrypt cleanly is an error holding what
//!   did ([`Error::Decrypt`]). Held by
//!   `each_kind_of_encryption_hands_out_each_streams_data_decrypted`,
//!   `a_streams_own_crypt_filter_says_how_its_data_is_handed_out` and
//!   `a_streams_data_that_doesnt_decrypt_cleanly_is_an_error_holding_what_did`.
//!   The writer encrypts a stream's data so, before its dictionary, so
//!   that its `/Length` is the encrypted data's; refused, nothing written,
//!   where its own crypt filter names one the dictionary hasn't
//!   ([`write::Unencryptable`](crate::write::Unencryptable)). Held by
//!   `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`
//!   and `what_cant_be_encrypted_is_refused_and_nothing_written`. Under a new
//!   encryption that encrypts metadata, the writer takes the document's
//!   metadata stream's own `/Crypt` filter `/Identity` out of its `/Filter`
//!   and `/DecodeParms` as it writes it, so that its data is encrypted as
//!   `/EncryptMetadata` says (7.6.4.2, 14.3.2); under a reading's own
//!   encryption it writes it as read, as any stream's own. Held by
//!   `a_new_encryption_drops_the_metadata_streams_own_identity_crypt`.
//!   But for these:
//!   - **A cross-reference stream's** is handed out as written (7.5.8.2).
//!     Held by `a_cross_reference_streams_data_is_handed_out_as_written`.
//!   - **The catalog's metadata stream's,** under `/EncryptMetadata
//!     false`, is handed out as written, whether the file opens or not, as
//!     the [`Document`]'s metadata is (7.6.4.2 and 14.3.2); not a page's.
//!     Held by
//!     `metadata_not_encrypted_is_handed_out_as_written_whether_the_file_opens_or_not`.
//!     The writer writes it as it is, and encrypts a page's. Held by
//!     `xref_streams_metadata_and_the_encrypt_dict_stay_plain` and
//!     `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`.
//!   - **The catalog's metadata stream's under `/EncryptMetadata false`
//!     whose own `/Crypt` filter names one that encrypts it** is decrypted
//!     by that, as a stream's own crypt filter overrides the file's
//!     (7.4.10, 7.6.6); refused in a file no password opened
//!     ([`Error::Locked`]), whose streams are encrypted or not, and in one
//!     whose security handler the reader can't open
//!     ([`Error::Unsupported`]). Held by
//!     `metadata_not_encrypted_whose_own_crypt_filter_encrypts_it_is_decrypted_by_it`
//!     and `a_metadata_stream_and_an_embedded_file_decrypt_as_through_qpdf_but_where_it_ignores_eff`.
//!   - **An embedded file's** (`/Type /EmbeddedFile`), in a file whose
//!     encryption dictionary has an `/EFF`, is decrypted by the crypt
//!     filter `/EFF` names, unless the stream has a `/Crypt` filter of its
//!     own, which decrypts it instead (7.6.6 and Table 20); `/EFF` is
//!     followed where it's a reference, as `/StmF` is, and counts from `/V`
//!     4, below which it isn't read. Without a crypt filter of its own,
//!     it's refused in a file no password opened ([`Error::Locked`]), whose
//!     streams are encrypted or not, unless `/EFF` is `/Identity`; and,
//!     where `/EFF` isn't a name, which doesn't say how embedded files are
//!     encrypted, in a file that opened ([`Error::Encrypted`]). qpdf
//!     decrypts one without a crypt filter of its own as `/StmF` says,
//!     reading `/EFF` only for what a writer should encrypt new embedded
//!     files by. Held by
//!     `an_embedded_files_data_under_eff_is_decrypted_by_it` and
//!     `a_metadata_stream_and_an_embedded_file_decrypt_as_through_qpdf_but_where_it_ignores_eff`.
//!     The writer encrypts one by `/EFF` so, and where `/EFF` isn't a name
//!     refuses one without a crypt filter of its own, writing nothing.
//!     Held by
//!     `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`
//!     and `what_cant_be_encrypted_is_refused_and_nothing_written`.
//!   - **In a file no password opened,** each is refused, as it may be
//!     ciphertext ([`Error::Locked`]); but in one whose streams aren't
//!     encrypted ([`Encryption::Plain`]), handed out as written, unless the
//!     stream's own `/Crypt` filter encrypts it. Held by
//!     `a_locked_files_streams_are_refused` and
//!     `a_plain_files_streams_are_handed_out_as_written_but_one_its_own_crypt_filter_encrypts`.
//!     The writer has no encryptor of such a reading, as it has no key
//!     ([`Encryptor::of`](crate::write::Encryptor::of)). Held by
//!     `an_encryptor_isnt_had_of_a_locked_plain_or_unsupported_reading`.
//!   - **In a file whose security handler the reader can't open,** each is
//!     refused ([`Error::Unsupported`]). Held by
//!     `an_unsupported_handlers_streams_are_refused`. Nor has the writer.
//!     Held by
//!     `an_encryptor_isnt_had_of_a_locked_plain_or_unsupported_reading`.
//!   - **A stream the encryption dictionary refers to,** among the objects
//!     whose strings are left as written, is refused
//!     ([`Error::Encrypted`]). Held by
//!     `a_stream_the_encryption_dictionary_refers_to_is_refused`. The
//!     writer writes it whole as it is, as it does the dictionary, and
//!     refuses its data asked of the encryptor alone. Held by
//!     `what_cant_be_encrypted_is_refused_and_nothing_written`.
//! - **`/Identity`:** strings are left as written when `/StrF` is
//!   `/Identity`, as it is by default from `/V` 4, and object streams'
//!   data when `/StmF` is (7.6.6 and Table 20). A file whose strings and
//!   streams both are reads whole though no password it's given opens it
//!   ([`Encryption::Plain`]), but for an object stream whose own `/Crypt`
//!   filter encrypts it. Held by
//!   `an_encrypted_files_strings_are_ciphertext_but_its_encryption_dictionarys`,
//!   `an_encrypted_object_stream_is_decrypted_and_decoded_without_the_decoder`
//!   and `a_file_whose_strings_and_streams_arent_encrypted_reads_whole_without_its_password`.
//!   The writer writes them as they are so, and a stream whose own crypt
//!   filter is `/Identity`, from `/V` 4, below which there are no crypt
//!   filters. Held by
//!   `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`.
//! - **Metadata under `/EncryptMetadata false`,** which counts from `/V`
//!   4: the catalog's metadata stream's data is in plain view
//!   ([`Document::metadata`]), whether the file opens or not, and its
//!   dictionary's strings are decrypted as any object's are (7.6.4.2 and
//!   14.3.2). Held by
//!   `metadata_not_encrypted_is_in_plain_view_whether_the_file_opens_or_not`
//!   and `metadata_not_encrypted_has_its_dictionarys_strings_decrypted_all_the_same`.
//!   The writer writes its data as it is, and encrypts its dictionary's
//!   strings. Held by
//!   `xref_streams_metadata_and_the_encrypt_dict_stay_plain` and
//!   `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`.
//! - **The trailer** isn't an object: its strings, its `/ID` among them,
//!   are read as written (7.5.5, 7.6.2). An object its `/ID` refers to,
//!   though the `/ID` should be direct, is left as written too, as what
//!   the encryption dictionary's entries refer to is. Held by
//!   `the_trailers_id_is_read_as_written_in_a_file_that_opens`. The writer
//!   writes a trailer as it is, never through the encryptor, a
//!   cross-reference stream's too. Held by
//!   `each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear`.
//! - **An object the writer copies** as the bytes it was read from
//!   ([`write::Body::Read`](crate::write::Body::Read)) is written as it
//!   was, ciphertext and all, only at its number, under an encryptor of
//!   the reading it was read in, and only where this list says the same of
//!   it in the file written as in the file read: not an earlier section's
//!   encryption dictionary in a whole file, nor, under `/EncryptMetadata
//!   false`, the metadata stream the catalog named and names no longer.
//!   Held by
//!   `objects_at_offsets_are_copied_under_their_own_reading_s_encryption_alone`,
//!   `an_object_the_list_says_otherwise_of_in_the_file_written_isn_t_copied`
//!   and `an_earlier_revision_s_encryption_dictionary_is_written_whole_as_any_object`.
//!   A member of an object stream, plaintext there, is copied into one of
//!   the write's, encrypted whole, or into none. Held by
//!   `members_are_copied_into_object_streams_under_any_encryption`.
//!
//! In a file it doesn't open, the encryption dictionary's strings, a
//! cross-reference stream's and the trailer's are read as written all the
//! same. Held by
//! `an_encrypted_files_strings_are_ciphertext_but_its_encryption_dictionarys`.
//! A reading read on demand decrypts what the whole read does, each object
//! as it's first read. Held by
//! `a_reading_on_demand_is_the_whole_read_in_any_order_on_any_thread`.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use pdf_tokenizer::{Kind, Token, Tokenizer, is_delimiter, is_white_space};

use pdf_crypt::{Encoded, Handler, Method, Password, Refused};
use pdf_filters::{Backend, Filter, Layout, Predictor};
use pdf_objects::Resolve;
use pdf_objects::fault::{Place, Sink, quote};
use pdf_objects::object::{Dict, Entry, Object, ObjectId, Span, Str, Value};
use pdf_objects::parse::{self, Body, Parser};
use pdf_objects::streams::filter_reading;
use pdf_objects::version::Version;

use crate::crypt::{self, Eff, Get, List, Stream, follow, is_xref};
use crate::filter;
pub use crate::filter::{FILTERS, FilterChain, Unfiltered};
use crate::phases::phase;
use crate::source::{
    DataExtent, Document, Encryption, Facts, Held, Origin, Record, Revision, RevisionEnd, Trailer,
    Uncrypt, Unread, Unsupported, Update, XrefKind,
};

mod fault;
mod file;
mod options;
mod pdfium;
mod reading;
pub(crate) mod recovery;
mod sections;
mod segments;
mod window;
mod with_reading;

pub use fault::{Fault, FaultKind, ParseKind, RowShape, Unwritten};
#[cfg(any(unix, windows))]
pub use file::FileBytes;
pub use file::Identity;
pub(crate) use options::Caps;
pub use options::{Faults, Options};
pub use pdf_objects::{Bounds, Rules};
use pdfium::{Loaded, Rebuild, Stop};
pub(crate) use reading::missing;
pub use reading::{
    ByteSource, Entries, Error, Ids, Prefix, Reading, SourceId, viewed, viewed_standard,
};
#[cfg(any(test, fuzzing))]
pub(crate) use recovery::header_exactly;
use recovery::{Found, Shift, count};
pub use sections::{FirstObject, SectionFault, SectionRow, SectionRows, Sections};
pub use segments::Segments;
use window::{Bytes, InMemory, Window};
pub use with_reading::WithReading;

/// How deeply arrays and dictionaries may nest in an object the reader
/// reads: pdf-objects' parser's default, [`pdf_objects::parse::NESTING`],
/// at the version the reader takes, a limit for the stack's sake (of kind
/// 4, [`pdf_objects::limits`]).
pub const NESTING: usize = pdf_objects::parse::NESTING;

/// How many cross-reference sections the reader reads along the `/Prev`
/// chain, at the most: a number of ours, far past what a file's updates
/// come to (a limit of kind 4, [`pdf_objects::limits`]). Those past it
/// aren't read ([`Fault::Sections`]).
pub const SECTIONS: usize = 1024;

/// How far from where the file puts a cross-reference section, or the
/// first object a section lists, the reader looks for it, in bytes either
/// way ([`Rules::Iso`]).
pub(crate) const NEAR: usize = 64;

/// What a cross-reference section says of an object number.
/// Not exhaustive: ISO 32000-2 leaves room for other kinds of entry (7.5.8.3),
/// which a later reader may tell apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum XrefEntry {
    /// In use, written at `offset`.
    InUse {
        /// Where its `n g obj` starts, in the file's bytes: what the section
        /// writes, past the header ([`Facts::header_offset`](crate::Facts::header_offset)).
        offset: usize,
        /// Its generation number.
        generation: u16,
    },
    /// The `index`th object of object stream `stream`.
    Compressed {
        /// The object stream's number.
        stream: u32,
        /// Which of the stream's objects it is, from 0.
        index: u32,
    },
    /// Free: the number isn't in use. Not exhaustive, so that it can come
    /// to say what the entry says of the number, as the others do.
    #[non_exhaustive]
    Free,
}

/// Why an object stream's data doesn't decode, for each object in it
/// ([`Unread::Container`]), its source. One that holds another crate's
/// error gives it as its own `source()`.
/// Not exhaustive, as reasons are found as the reader learns.
///
/// Its `Debug` is a derived one's, but for a crypt filter's name, which
/// prints as a [`Name`](pdf_objects::object::Name) does: its first 64
/// bytes, then its length, as a file may give a name of any length.
#[derive(Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Undecoded {
    /// The object its number names isn't a stream.
    #[error("it isn't a stream")]
    NotAStream,
    /// Its `/Filter` or `/DecodeParms` are ones the reader doesn't take.
    #[error(transparent)]
    Filters(#[from] Unfiltered),
    /// Its own `/Crypt` filter, named `filter`, encrypts it, in an
    /// encrypted file that no password the reader was given opens: its
    /// password is needed.
    #[error(
        "its own /Crypt filter, /{}, encrypts it, and no password the reader was given opens the file",
        quote(.filter)
    )]
    Encrypted {
        /// The crypt filter's name.
        filter: Vec<u8>,
    },
    /// Its data doesn't decrypt, and nothing of it did: pdf-crypt's fault,
    /// its `source()`.
    #[error("its data doesn't decrypt")]
    Decrypt(#[source] pdf_crypt::Fault),
    /// Another decoder's words, where one decodes for the reader: only the
    /// crate's own tests give one, qpdf, to set beside the reader's
    /// decoding. A reading never gives it.
    // Hidden, as only the tests' decoder gives it: not part of the API.
    #[doc(hidden)]
    #[error("{0}")]
    Other(String),
}

impl std::fmt::Debug for Undecoded {
    /// Bounded: as derived, the name written as a `Name` writes it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Undecoded::NotAStream => f.write_str("NotAStream"),
            Undecoded::Filters(why) => f.debug_tuple("Filters").field(why).finish(),
            Undecoded::Encrypted { filter } => (f.debug_struct("Encrypted"))
                .field("filter", &pdf_objects::object::Name::from(filter))
                .finish(),
            Undecoded::Decrypt(fault) => f.debug_tuple("Decrypt").field(fault).finish(),
            Undecoded::Other(why) => f.debug_tuple("Other").field(why).finish(),
        }
    }
}

/// Why an object stream's header doesn't say where its objects are (ISO
/// 32000-2, 7.5.7), for each object in it ([`Unread::ContainerHeader`]).
/// Not exhaustive, as reasons are found as the reader learns.
#[derive(Clone, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unindexed {
    /// The object its number names isn't a stream.
    #[error("it isn't a stream")]
    NotAStream,
    /// It isn't `/Type /ObjStm`.
    #[error("it isn't /Type /ObjStm")]
    NotAnObjectStream,
    /// Its `/N` or `/First` isn't a count.
    #[error("its /N or /First isn't a count")]
    Counts,
    /// Its header has fewer pairs of integers than its `/N` says.
    #[error("its header has {pairs} of its {count} pairs")]
    Pairs {
        /// How many it has.
        pairs: usize,
        /// How many its `/N` says.
        count: usize,
    },
    /// Its header gives a number that numbers no object.
    #[error("its header numbers no object")]
    Number,
    /// Its header gives an offset that isn't one.
    #[error("its header gives an offset that isn't one")]
    Offset,
}

/// What decodes what the reader can't: the object streams and strings of
/// an encrypted file it doesn't open. The reader asks twice at most: for
/// the object streams, then for the plaintext. Only the tests give one,
/// qpdf, to set the reader's decoding beside.
pub(crate) trait Decode {
    /// The data of each stream in `ids`, decoded (decompressed, and in an
    /// encrypted file decrypted), or why it can't be.
    fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>>;

    /// In an encrypted file, each object in `ids`, which hold strings in
    /// plain view, as the decoder reads it, its strings decrypted, or why it
    /// can't be: each string's plaintext is taken from where the string is
    /// in it. By default it gives none, and the strings stay ciphertext.
    fn plaintext(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Object, String>> {
        let _ = ids;
        BTreeMap::new()
    }

    /// `stream`, which isn't encrypted, decoded from its bytes alone, when
    /// [`Decode::decode`] couldn't decode it by its number: a later update
    /// can give the number to another object, and a decoder that finds
    /// streams by number then finds that one; or the decoder can't read
    /// the file. The reader asks it only when it's made to ask the decoder
    /// for every stream, as the tests do to set the two side by side. By
    /// default, it can't be.
    fn decode_written(&self, stream: Written) -> Result<Vec<u8>, String> {
        let _ = stream;
        Err("nothing decodes a stream from its bytes".to_string())
    }
}

/// A stream as written: its `/Filter`'s and `/DecodeParms`'s values and its
/// data, each its bytes in the file.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Written<'a> {
    pub(crate) filter: &'a [u8],
    pub(crate) parms: Option<&'a [u8]>,
    pub(crate) data: &'a [u8],
}

/// Decoded data given beforehand, by stream.
impl Decode for BTreeMap<ObjectId, Vec<u8>> {
    fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
        (ids.iter())
            .map(|&id| {
                let data = self.get(&id).cloned();
                (id, data.ok_or_else(|| format!("no data for {id} R")))
            })
            .collect()
    }
}

/// The file `file` is, read whole under `options`: opened as
/// [`Reading::open`] opens it, by the passwords they give where it's
/// encrypted (the empty password, given none), as of the section they name,
/// then every object read, as [`Reading::into_document`] reads them, which
/// can't fail in memory. The reading is dropped, so its document's streams,
/// whose data is where it was written
/// ([`Data::At`](pdf_objects::object::Data::At)), can't be written by the
/// writer, which reads them from the reading their records are of: a
/// document to write is made by [`Reading::to_document`], that reading
/// given to the write ([`write::ReadFrom`](crate::write::ReadFrom)), or
/// taken by a reading of the file opened again ([`Reading::adopt`]).
///
/// ```
/// use pdf_structure::pdf_crypt::Password;
/// use pdf_structure::read::{self, Options};
///
/// let file = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n\
///     xref\n0 2\n0000000000 65535 f \n0000000009 00000 n \n\
///     trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n45\n%%EOF\n";
/// let doc = read::document(file, &Options::DEFAULT);
/// assert!(doc.catalog().is_some());
/// // Given passwords, which a file that isn't encrypted doesn't ask for.
/// let given = [Password("secret")];
/// let mut options = Options::DEFAULT;
/// options.passwords = &given;
/// assert_eq!(read::document(file, &options), doc);
/// ```
#[must_use]
pub fn document(file: &[u8], options: &Options<'_>) -> Document {
    read_as(file, None, true, options)
}

/// The filters a stream's dictionary `dict` names by its `/Filter` and
/// `/DecodeParms`, in order, as the reader reads them to decode a stream
/// ([`Reading::decoded_within`]), a reference among them that doesn't read
/// taken for none, as the reading takes it; so that a reader of its own
/// decodes one through [`pdf_filters`] as a reading does: by qpdf's reading
/// (this module's [`Unfiltered`] says each way it departs from what
/// ISO 32000-2, 7.4, leaves open), `/Crypt` no filter, as the streams it
/// decodes are decrypted first. None for no `/Filter`, a null or an empty
/// array. A reference among them is followed by `resolve`, which gives the
/// object it refers to, none for no object, which is null (7.3.10), and
/// none too for one that doesn't read, as a reading reads its own stream's
/// (qpdf reads such an object as null); with no `resolve`, a reference is
/// refused, as a cross-reference stream's dictionary, whose values are
/// direct (7.5.8.2), is read. Under `rules`, the reading's
/// ([`Options::rules`]), as a reading follows them: under [`Rules::Iso`]
/// through its chain of references (7.3.10); under [`Rules::Pdfium`] as
/// PDFium reads a stream's filters
/// ([`parse_filter_chain_with`](pdf_objects::streams::parse_filter_chain_with)).
///
/// ```
/// use pdf_structure::pdf_filters::Filter;
/// use pdf_structure::pdf_objects::{self, Dict, Object, ObjectId, Rules};
/// use pdf_structure::read::{self, Unfiltered};
///
/// let mut dict = Dict::new();
/// dict.set("Filter", vec![Object::name("AHx"), Object::reference(7)]);
/// let flate = Object::name("FlateDecode");
/// let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
///     (id == ObjectId::new(7, 0)).then_some(&flate)
/// });
/// let filters = read::filters(&dict, Some(&resolve), Rules::Iso).unwrap();
/// assert!(matches!(filters[..], [Filter::AsciiHex, Filter::Flate { .. }]));
/// assert_eq!(read::filters(&dict, None, Rules::Iso), Err(Unfiltered::Reference));
/// ```
///
/// # Errors
///
/// What the reader doesn't take of them ([`Unfiltered`]): a `/Filter`
/// that isn't a name or an array of names, more than 25 of them
/// ([`FILTERS`]), a filter it doesn't decode, `/DecodeParms` it can't
/// take, or a reference where no `resolve` follows one; or one reached
/// through a chain of more references than
/// [`HOPS`](pdf_objects::limits::HOPS) ([`Unfiltered::Chain`]), the
/// reader's cap and not the file's damage, which a reading says as
/// [`Why::Capped`](pdf_objects::Why::Capped).
pub fn filters<'o>(
    dict: &'o Dict,
    resolve: Option<&dyn Resolve<'o>>,
    rules: Rules,
) -> Result<Vec<Filter>, Unfiltered> {
    match resolve {
        None => filter::filters(dict, None, rules),
        Some(resolve) => filter::filters(dict, Some(&|id| quiet(resolve, id)), rules),
    }
}

/// Object `id` as a reading reads what a stream's filters and its
/// decryption rest on (a reference in `/Filter` or `/DecodeParms`, in a
/// crypt filter's, or on the way to the catalog's `/Metadata`): none where
/// `resolve` has none, and none too where it doesn't read, which a reading
/// reads as null, as qpdf's reading does, so that a stream is decoded or
/// decrypted by what does read. It's how [`filters`] and [`filter_chain`]
/// follow a reference, and how the writer finds what it encrypts by, so
/// that what it writes reads back as the reading read it.
pub(crate) fn quiet<'o, R: Resolve<'o> + ?Sized>(resolve: &R, id: ObjectId) -> Option<&'o Object> {
    resolve.resolve(id).ok().flatten()
}

/// Reads `dict`'s `/Filter` and `/DecodeParms` pipeline by the same rules as [`filters`], a
/// reference that doesn't read taken for none as it takes one, stopping at the first
/// non-standard filter instead of refusing it ([`Reading::decoded_standard_within`]).
///
/// Leading standard filters (`FlateDecode`/`Fl`, `LZWDecode`/`LZW`, `ASCIIHexDecode`/`AHx`,
/// `ASCII85Decode`/`A85`, `RunLengthDecode`/`RL`, and `/Crypt`) are validated and returned in
/// [`FilterChain::standard`]. If a non-standard filter (such as `DCTDecode`/`DCT`,
/// `CCITTFaxDecode`/`CCF`, `JBIG2Decode`, or `JPXDecode`) is encountered, parsing stops there and
/// returns that filter (with ISO 32000-2 §8.9.7 Table 92 abbreviations `CCF` and `DCT` expanded),
/// its resolved `/DecodeParms` dictionary, and any filters listed after it in
/// [`FilterChain::tail`].
///
/// Pass `None` for `resolve` when indirect references are forbidden (such as cross-reference
/// streams or direct inline image dictionaries), or `Some(&resolve)` to follow indirect references
/// as `rules` follow them; a reference to an object that doesn't read is none, as [`filters`]
/// reads one.
///
/// ```
/// use pdf_structure::pdf_filters::Filter;
/// use pdf_structure::pdf_objects::{Dict, Object, ObjectId, Rules, resolve_fn};
/// use pdf_structure::read;
///
/// let mut dict = Dict::new();
/// dict.set("Filter", vec![Object::name("Fl"), Object::name("DCT")]);
/// let mut parms = Dict::new();
/// parms.set("ColorTransform", 1);
/// let parms_obj = Object::from(parms);
/// dict.set("DecodeParms", vec![Object::null(), Object::reference(5)]);
///
/// let resolve = resolve_fn(|id: ObjectId| (id == ObjectId::new(5, 0)).then_some(&parms_obj));
/// let chain = read::filter_chain(&dict, Some(&resolve), Rules::Iso).unwrap();
/// assert!(matches!(chain.standard[..], [Filter::Flate { .. }]));
/// let tail = chain.tail.unwrap();
/// assert_eq!(tail.first.name.as_bytes(), b"DCTDecode");
/// assert_eq!(
///     tail.first.parms.as_ref().and_then(|d| d.get(b"ColorTransform")).and_then(Object::as_integer),
///     Some(1)
/// );
/// assert!(tail.after.is_empty());
/// ```
///
/// # Errors
///
/// Returns [`Unfiltered`] if `/Filter` is not a name or array of names, lists more than
/// [`FILTERS`] entries, pairs with a mismatched `/DecodeParms` array length, supplies invalid
/// parameters to a leading standard filter, or holds a reference when `resolve` is `None`; or
/// reaches one through a chain of more references than [`HOPS`](pdf_objects::limits::HOPS)
/// ([`Unfiltered::Chain`]), the reader's cap and not the file's damage, which a reading says
/// as [`Why::Capped`](pdf_objects::Why::Capped).
pub fn filter_chain<'o>(
    dict: &'o Dict,
    resolve: Option<&dyn Resolve<'o>>,
    rules: Rules,
) -> Result<FilterChain, Unfiltered> {
    match resolve {
        None => filter::filter_chain(dict, None, rules),
        Some(resolve) => filter::filter_chain(dict, Some(&|id| quiet(resolve, id)), rules),
    }
}

/// `data` decoded by `filters` as pdf-filters' `decode_as` decodes it, and
/// how many bytes the filters wrote in all
/// ([`pdf_filters::decode_into_counted`]), which a failure says it spent
/// ([`Unreadable::with_spent`](pdf_objects::Unreadable::with_spent)).
pub(crate) fn decode_counted(
    data: &[u8],
    filters: &[Filter],
    limit: usize,
    backend: Backend,
    reading: pdf_filters::Reading,
) -> (usize, Result<Vec<u8>, pdf_filters::Error>) {
    let mut out = Vec::new();
    let (spent, decoded) =
        pdf_filters::decode_into_counted(data, filters, limit, backend, reading, &mut out);
    out.shrink_to_fit();
    let decoded = match decoded {
        Ok(()) => Ok(out),
        Err(pdf_filters::Faults(faults)) => Err(pdf_filters::Error { data: out, faults }),
    };
    (spent, decoded)
}

/// The values of encryption dictionary `dict` that pdf-crypt's security
/// handler opens a file by ([`pdf_crypt::Dictionary`]), as the reader
/// reads them to open the file, so that a reader of its own opens one as
/// a reading does: each value followed where it's a reference, once, by
/// `resolve`, which gives the object it refers to, none for no object,
/// which is null (ISO 32000-2, 7.3.10); a value of another type than its
/// field's is none. `resolve` is asked of each reference in turn, in the
/// order the reader reads them (`/CF`, each of its crypt filters and its
/// `/CFM`; then `/Filter`, `/V`, `/R`, `/Length`, `/O`, `/U`, `/OE`, `/UE`,
/// `/Perms`, `/P`, `/EncryptMetadata`, `/StmF` and `/StrF`), so it learns
/// every object the dictionary refers to, which are the dictionary's own,
/// and never encrypted (7.6.2); and it gives each owned or lent, as a
/// reader that reads them for the dictionary alone holds none of them.
/// `/EFF`, which counts from `/V` 4, isn't among them: pdf-crypt's handler
/// doesn't open by it.
///
/// ```
/// use std::borrow::Cow;
///
/// use pdf_structure::pdf_objects::{Dict, Object, ObjectId};
/// use pdf_structure::read;
///
/// let mut dict = Dict::new();
/// dict.set("Filter", Object::name("Standard"));
/// dict.set("V", 4);
/// dict.set("StmF", Object::reference(9));
/// let mut asked = Vec::new();
/// let values = read::encryption(&dict, &mut |id: ObjectId| {
///     asked.push(id);
///     Some(Cow::Owned(Object::name("StdCF")))
/// });
/// assert_eq!((values.filter, values.v, values.r), (b"Standard".to_vec(), 4, 0));
/// assert_eq!(values.stm_f.as_deref(), Some(&b"StdCF"[..]));
/// assert_eq!(asked, [ObjectId::new(9, 0)]);
/// ```
#[must_use]
pub fn encryption<'o>(
    dict: &Dict,
    resolve: &mut dyn FnMut(ObjectId) -> Option<Cow<'o, Object>>,
) -> pdf_crypt::Dictionary {
    let mut get = |o: Option<&Object>| -> Option<Object> {
        let o = o?;
        match o.value() {
            Value::Ref(id) => resolve(*id).map(Cow::into_owned),
            _ => Some(o.clone()),
        }
    };
    let bytes = |o: Option<Object>| match o.map(Object::into_value) {
        Some(Value::String(s, _)) => Some(s.as_bytes().map(<[u8]>::to_vec).unwrap_or_default()),
        _ => None,
    };
    let name = |o: Option<Object>| o.and_then(|o| o.as_name().map(<[u8]>::to_vec));
    let integer = |o: Option<Object>| o.and_then(|o| o.as_integer());
    let mut crypt_filters = Vec::new();
    if let Some(Value::Dict(filters)) = get(dict.get(b"CF")).map(Object::into_value) {
        for (name, filter) in filters.iter() {
            let mut crypt_filter = pdf_crypt::CryptFilter::default();
            crypt_filter.name = name.to_vec();
            crypt_filter.method = match get(Some(filter)).map(Object::into_value) {
                Some(Value::Dict(filter)) => (get(filter.get(b"CFM")).as_ref())
                    .and_then(Object::as_name)
                    .map(<[u8]>::to_vec),
                _ => None,
            };
            crypt_filters.push(crypt_filter);
        }
    }
    // Each value in turn, as what each refers to is read, in this order.
    let mut values = pdf_crypt::Dictionary::default();
    values.filter = name(get(dict.get(b"Filter"))).unwrap_or_default();
    values.v = integer(get(dict.get(b"V"))).unwrap_or(0);
    values.r = integer(get(dict.get(b"R"))).unwrap_or(0);
    values.length = integer(get(dict.get(b"Length")));
    values.o = bytes(get(dict.get(b"O")));
    values.u = bytes(get(dict.get(b"U")));
    values.oe = bytes(get(dict.get(b"OE")));
    values.ue = bytes(get(dict.get(b"UE")));
    values.perms = bytes(get(dict.get(b"Perms")));
    values.p = integer(get(dict.get(b"P")));
    values.encrypt_metadata = match get(dict.get(b"EncryptMetadata")).map(Object::into_value) {
        Some(Value::Bool(b)) => Some(b),
        _ => None,
    };
    values.crypt_filters = crypt_filters;
    values.stm_f = name(get(dict.get(b"StmF")));
    values.str_f = name(get(dict.get(b"StrF")));
    values
}

/// The file `file` is, with `decoder` decoding what isn't in plain view.
#[cfg(test)]
pub(crate) fn read_with(file: &[u8], decoder: &dyn Decode) -> Document {
    read_as(file, Some(decoder), true, &Options::DEFAULT)
}

/// The file `file` is, with `decoder` asked for every stream the reader
/// would decode itself, as it was before it did: for the tests that set
/// the two side by side.
#[cfg(test)]
pub(crate) fn read_through(file: &[u8], decoder: &dyn Decode) -> Document {
    read_as(file, Some(decoder), false, &Options::DEFAULT)
}

/// The file `file` is, a stream decoding to at most `stream` bytes and
/// the file's to `budget` in all: for the tests of the bounds.
#[cfg(test)]
pub(crate) fn read_limited(file: &[u8], stream: usize, budget: usize) -> Document {
    let mut options = Options::DEFAULT;
    options.bounds = options.bounds.with_stream_bytes(stream).with_memory(budget);
    read_as(file, None, true, &options)
}

/// The file `file` is, reading no more than `entries` cross-reference
/// entries: for the tests of that cap.
#[cfg(test)]
pub(crate) fn read_listing(file: &[u8], entries: usize) -> Document {
    let mut options = Options::DEFAULT;
    options.caps.entries = Some(entries);
    read_as(file, None, true, &options)
}

/// The file read whole, through a [`Reading`] of its bytes.
fn read_as(
    file: &[u8],
    decoder: Option<&dyn Decode>,
    native: bool,
    options: &Options<'_>,
) -> Document {
    Reading::in_memory(file, options, native, decoder)
        .whole(decoder)
        .document
}

/// The file read whole by `passwords`, as [`document`] reads it, and the
/// security handler it opened the file with, for the oracle to decrypt
/// each stream as the reader would.
#[cfg(test)]
pub(crate) fn read_opened_by(file: &[u8], passwords: &[Password]) -> (Document, Option<Handler>) {
    let options = Options {
        passwords,
        ..Options::DEFAULT
    };
    let whole = Reading::in_memory(file, &options, true, None).whole(None);
    (whole.document, whole.handler)
}

/// A stream's data decoded, or as written or decrypted, or why not as
/// text, for the tests and fuzz bodies that set two side by side, as an
/// I/O error can't be compared: a decode error with what decoded, byte by
/// byte, and its faults, and a decrypt error with what decrypted, byte by
/// byte, and its fault, as their derived `Debug` wrote them, pdf-filters'
/// and pdf-crypt's `Debug` giving the data's length alone; any other by
/// its `Debug`.
#[cfg(any(test, fuzzing))]
pub(crate) fn shown(decoded: Result<Vec<u8>, Error>) -> Result<Vec<u8>, String> {
    decoded.map_err(|error| match error {
        Error::Decode(pdf_filters::Error { data, faults }) => {
            format!("Decode(Error {{ data: {data:?}, faults: {faults:?} }})")
        }
        Error::Decrypt(pdf_crypt::Error { data, fault }) => {
            format!("Decrypt(Error {{ data: {data:?}, fault: {fault:?} }})")
        }
        error => format!("{error:?}"),
    })
}

/// A reading read whole.
pub(crate) struct Whole {
    /// What it read.
    pub(crate) document: Document,
    /// The security handler it opened the file with.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) handler: Option<Handler>,
    /// Whether a stream it decoded began with less of its budget left than
    /// the stream's own limits allow ([`Reader::reached`]): the tests' and
    /// the fuzz target's.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) reached: bool,
}

/// What a reader knows of the file beside its objects, which a document
/// made of it holds ([`Reader::known`]).
struct Known {
    /// What it told of as it opened the file, in order.
    opened: Vec<(Place, Fault)>,
    /// Whether faults are looked for ([`Options::faults`]).
    wants: bool,
    /// The trailer.
    trailer: Trailer,
    /// The version in the header.
    version: Option<Version>,
    /// The newest section, when it updates one written before it.
    update: Option<Update>,
    /// Whether the file is encrypted, and if it is, whether it opened.
    encryption: Encryption,
    /// What the header and sections say of the file.
    facts: Facts,
    /// The file's revisions, the first first.
    revisions: Vec<Revision>,
    /// The largest number the entries list, a free one too, or a
    /// cross-reference stream is, which new ids start past.
    listed: Option<u32>,
    /// Whether the objects' strings are encrypted.
    encrypted: bool,
    /// Whether it decrypted the objects' strings itself.
    natively: bool,
    /// Whether the catalog's metadata stream is in plain view.
    plain_metadata: bool,
    /// The rules the file is read by ([`Options::rules`]).
    rules: Rules,
}

/// What befell an object stream's data as the reader decoded it
/// ([`Reader::object_stream`]).
#[derive(Debug, Clone, Copy, Default)]
struct Marks {
    /// Whether a fault cut it off.
    cut: bool,
    /// Whether that was a bound the reader decodes under
    /// ([`Bounds::stream_bytes`], [`Bounds::memory`]).
    capped: bool,
    /// Whether it didn't decrypt cleanly, what decrypted decoded.
    unclean: bool,
}

/// A document being made of a reader's reads, as the whole read makes it:
/// each object by number, with its record, and what the reader told of as
/// it read each, by kind, each kind by number, so that the faults are said
/// in the whole read's order, each once ([`Reader::faults`]).
#[derive(Default)]
struct Assembly {
    /// Each object read, with its record, or why it doesn't read.
    objects: BTreeMap<ObjectId, Held>,
    /// What the reader told of as it read each object in use, by the
    /// object's id, where it told of any.
    read: Vec<(ObjectId, Vec<(Place, Fault)>)>,
    /// As it decoded each object stream.
    containers: Vec<(Place, Fault)>,
    /// As it read each object in an object stream, by its id.
    members: Vec<(ObjectId, Vec<(Place, Fault)>)>,
    /// As it decrypted each object in use's strings.
    decrypted: Vec<(Place, Fault)>,
    /// Each object stream's decoded data, where its header read.
    decoded: BTreeMap<ObjectId, Vec<u8>>,
    /// The object streams whose decoded data is whole ([`Container`]).
    whole: BTreeSet<ObjectId>,
    /// The object streams whose objects' strings are in the clear, where
    /// the file's aren't.
    in_the_clear: BTreeSet<ObjectId>,
}

impl Assembly {
    /// The object entry `(n, (generation, entry))` lists, as reading it
    /// gave it, `read`.
    fn object(&mut self, (n, (generation, entry)): (u32, (u16, XrefEntry)), read: Read) {
        let Read {
            object,
            faults,
            decrypt,
        } = read;
        let id = match entry {
            XrefEntry::InUse { .. } => {
                let id = ObjectId::new(n, generation);
                if !faults.is_empty() {
                    self.read.push((id, faults));
                }
                self.decrypted.extend(decrypt);
                id
            }
            _ => {
                let id = ObjectId::new(n, 0);
                if !faults.is_empty() {
                    self.members.push((id, faults));
                }
                id
            }
        };
        let held = object.map(|(object, record)| (object, Some(record)));
        self.objects.insert(id, held);
    }

    /// Object stream `stream`, decoded: what the reader told of as it
    /// decoded it, and its decoded data, when its header read, and whether
    /// that's whole (`whole`, [`Container`]); and whether its objects'
    /// strings are in the clear, where the file's aren't (`clear`).
    fn container(
        &mut self,
        stream: u32,
        faults: Vec<(Place, Fault)>,
        data: Option<Vec<u8>>,
        whole: bool,
        clear: bool,
    ) {
        self.containers.extend(faults);
        if let Some(data) = data {
            self.decoded.insert(ObjectId::new(stream, 0), data);
            if whole {
                self.whole.insert(ObjectId::new(stream, 0));
            }
        }
        if clear {
            self.in_the_clear.insert(ObjectId::new(stream, 0));
        }
    }

    /// What it holds made a [`Document`], beside what the reader knows of
    /// the file, `known`: the faults in the whole read's order, each said
    /// once ([`Once`]), each object in an object stream that starts inside
    /// another's bytes said after what it told of as it read them
    /// ([`overlaps`]), where faults are looked for; the strings the reader
    /// didn't decrypt itself decrypted by `decoder`, when there's one; and
    /// the catalog's metadata read from `file`.
    fn document<'f, F: Bytes<'f>>(
        self,
        file: F,
        decoder: Option<&dyn Decode>,
        known: Known,
    ) -> Result<Document, F::Error> {
        let Assembly {
            mut objects,
            read,
            containers,
            members,
            decrypted,
            decoded,
            whole,
            in_the_clear,
        } = self;
        // The whole read's faults, told in its order, each once: which are
        // said is settled over borrows of every read's, in that order, then
        // they're moved.
        let (opened, read_said, members_said) = {
            let mut once = Once::default();
            for (id, faults) in read.iter().chain(&members) {
                once.own(*id, faults);
            }
            let opened = once.each(None, &known.opened);
            let read: Vec<_> = (read.iter())
                .map(|(id, f)| once.each(Some(*id), f))
                .collect();
            let members: Vec<_> = (members.iter())
                .map(|(id, f)| once.each(Some(*id), f))
                .collect();
            (opened, read, members)
        };
        let mut cx = Cx {
            faults: said_of(known.opened, opened).collect(),
            ..Cx::new(known.wants)
        };
        for ((_, faults), said) in read.into_iter().zip(read_said) {
            cx.faults.extend(said_of(faults, said));
        }
        cx.faults.extend(containers);
        for ((_, faults), said) in members.into_iter().zip(members_said) {
            cx.faults.extend(said_of(faults, said));
        }
        let records = objects.values().filter_map(|o| o.as_ref().ok()?.1.as_ref());
        overlaps(records, &mut cx);
        cx.faults.extend(decrypted);
        if !known.natively {
            decrypt(decoder, known.encrypted, &mut objects, &mut cx);
        }
        let get = |id| Ok(objects.get(&id).and_then(|o| Some(&o.as_ref().ok()?.0)));
        let trailer = known.trailer;
        let metadata = metadata(file, &trailer, &get, !known.plain_metadata, known.rules)?;
        let metadata = metadata.map(Cow::into_owned);
        let metadata_of = match metadata {
            Some(_) => crypt::metadata_stream(trailer.dict(), &get, known.rules)?,
            None => None,
        };
        let mut document = Document::read(objects, trailer, known.listed);
        document.header = known.version;
        document.faults = cx.faults;
        document.decoded = decoded;
        document.whole = whole;
        document.update = known.update;
        document.size = Some(file.len());
        document.metadata = metadata;
        document.metadata_of = metadata_of;
        document.encryption = known.encryption;
        document.facts = known.facts;
        document.revisions = known.revisions;
        document.in_the_clear = in_the_clear;
        document.rules = known.rules;
        Ok(document)
    }
}

/// A fault told `sink` on each object read from an object stream, of those
/// `records` places, that starts inside the bytes of one read before it
/// from the stream's decoded data, where the stream's header gives it a
/// place another's value runs over (ISO 32000-2, 7.5.7): at its own bytes,
/// naming the one it's inside, the one reaching furthest of those starting
/// before it, or at the same byte at a lower index ([`Fault::Inside`]). By
/// stream, then where each starts. Both are objects the cross-reference
/// sections list and the reader read: one no entry lists isn't read, so
/// isn't said. Nothing is sorted where the sink wants no faults, as it's
/// done only to say them.
fn overlaps<'r>(records: impl Iterator<Item = &'r Record>, sink: &mut impl Sink<Fault>) {
    if !sink.wants() {
        return;
    }
    let mut members: Vec<(u32, usize, u32, &Record)> = records
        .filter_map(|record| match record.origin {
            Origin::Stream { stream, index } => Some((stream, record.at.start(), index, record)),
            _ => None,
        })
        .collect();
    members.sort_unstable_by_key(|&(stream, start, index, _)| (stream, start, index));
    // The one reaching furthest so far, in the stream gone through.
    let mut furthest: Option<(u32, &Record)> = None;
    for (stream, start, _, record) in members {
        if let Some((_, outer)) =
            furthest.filter(|&(s, outer)| s == stream && start < outer.at.end())
        {
            let fault = Fault::Inside {
                start,
                stream,
                id: outer.id,
                from: outer.at.start(),
                to: outer.at.end(),
            };
            sink.fault(Place::new(Some(record.id), Some(record.at)), fault);
        }
        if furthest.is_none_or(|(s, outer)| s != stream || record.at.end() > outer.at.end()) {
            furthest = Some((stream, record));
        }
    }
}

/// Which of the faults a reading's reads told it says, so that each is
/// said once. A read on the way to another object reads that object as
/// its own read does, telling the same faults: the open reads the
/// encryption dictionary and what its entries refer to, a cross-reference
/// stream for its rows (which a section that lists itself lists as an
/// object), and, where the sections don't read, the cross-reference
/// streams the scan finds from the file's end; and a stream's read reads
/// its indirect `/Length`. So a fault one read told on an object not
/// its own is said where that object's own read says it, in its place in
/// the whole read's order, and isn't said again where the other read told
/// it. Where its own read hasn't told one equal to it (the reading hasn't
/// read the object, or no entry lists it), it's said the first time it's
/// told. Nothing told is lost: what's left out is equal to one that's said,
/// its place and its words.
///
/// Each is looked up by its object and where it was written, so that an
/// object of many faults read on the way costs no more than reading it
/// twice: a fault's place, written once, is shared by few others.
#[derive(Default)]
struct Once<'r> {
    /// What each object's own read told of, by its id.
    own: BTreeMap<ObjectId, &'r [(Place, Fault)]>,
    /// What each object's own read told of on it, by where it was written:
    /// made of `own` the first time another read tells of the object.
    own_at: BTreeMap<ObjectId, Told<'r>>,
    /// What reads not each object's own told of on it, as it's said, by
    /// where it was written.
    said: BTreeMap<ObjectId, Told<'r>>,
}

/// Faults told on one object, by where each was written.
type Told<'r> = BTreeMap<Option<Span>, Vec<&'r Fault>>;

impl<'r> Once<'r> {
    /// Object `id`'s own read told of `faults`.
    fn own(&mut self, id: ObjectId, faults: &'r [(Place, Fault)]) {
        if !faults.is_empty() {
            self.own.insert(id, faults);
        }
    }

    /// Whether `told`, which the read of object `by` told (none: the
    /// open), is said.
    fn says(&mut self, by: Option<ObjectId>, told: &'r (Place, Fault)) -> bool {
        let (place, fault) = told;
        let Some(on) = place.object.filter(|&on| Some(on) != by) else {
            return true;
        };
        let own = self.own.get(&on).copied().unwrap_or_default();
        let own = self.own_at.entry(on).or_insert_with(|| {
            let mut at = Told::new();
            for (place, fault) in own.iter().filter(|(place, _)| place.object == Some(on)) {
                at.entry(place.at()).or_default().push(fault);
            }
            at
        });
        if own.get(&place.at()).is_some_and(|own| own.contains(&fault)) {
            return false;
        }
        let said = self
            .said
            .entry(on)
            .or_default()
            .entry(place.at())
            .or_default();
        if said.contains(&fault) {
            return false;
        }
        said.push(fault);
        true
    }

    /// Whether each of `faults`, which the read of object `by` told (none:
    /// the open), is said, in turn.
    fn each(&mut self, by: Option<ObjectId>, faults: &'r [(Place, Fault)]) -> Vec<bool> {
        faults.iter().map(|told| self.says(by, told)).collect()
    }
}

/// `faults` that are said, as `said` has it of each in turn ([`Once`]).
fn said_of(faults: Vec<(Place, Fault)>, said: Vec<bool>) -> impl Iterator<Item = (Place, Fault)> {
    (faults.into_iter().zip(said)).filter_map(|(told, said)| said.then_some(told))
}

/// The data of the catalog's metadata stream (ISO 32000-2, 14.3.2), as
/// written in `file`, when it's in plain view: unfiltered, and not
/// `encrypted`. `get` gives the object a reference refers to.
fn metadata<'f, 'o, F: Bytes<'f>>(
    file: F,
    trailer: &'o Trailer,
    get: Get<'_, 'o, F::Error>,
    encrypted: bool,
    rules: Rules,
) -> Result<Option<Cow<'f, [u8]>>, F::Error> {
    let dict = |o| -> Result<_, F::Error> {
        Ok(
            match follow(get, o, rules)?.map(|reached| reached.object.value()) {
                Some(Value::Dict(d)) => Some(d),
                _ => None,
            },
        )
    };
    let trailer = trailer.dict();
    if encrypted {
        return Ok(None);
    }
    let Some(catalog) = trailer.get(b"Root").map(dict).transpose()?.flatten() else {
        return Ok(None);
    };
    let Some(metadata) = catalog.get(b"Metadata") else {
        return Ok(None);
    };
    let Some(Value::Stream(stream)) = follow(get, metadata, rules)?.map(|r| r.object.value())
    else {
        return Ok(None);
    };
    let at = (stream.data.at()).filter(|at| at.stream().is_none() && !stream.dict.has(b"Filter"));
    match at {
        Some(at) => file.get(at.range()),
        None => Ok(None),
    }
}

/// What a reading knows once it's open, which each read of it shares. Its
/// functions take the file's bytes, and all but the open's take `&self`,
/// so that a reading can be read on any thread: each object it reads is
/// kept in its slot, with its faults, and each object stream it decodes
/// under its own lock.
struct Reader {
    /// Which reading it is, which each record it makes holds.
    id: SourceId,
    /// The bounds it reads under.
    bounds: Bounds,
    /// Its own caps ([`Caps`]).
    caps: Caps,
    /// The backend its Flate streams inflate on.
    flate: Backend,
    /// Whether it decodes streams itself, as it does but in the tests that
    /// make it ask the decoder.
    native: bool,
    /// How many cross-reference entries it reads ([`listable`]).
    listable: usize,
    /// The version in the header.
    version: Option<Version>,
    /// The trailer.
    trailer: Trailer,
    /// Whether it looks for faults and keeps them ([`Options::faults`]).
    wants: bool,
    /// What it told of as it opened the file, in order.
    opened: Vec<(Place, Fault)>,
    /// The newest section, when it updates one written before it.
    update: Option<Update>,
    /// What the header and sections say of the file.
    facts: Facts,
    /// The file's revisions, the first first, once its sections are read.
    revisions: Vec<Revision>,
    /// The section it was opened as of ([`Options::section`]), when it
    /// was: a writer's update after it would go after that section, not
    /// the file's last.
    as_of: Option<usize>,
    /// Whether it reads a file's first bytes, as an earlier revision of it
    /// was written ([`Reading::prefix`]): a writer under its encryption
    /// can't tell from it what the later revisions used.
    part: bool,
    /// Whether its entries were found by scanning the file.
    scanned: bool,
    /// The rules it reads the file by ([`Options::rules`]): its objects'
    /// tokens, its streams' filters, and where its sections or objects
    /// aren't where it says.
    rules: Rules,
    /// Where each section read away from where it's said was said to be
    /// and where it was read ([`Fault::Moved`]), by the first.
    found: Box<[(usize, usize)]>,
    /// How each object whose entry the reading read away from where its
    /// section puts it was found, by number: at a shift
    /// ([`Origin::Shifted`]), by a row renumbered ([`Origin::Renumbered`]),
    /// or by a scan ([`Origin::Recovered`]).
    shifts: Box<[(u32, Origin)]>,
    /// The object streams a scan found, by number, whose members it lists
    /// ([`Reader::members`]).
    object_streams: Box<[u32]>,
    /// Under [`Rules::Iso`], the literal strings a scan of the
    /// file read whose lines inside them start with an `n g obj` of a
    /// number it found nowhere else, each with those objects that stand
    /// ([`Fault::InString`]): a member of an object stream found as
    /// written stands over one ([`Reader::members`]).
    late: Box<[Late]>,
    /// Where a scan of the file ended the data of an object's stream at its
    /// `endobj`, an `endstream` coming after it or none ([`Fault::StreamEnd`]),
    /// by where the object's `n` starts, with where the scan started the
    /// data and where that `endobj` is: each such object the scan found,
    /// where the reading is the scan's, or where a reading by its sections
    /// scanned the file for an entry at neither place ([`Reader::shifted`]),
    /// wherever the entries are read. The object's own read reads its data
    /// to there where no `/Length` checks, as the scan read it, unless an
    /// `endstream` comes before where the scan started it
    /// ([`Reader::indirect`]). Set before the open reads an object, so that
    /// every read of one reads it so.
    ended: Box<[(usize, usize, usize)]>,
    /// Under [`Rules::Pdfium`], why its sections are to be read and the
    /// file scanned after, as PDFium scans a file whose trailer gives no
    /// page ([`Reader::open_as`]).
    force: Option<Unwritten>,
    /// Whether an encrypted file is opened by no password, not the empty
    /// one either: a reading opened again for another's key.
    untried: bool,
    /// Under [`Rules::Pdfium`], what the sections had given where the
    /// file is scanned after them, between their read and the scan's.
    loaded: Option<Box<Loaded>>,
    /// Under [`Rules::Pdfium`], what its scan found, which the object
    /// streams' members are listed by, again where a password opens the
    /// file later.
    rebuild: Option<Box<Rebuild>>,
    /// The newest entry for each object number, with its generation, by
    /// number: as the sections give them, once they're read.
    entries: Box<[(u32, (u16, XrefEntry))]>,
    /// Where each object in use and each cross-reference section the
    /// sections list starts, in order, once they're read: for a file read
    /// by position, where each object can end ([`Reader::bound`]).
    offsets: Box<[usize]>,
    /// The security handler of an encrypted file it opened.
    handler: Option<Handler>,
    /// The encryption dictionary as the file stores it, where, and the
    /// first `/ID` element its handler opens by, when it's a dictionary.
    stored: Option<Box<Stored>>,
    /// Whether the file is encrypted, and if it is, whether it opened.
    encryption: Encryption,
    /// What an encrypted file leaves in the clear, which its strings and
    /// streams' data are decrypted by: its encryption dictionaries, by
    /// number, among it; kept, as a stream among them isn't handed out
    /// ([`Reading::data`]).
    list: List,
    /// How many bytes the streams it decodes may still decode to. Each
    /// decode is limited by what's left when it starts, and what it decoded
    /// is taken after: two decodes that start on one remainder can pass it
    /// together by what they decode at once, but it never wraps.
    budget: AtomicUsize,
    /// Whether a stream it decoded began with less of the budget left than
    /// the stream's own limits allow: then which streams the budget cuts
    /// depends on the order they're decoded in.
    reached: AtomicBool,
    /// What reading each entry's object gave, once it's read: a slot for
    /// each of `entries`, in their order.
    slots: Box<[OnceLock<Box<Read>>]>,
    /// The object streams the entries put objects in, by number, each once
    /// it's decoded.
    containers: BTreeMap<u32, OnceLock<Box<Container>>>,
    /// What an encrypted file's handler opens from, while no password has
    /// opened it ([`Reading::unlock`]).
    lock: Option<Box<Lock>>,
}

/// An encrypted file's encryption dictionary as the file stores it, its
/// strings as written, where it is, and the first `/ID` element its
/// handler opens by: what a writer writes the file encrypted as it was
/// by ([`Reading::stored`]); and the dictionary's values, which a reading
/// of an earlier revision of the file is opened by its handler by where
/// they're its own ([`Reading::prefix`]).
pub(crate) struct Stored {
    /// The dictionary.
    pub(crate) dict: Dict,
    /// Its number, when it's indirect; none when it's in the trailer.
    pub(crate) at: Option<ObjectId>,
    /// The file's first `/ID` element, empty where it hasn't one.
    pub(crate) id: Vec<u8>,
    /// The dictionary's values, its handler's, which are no secret.
    pub(crate) values: pdf_crypt::Dictionary,
}

/// What a reading of an encrypted file no password opened keeps to open
/// it by another ([`Reading::unlock`]) without reading the file again: its
/// encryption dictionary's values and its first `/ID` element, which are
/// no secret, and what opening the file left.
struct Lock {
    /// The encryption dictionary's values.
    values: pdf_crypt::Dictionary,
    /// The file's first `/ID` element, empty where it hasn't one.
    id: Vec<u8>,
    /// The encryption dictionary, when it's indirect: what `/Perms`'
    /// faults are on.
    own: Option<ObjectId>,
    /// Where among what the reader told of as it opened the file `/Perms`'
    /// faults go.
    perms: usize,
    /// What was left of the budget once the file was opened, and whether a
    /// decode had reached it.
    budget: usize,
    reached: bool,
}

/// What reading an object gave, kept in its slot.
#[derive(Clone)]
struct Read {
    /// The object and where it was read from, or why it doesn't read.
    object: Result<(Object, Record), Unread>,
    /// What the reader told of as it read it, the parser's faults among
    /// them.
    faults: Vec<(Place, Fault)>,
    /// What it told of as it decrypted the object's strings, which a
    /// reading says after every object's read.
    decrypt: Vec<(Place, Fault)>,
}

/// An object stream, which objects the cross-references list are in,
/// decoded once.
struct Container {
    /// Where each of its objects starts, by its header; or why its objects
    /// don't read.
    header: Result<Vec<(u32, usize)>, Unread>,
    /// Its decoded data, which its objects are read from and placed in:
    /// none when its header doesn't read.
    data: Vec<u8>,
    /// Whether a fault cut its data off.
    cut: bool,
    /// Whether a bound the reader decodes under cut its data off
    /// ([`Bounds::stream_bytes`], [`Bounds::memory`]), so that an object of it
    /// past the cut doesn't read for that ([`Unread::ContainerCapped`]).
    capped: bool,
    /// Whether its data is the stream's whole, as a reading of the stream
    /// decodes it ([`Reading::decoded_within`]): decoded by the reader itself,
    /// decrypted cleanly where it's decrypted, and nothing cut off, by a
    /// fault, the stream's limit or the budget. Not where its header
    /// doesn't read, nor where a decoder decoded it.
    whole: bool,
    /// Whether its objects' strings are in the clear, where the file's
    /// aren't ([`Reader::bares_strings`]): none are, but where its header
    /// read.
    clear: bool,
    /// What the reader told of as it decoded it.
    faults: Vec<(Place, Fault)>,
}

/// One read's sink: the faults it told, in order, where they're wanted
/// (`wants`, [`Options::faults`]), and none told where they aren't;
/// whether it's reading a stream's indirect `/Length`, which reads no
/// other; whether a stream's `/Length` may be read from an object
/// stream (`members`), which a read as the open's doesn't
/// ([`Cx::opening`]); and whether the record of what it reads is given to
/// anyone (`records`), which only a read that gives the object alone
/// ([`Reading::object_unrecorded`]) says it isn't. A check made only to
/// say a fault is made only where it [`wants`](Sink::wants) them; what
/// the reading needs is read either way, and only the telling left out.
struct Cx {
    faults: Vec<(Place, Fault)>,
    wants: bool,
    resolving: bool,
    members: bool,
    records: bool,
}

impl Cx {
    /// A read's, which keeps what it's told where it `wants` faults.
    fn new(wants: bool) -> Cx {
        Cx {
            faults: Vec::new(),
            wants,
            resolving: false,
            members: true,
            records: true,
        }
    }

    /// [`Cx::new`]'s, for a read whose record no one is given: what it
    /// reads isn't hashed ([`Record::hash_of`]), a stream's data among
    /// its bytes, which its record alone would need.
    fn unrecorded(wants: bool) -> Cx {
        Cx {
            records: false,
            ..Cx::new(wants)
        }
    }

    /// A read's that reads as the open does, no stream's `/Length` read
    /// from an object stream, as the open reads before it has listed one:
    /// the open's own, and those that read again what it read
    /// ([`Reading::sections`], [`Reading::first_object`]), so that they
    /// read what it read, whichever comes first.
    fn opening(wants: bool) -> Cx {
        Cx {
            members: false,
            ..Cx::new(wants)
        }
    }

    /// A sink for a read whose faults are told only where what it read is
    /// kept: as this one, empty.
    fn apart(&self) -> Cx {
        Cx {
            faults: Vec::new(),
            ..*self
        }
    }

    /// Tells `fault`, on object `object` (none, the file's) at `at`, where
    /// faults are wanted.
    fn tell(&mut self, object: Option<ObjectId>, at: Option<Span>, fault: Fault) {
        self.fault(Place::new(object, at), fault);
    }

    /// Where the parser's faults go, when it reads object `object` (none, a
    /// trailer): told as the read's, and asked for only where it wants them.
    fn parsed(&mut self, object: Option<ObjectId>) -> Warned<'_> {
        Warned { cx: self, object }
    }
}

impl Sink<Fault> for Cx {
    fn fault(&mut self, at: Place, fault: Fault) {
        if self.wants {
            self.faults.push((at, fault));
        }
    }

    fn wants(&self) -> bool {
        self.wants
    }
}

/// The hash a record that `cx` makes holds of `bytes`, the object's
/// ([`Record::hash_of`]); 0 where `cx` gives its record to no one
/// ([`Cx::unrecorded`]), so that an object read alone doesn't hash bytes
/// nothing else of the read reads, a stream's data.
fn hash(cx: &Cx, bytes: Option<&[u8]>) -> u64 {
    match cx.records {
        true => Record::hash_of(bytes.unwrap_or_default()),
        false => 0,
    }
}

/// A read's sink, on object `object` (none, a trailer): where pdf-objects'
/// parser's faults go, each its kind and its words ([`Fault::Parse`]),
/// which it looks for only where the read wants them.
struct Warned<'r> {
    cx: &'r mut Cx,
    object: Option<ObjectId>,
}

impl parse::Sink<'_> for Warned<'_> {
    fn fault(&mut self, at: Span, fault: parse::Fault<'_>) {
        let fault = Fault::Parse {
            kind: ParseKind::of(&fault),
            text: fault.to_string().into_boxed_str(),
        };
        self.cx.tell(self.object, Some(at), fault);
    }

    fn wants(&self) -> bool {
        self.cx.wants
    }
}

/// A cross-reference section's entries, by number: each with its
/// generation.
type Rows = BTreeMap<u32, (u16, XrefEntry)>;

/// An indirect object read at an offset: its number, it, and where it was
/// read from; or why it doesn't read.
type Indirect = Result<(ObjectId, Object, Record), Unread>;

/// A cross-reference stream read at an offset: its number, it, and where
/// its bytes end; or why it isn't one.
type XrefStream = Result<(ObjectId, Object, usize), Unwritten>;

/// What reading an object in use gave, when an entry in use lists it.
type InUse<'r> = Option<Result<&'r Object, &'r Unread>>;

/// How a stream's data is handed out ([`Reading::data`]).
enum Crypt<'h> {
    /// As written.
    Written,
    /// Decrypted by the file's handler: by the method of the crypt filter
    /// that encrypts it, its own or an embedded file's `/EFF`, when one
    /// does, else as the file's streams are.
    Decrypted(&'h Handler, Option<Method>),
}

/// What's at the offset `startxref` or a `/Prev` gives.
enum At {
    /// A table, read but for its `/XRefStm`, and where that is; or why it
    /// doesn't read.
    Table(Result<(Box<Section>, Option<usize>), Unwritten>),
    /// An object, which may be a cross-reference stream.
    Stream,
    /// Neither.
    Neither,
}

/// A section and where it was read, where that isn't where it's said
/// ([`Reader::section_found`]).
type Placed = (Section, Option<Found>);

/// A cross-reference section, read but for its stream's rows.
struct Section {
    trailer: Trailer,
    prev: Option<usize>,
    /// A table's rows.
    table: Rows,
    /// The cross-reference stream whose rows it has, at its offset: the
    /// section's own, or a hybrid table's `/XRefStm`.
    stream: Option<(usize, ObjectId, Object)>,
    /// Whether it's a table whose trailer gives an `/XRefStm`.
    hybrid: bool,
    /// Where the `%%EOF` after the `startxref` that follows it ends, and
    /// where that line does ([`eof_after`]).
    end: Option<RevisionEnd>,
    /// Where a hybrid table's `/XRefStm` was read, where it doesn't read
    /// where it's said.
    stream_found: Option<Found>,
    /// Why a hybrid table's `/XRefStm` doesn't read, where it read nowhere.
    stream_unread: Option<Unwritten>,
    /// A table's first subsection numbered from 1 whose first row is
    /// object 0's, before the file proves it's numbered from 0
    /// ([`Reader::renumbers`]).
    misnumbered: Option<Misnumbered>,
    /// The numbers in use of a table's first subsection renumbered from 0
    /// ([`Fault::Renumbered`]), each read where its row puts it.
    renumbered: Vec<u32>,
}

/// A table's first subsection numbered from 1 whose first row is object
/// 0's (ISO 32000-2, 7.5.4): how many rows it has, and the first row of a
/// later subsection for its last number, which its own row hides as it's
/// read, and which renumbering it from 0 leaves free.
#[derive(Debug, Clone, Copy)]
struct Misnumbered {
    count: u32,
    later: Option<(u16, XrefEntry)>,
}

fn span(start: usize, end: usize) -> Span {
    Span::new(None, start, end)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

/// Where a revision ends whose last-written cross-reference section ends
/// at byte `at`, in window `w` (ISO 32000-2, 7.5.5): past the five bytes
/// `%%EOF` of the comment after the `startxref` that follows it, and past
/// a CR LF, CR or LF right after them, the same where none follows. Only
/// ASCII white-space (space, HT, LF, FF and CR, not the NUL PDF counts too:
/// ISO 32000-2, 7.2.3) comes between `startxref` and its offset, digits
/// alone, and between that and `%%EOF`: none where anything else does, a
/// comment or a NUL among it, so that every end is where a reader that
/// looks back from each `%%EOF` for `startxref` and its offset finds one.
/// The window is touched where what's looked at runs to its end.
fn eof_after(w: &Window<'_>, at: usize) -> Option<RevisionEnd> {
    let mut t = w.tokenizer(at);
    if !(w.significant(&mut t)).is_some_and(|token| token.is_keyword(b"startxref")) {
        return None;
    }
    let bytes = w.bytes;
    // The next byte not of `kind` from `i`, the window touched where they
    // run to its end.
    let past = |mut i: usize, kind: fn(&u8) -> bool| {
        while bytes.get(i).is_some_and(kind) {
            i += 1;
        }
        if i >= bytes.len() {
            w.touch();
        }
        i
    };
    let digits = past(t.offset(), u8::is_ascii_whitespace);
    let after = past(digits, u8::is_ascii_digit);
    let offset = std::str::from_utf8(&bytes[digits..after]).ok()?;
    offset.parse::<u64>().ok()?;
    let eof = past(after, u8::is_ascii_whitespace);
    let marker = bytes.get(eof..).unwrap_or_default();
    if !marker.starts_with(b"%%EOF") {
        if b"%%EOF".starts_with(marker) {
            w.touch();
        }
        return None;
    }
    let line = match &marker[5..] {
        [b'\r', b'\n', ..] => 2,
        [b'\r'] | [] => {
            w.touch();
            marker.len() - 5
        }
        [b'\r' | b'\n', ..] => 1,
        _ => 0,
    };
    let end = w.place(eof + 5);
    RevisionEnd::new(end, end + line)
}

/// How many cross-reference entries the reader reads of a file `len`
/// bytes long: as many as its bytes, or 2²⁰, whichever is more. Objects
/// can be numbered sparsely, so not their numbers but their count.
fn listable(len: usize) -> usize {
    len.max(1 << 20)
}

/// A revision's numbers, as its sections list them: in order, each once.
fn in_order(mut numbers: Vec<u32>) -> Box<[u32]> {
    numbers.sort_unstable();
    numbers.dedup();
    numbers.into_boxed_slice()
}

/// Whether `fault` stopped its filter, cutting the data off.
fn stops(fault: &pdf_filters::Fault) -> bool {
    use pdf_filters::Fault;
    matches!(
        fault,
        Fault::Byte { .. }
            | Fault::BrokenEnd { .. }
            | Fault::InGroup { .. }
            | Fault::Code { .. }
            | Fault::Header
            | Fault::Corrupt { .. }
            | Fault::Truncated
            | Fault::Limit
    )
}

/// The bytes of a row of the predictor among `filters`, 1 without one.
fn predictor_row(filters: &[Filter]) -> usize {
    let layout = |filter: &Filter| match filter {
        Filter::Lzw { predictor, .. } | Filter::Flate { predictor } => match predictor {
            Predictor::Tiff(layout) | Predictor::Png(layout) => Some(*layout),
            Predictor::None => None,
        },
        _ => None,
    };
    let bits = |l: Layout| {
        (u64::from(l.colors).saturating_mul(u64::from(l.bits_per_component)))
            .saturating_mul(u64::from(l.columns))
    };
    (filters.iter().filter_map(layout))
        .map(|l| usize::try_from(bits(l).div_ceil(8)).unwrap_or(usize::MAX))
        .max()
        .unwrap_or(1)
        .max(1)
}

/// Where `fault` is in its filter's input, when it says.
fn place(fault: &pdf_filters::Fault) -> Option<usize> {
    use pdf_filters::Fault;
    match *fault {
        Fault::Byte { at, .. }
        | Fault::BrokenEnd { at }
        | Fault::InGroup { at }
        | Fault::Overflow { at }
        | Fault::LoneByte { at }
        | Fault::Code { at }
        | Fault::TableFull { at }
        | Fault::Corrupt { at } => Some(at),
        _ => None,
    }
}

/// `filter`'s name, unabbreviated.
fn filter_name(filter: &Filter) -> &'static str {
    match filter {
        Filter::AsciiHex => "ASCIIHexDecode",
        Filter::Ascii85 => "ASCII85Decode",
        Filter::Lzw { .. } => "LZWDecode",
        Filter::Flate { .. } => "FlateDecode",
        Filter::RunLength => "RunLengthDecode",
    }
}

/// A stream's filters, as written, when it has any: its one filter's name,
/// quoted ([`quote`]), or "filters".
fn written_filters(o: &Object) -> Option<String> {
    let filter = o.as_dict()?.get(b"Filter")?;
    Some(match filter.value() {
        Value::Name(name) => format!("/{}", quote(name)),
        _ => "filters".to_string(),
    })
}

/// What `decoder` makes of `ids`; nothing without one.
fn decode(
    decoder: Option<&dyn Decode>,
    ids: &[ObjectId],
) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
    match decoder {
        Some(decoder) if !ids.is_empty() => decoder.decode(ids),
        _ => BTreeMap::new(),
    }
}

impl Reader {
    /// The file `file` is, opened: its header, its cross-reference sections
    /// along `/Prev` from `startxref`'s (or from `options.section`, as of
    /// which it's read, without looking for the file's last `%%EOF`), and
    /// where each revision they make ends, or the objects found by scanning
    /// when they don't read, its last `%%EOF`, and its encryption
    /// dictionary, its security handler opened with `options.passwords`,
    /// each in each of its encodings, which aren't kept. `decoder` decodes
    /// the cross-reference streams the reader is made not to. Under
    /// [`Rules::Pdfium`], a file opened whose trailer gives no page is
    /// opened again and scanned after its sections are read, as PDFium
    /// opens it ([`Reader::gives_pages`]).
    fn new<'f, F: Bytes<'f>>(
        file: F,
        options: &Options<'_>,
        native: bool,
        decoder: Option<&dyn Decode>,
    ) -> Result<Reader, F::Error> {
        let reader = Reader::open_as(file, options, native, decoder, None, false)?;
        match reader.scans_for_pages(file)? {
            true => {
                let why = Some(Unwritten::NoPages);
                Reader::open_as(file, options, native, decoder, why, false)
            }
            false => Ok(reader),
        }
    }

    /// [`Reader::new`]'s open, its sections read and then the file scanned
    /// under [`Rules::Pdfium`] for `force` where that's given; and, where
    /// `untried`, an encrypted file opened by no password, not the empty
    /// one either, for another reading's key ([`Reader::key`]).
    fn open_as<'f, F: Bytes<'f>>(
        file: F,
        options: &Options<'_>,
        native: bool,
        decoder: Option<&dyn Decode>,
        force: Option<Unwritten>,
        untried: bool,
    ) -> Result<Reader, F::Error> {
        phase!(DEBUG, "open", len = file.len());
        let (bounds, caps) = (options.bounds, options.caps);
        let mut reader = Reader {
            id: SourceId::next(),
            bounds,
            caps,
            flate: options.flate,
            native,
            listable: caps.entries.unwrap_or_else(|| listable(file.len())),
            version: None,
            trailer: Trailer::new(Object::new(Value::Dict(Dict::new()))),
            wants: options.faults == Faults::Kept,
            opened: Vec::new(),
            update: None,
            facts: Facts::default(),
            revisions: Vec::new(),
            as_of: options.section,
            part: false,
            scanned: false,
            rules: options.rules,
            found: Box::default(),
            shifts: Box::default(),
            object_streams: Box::default(),
            late: Box::default(),
            ended: Box::default(),
            force,
            untried,
            loaded: None,
            rebuild: None,
            entries: Box::default(),
            offsets: Box::default(),
            handler: None,
            stored: None,
            encryption: Encryption::None,
            list: List::default(),
            budget: AtomicUsize::new(bounds.memory),
            reached: AtomicBool::new(false),
            slots: Box::default(),
            containers: BTreeMap::new(),
            lock: None,
        };
        let mut cx = Cx::opening(reader.wants);
        reader.version = reader.header(file, &mut cx)?;
        let sections = match options.section {
            Some(section) => reader.sections_from(file, &mut cx, section, false, decoder)?,
            None => reader.sections(file, &mut cx, decoder)?,
        };
        let trailer = match (sections, reader.rules, options.section) {
            (Ok(trailer), ..) => trailer,
            (Err(why), Rules::Pdfium, _) => reader.rebuild_in(file, &mut cx, why)?,
            // As of a section that doesn't read, nothing: a scan would find
            // what later updates wrote, which a reading as of a section
            // doesn't hold, and no revision's end is known to bound it by.
            (Err(why), _, Some(at)) => Trailer {
                stream: None,
                object: Object::new(Value::Dict(Dict::new())),
                unwritten: Some(Unwritten::AsOf {
                    at,
                    why: Box::new(why),
                }),
            },
            (Err(why), _, None) => reader.scan(file, &mut cx, why)?,
        };
        // The file's end is read back only to say what's wrong with it.
        if options.section.is_none() && cx.wants {
            reader.end(file, &mut cx)?;
        }
        // Read by position, an object's first window reaches the next offset
        // listed, an object's or a section's.
        if file.bounded() {
            let in_use = (reader.entries.iter()).filter_map(|&(_, (_, entry))| match entry {
                XrefEntry::InUse { offset, .. } => Some(offset),
                _ => None,
            });
            let mut offsets = std::mem::take(&mut reader.offsets).into_vec();
            offsets.extend(in_use);
            offsets.sort_unstable();
            offsets.dedup();
            reader.offsets = offsets.into();
        }
        reader.encryption(file, &mut cx, &trailer, options.passwords)?;
        if let Some((0, (_, entry))) = reader.entries.first()
            && *entry != XrefEntry::Free
        {
            cx.tell(None, None, Fault::ObjectZero);
        }
        reader.facts.linearized = match reader.facts.header_offset {
            Some(at) => holds_linearization(file, at, caps.parser, reader.rules)?,
            None => false,
        };
        reader.empty_slots();
        if let Some(lock) = &mut reader.lock {
            lock.budget = reader.budget.load(Ordering::Relaxed);
            lock.reached = reader.reached.load(Ordering::Relaxed);
        }
        // A scanned file's object streams' members, once its handler is
        // open: what a password that opens it later lists again.
        if let Some(fault) = reader.members(file)? {
            cx.tell(None, None, fault);
        }
        reader.said_late(&mut cx.faults);
        reader.trailer = trailer;
        reader.opened = cx.faults;
        Ok(reader)
    }

    /// A read's sink, wanting faults where the reading does.
    fn cx(&self) -> Cx {
        Cx::new(self.wants)
    }

    /// A read's sink whose record no one is given ([`Cx::unrecorded`]).
    fn unrecorded(&self) -> Cx {
        Cx::unrecorded(self.wants)
    }

    /// An empty slot for each entry, and a lock for each object stream the
    /// entries put objects in: nothing read yet.
    fn empty_slots(&mut self) {
        self.slots = self.entries.iter().map(|_| OnceLock::new()).collect();
        self.containers = (self.entries.iter())
            .filter_map(|&(_, (_, entry))| match entry {
                XrefEntry::Compressed { stream, .. } => Some((stream, OnceLock::new())),
                _ => None,
            })
            .collect();
    }

    /// The file opened by `passwords`, as [`Handler::open`] tries them,
    /// when no password has, as [`Reader::open`] would have opened it: what
    /// it read and decoded is dropped, to be read again decrypted, and its
    /// budget is what opening the file left. Opened, or not encrypted, it's
    /// as it was. Refused, it's as it was too: by a handler the reader
    /// can't open, or by passwords none of which opens it.
    fn unlock(&mut self, passwords: &[Encoded]) -> Result<(), Refused> {
        if self.handler.is_some() || !self.list.encrypts {
            return Ok(());
        }
        let Some(lock) = &self.lock else {
            // Its /Encrypt isn't a dictionary, in the words that say so.
            let why = match &self.encryption {
                Encryption::Unsupported(why) => why.to_string(),
                _ => String::new(),
            };
            return Err(Refused::Malformed(why));
        };
        let handler = Handler::open(&lock.values, &lock.id, passwords)?;
        let lock = self.lock.take().expect("kept");
        self.encryption = self.unlocked(&lock, handler);
        Ok(())
    }

    /// The file opened by `handler`, another reading's, when no password
    /// has, as [`Reader::unlock`] opens it, and opened by the password that
    /// opened the other reading, as its encryption `encryption` says: where
    /// the encryption dictionary's values are `values` and the first `/ID`
    /// element `id`, which the handler's key is made from with the password
    /// (ISO 32000-2, 7.6.4.3), so that its key is this file's too, as when
    /// the other reading is of the same file as a later revision wrote it.
    /// The rest of how it's encrypted is its own, as the handler's: its
    /// embedded files by its own `/EFF`. Otherwise, or opened, or not
    /// encrypted, it's as it was.
    fn key(
        &mut self,
        handler: &Handler,
        values: &pdf_crypt::Dictionary,
        id: &[u8],
        encryption: &Encryption,
    ) {
        if self.handler.is_some() || !self.list.encrypts {
            return;
        }
        let ours = |lock: &mut Box<Lock>| lock.values == *values && lock.id == id;
        let Some(lock) = self.lock.take_if(ours) else {
            return;
        };
        let by = match encryption {
            Encryption::Opened { by, .. } => *by,
            _ => None,
        };
        self.encryption = self.unlocked(&lock, handler.clone()).by(by);
    }

    /// The file opened by `handler`, which opens what `lock` kept of it:
    /// what it read and decoded dropped, to be read again decrypted, its
    /// budget what opening the file left, and what's wrong with `/Perms`
    /// among what it told of opening the file; how it's encrypted.
    fn unlocked(&mut self, lock: &Lock, handler: Handler) -> Encryption {
        let mut faults = std::mem::take(&mut self.opened);
        let at = lock.perms;
        let encryption = self.settle(&lock.values, Ok(handler), &[], lock.own, &mut faults, at);
        self.opened = faults;
        self.empty_slots();
        self.budget.store(lock.budget, Ordering::Relaxed);
        self.reached.store(lock.reached, Ordering::Relaxed);
        encryption
    }

    /// Where object number `n`'s entry is among the entries.
    fn index(&self, n: u32) -> Option<usize> {
        self.entries.binary_search_by_key(&n, |&(n, _)| n).ok()
    }

    /// The newest entry for object number `n`, with its generation.
    fn entry(&self, n: u32) -> Option<&(u16, XrefEntry)> {
        self.index(n).map(|i| &self.entries[i].1)
    }

    /// The entry that lists object `id`, as `listed` finds it: none where
    /// its number's newest entry is free or of another generation, so a
    /// reference to it is to no object (ISO 32000-2, 7.3.10).
    fn listed_entry(&self, id: ObjectId) -> Option<&(u16, XrefEntry)> {
        self.listed(id).map(|i| &self.entries[i].1)
    }

    /// Where the entry that lists object `id` is among the entries: one in
    /// use of its generation, or one in an object stream, of generation 0.
    /// Object 0 is never one.
    fn listed(&self, id: ObjectId) -> Option<usize> {
        let i = self.index(id.number).filter(|_| id.number != 0)?;
        match self.entries[i].1 {
            (generation, XrefEntry::InUse { .. }) if generation == id.generation => Some(i),
            (_, XrefEntry::Compressed { .. }) if id.generation == 0 => Some(i),
            _ => None,
        }
    }

    /// Where an object read by position at `offset` can end, at the most:
    /// at the next offset the sections list, an object's or a section's, or
    /// at the file's end, `len`. None when no offsets are listed, as in a
    /// file in memory.
    fn bound(&self, offset: usize, len: usize) -> Option<usize> {
        if self.offsets.is_empty() {
            return None;
        }
        let next = self.offsets.partition_point(|&next| next <= offset);
        Some(self.offsets.get(next).map_or(len, |&next| next.min(len)))
    }

    /// What reading entry `i`'s object gave: read, and kept, the first
    /// time it's asked for. Two threads may both read it; the first read
    /// kept is the one each gets. A read the file stops isn't kept.
    fn slot<'f, F: Bytes<'f>>(&self, file: F, i: usize) -> Result<&Read, F::Error> {
        let slot = &self.slots[i];
        if let Some(read) = slot.get() {
            return Ok(read);
        }
        let read = self.read(file, i)?;
        Ok(slot.get_or_init(|| Box::new(read)))
    }

    /// Entry `i`'s object, read, and not kept: at its offset, or from its
    /// object stream's decoded data, which is.
    fn read<'f, F: Bytes<'f>>(&self, file: F, i: usize) -> Result<Read, F::Error> {
        self.read_by(file, self.cx(), i)
    }

    /// [`Reader::read`], by `cx`.
    fn read_by<'f, F: Bytes<'f>>(&self, file: F, cx: Cx, i: usize) -> Result<Read, F::Error> {
        let (n, (generation, entry)) = self.entries[i];
        Ok(match entry {
            XrefEntry::InUse { offset, .. } => {
                self.read_at(file, cx, ObjectId::new(n, generation), offset)?
            }
            XrefEntry::Compressed { stream, index } => {
                self.read_in(file, cx, ObjectId::new(n, 0), stream, index)?
            }
            XrefEntry::Free => Read {
                object: Err(Unread::Missing {
                    id: ObjectId::new(n, generation),
                }),
                faults: Vec::new(),
                decrypt: Vec::new(),
            },
        })
    }

    /// Object `id`, read at `offset` by `cx`, and in an encrypted file it
    /// opened, its strings decrypted.
    fn read_at<'f, F: Bytes<'f>>(
        &self,
        file: F,
        mut cx: Cx,
        id: ObjectId,
        offset: usize,
    ) -> Result<Read, F::Error> {
        let mut object =
            self.indirect(file, &mut cx, offset, Some(id))?
                .map(|(_, mut o, mut record)| {
                    // A cross-reference stream is never encrypted (ISO 32000-2,
                    // 7.5.8.2).
                    if self.list.strings && is_xref_stream(&o) {
                        o.mark_strings_plain();
                    }
                    if self.scanned && !self.sections_gave(id.number) {
                        record.origin = Origin::Recovered;
                    } else if let Some(origin) = self.shift(id.number) {
                        record.origin = origin;
                    }
                    (o, record)
                });
        let decrypt = match (&self.handler, &mut object) {
            (Some(handler), Ok((o, _))) if self.native => {
                decrypt_strings(handler, id, o, self.wants)
            }
            _ => Vec::new(),
        };
        Ok(Read {
            object,
            faults: cx.faults,
            decrypt,
        })
    }

    /// Object `id`, the `index`th of object stream `stream`, read by `cx`
    /// from the stream's decoded data, which is decoded the first time an
    /// object in it is read.
    fn read_in<'f, F: Bytes<'f>>(
        &self,
        file: F,
        mut cx: Cx,
        id: ObjectId,
        stream: u32,
        index: u32,
    ) -> Result<Read, F::Error> {
        let object = match self.container(file, stream)? {
            None => Err(Unread::ContainerMissing { stream }),
            Some(container) => match &container.header {
                Err(why) => Err(why.clone()),
                Ok(header) => self.in_stream(&mut cx, id, stream, header, index, container),
            },
        };
        Ok(Read {
            object,
            faults: cx.faults,
            decrypt: Vec::new(),
        })
    }

    /// Object `id`, when an entry in use lists it: what reading it gave.
    fn in_use<'f, F: Bytes<'f>>(&self, file: F, id: ObjectId) -> Result<InUse<'_>, F::Error> {
        let Some(i) = self.listed(id) else {
            return Ok(None);
        };
        Ok(match self.entries[i].1 {
            (_, XrefEntry::InUse { .. }) => {
                Some((self.slot(file, i)?.object.as_ref()).map(|(object, _)| object))
            }
            _ => None,
        })
    }

    /// Object `id`, when an entry in use lists it and it's read and kept:
    /// what reading it gave. It reads nothing, so it can't fail.
    fn kept(&self, id: ObjectId) -> InUse<'_> {
        let i = self.listed(id)?;
        match self.entries[i].1 {
            (_, XrefEntry::InUse { .. }) => {
                Some((self.slots[i].get()?.object.as_ref()).map(|(object, _)| object))
            }
            _ => None,
        }
    }

    /// Object `id`, read the first time it's asked for; or why it doesn't
    /// read.
    fn get<'f, F: Bytes<'f>>(
        &self,
        file: F,
        id: ObjectId,
    ) -> Result<Result<&Object, Unread>, F::Error> {
        let Some(i) = self.listed(id) else {
            return Ok(Err(Unread::Missing { id }));
        };
        Ok(match &self.slot(file, i)?.object {
            Ok((object, _)) => Ok(object),
            Err(why) => Err(why.clone()),
        })
    }

    /// Whether it decodes object streams itself: in a file that doesn't
    /// encrypt, or whose handler opened, or whose streams aren't encrypted;
    /// else it asks the decoder, when there's one.
    fn native_containers(&self) -> bool {
        self.native
            && (!self.list.encrypts
                || self.handler.is_some()
                || self.encryption == Encryption::Plain)
    }

    /// Object stream `stream`, which the entries put objects in, decoded
    /// the first time it's asked for. A read the file stops decodes
    /// nothing, and keeps nothing of it but the objects it read whole on
    /// the way, the stream's own and those its filters refer to, kept as
    /// any read of them keeps them.
    fn container<'f, F: Bytes<'f>>(
        &self,
        file: F,
        stream: u32,
    ) -> Result<Option<&Container>, F::Error> {
        let Some(lock) = self.containers.get(&stream) else {
            return Ok(None);
        };
        if let Some(container) = lock.get() {
            return Ok(Some(container));
        }
        // What a read can fail at is read before the lock, which a second
        // thread waits on rather than decode the stream twice: the object
        // stream itself, what its filters' values refer to, and its data.
        let object = self.in_use(file, ObjectId::new(stream, 0))?;
        let mut data = None;
        if let Some(Ok(object)) = object.filter(|_| self.native_containers())
            && let Value::Stream(s) = object.value()
        {
            let failed = Cell::new(None);
            let resolve = |id| match self.in_use(file, id) {
                Ok(object) => object?.ok(),
                Err(error) => {
                    failed.set(Some(error));
                    None
                }
            };
            let _ = filters(
                &s.dict,
                Some(&pdf_objects::resolve_fn(&resolve)),
                self.rules,
            );
            let _ = filter::crypt_filter(&s.dict, Some(&resolve));
            if let Some(error) = failed.into_inner() {
                return Err(error);
            }
            // Its data, which only an object stream's decode reads.
            let at = (s.data.at()).filter(|at| at.stream().is_none());
            if s.dict.get(b"Type").and_then(Object::as_name) == Some(b"ObjStm") {
                data = at.map(|at| file.get(at.range())).transpose()?.flatten();
            }
        }
        let data = data.unwrap_or_default();
        let memory = file.memory();
        let container =
            || Box::new(self.decode_container(memory, stream, object, &data, None, None));
        Ok(Some(lock.get_or_init(container)))
    }

    /// Object stream `stream`, its object `object` (none when no entry in
    /// use lists it) and its data, `data`: decoded from its own data when
    /// it decodes them itself, else as `given`, what the decoder made of
    /// it, and failing that, in a file in `memory` that doesn't encrypt, by
    /// `decoder` from its bytes.
    fn decode_container(
        &self,
        memory: Option<&[u8]>,
        stream: u32,
        object: InUse<'_>,
        data: &[u8],
        given: Option<Result<Vec<u8>, Undecoded>>,
        decoder: Option<&dyn Decode>,
    ) -> Container {
        phase!(TRACE, "object_stream", number = stream);
        let id = ObjectId::new(stream, 0);
        let mut cx = self.cx();
        let mut marks = Marks::default();
        let native = self.native_containers();
        let header = match object {
            Some(Ok(object)) => {
                let decoded = match native {
                    true => Some(self.object_stream(&mut cx, &mut marks, id, object, data)),
                    false => given,
                };
                let by_number = match decoded {
                    Some(Ok(data)) => match object_stream_header(object, &data) {
                        Ok(header) => Ok((header, data)),
                        Err(Unindexed::Pairs { .. })
                            if marks.capped && header_cut(object, &data) =>
                        {
                            Err(Unread::ContainerCapped { stream })
                        }
                        Err(why) => Err(Unread::ContainerHeader { stream, why }),
                    },
                    Some(Err(why)) => Err(Unread::Container { stream, why }),
                    None => Err(Unread::Undecodable { stream }),
                };
                // Asked of the decoder in a file that isn't encrypted,
                // a stream it can't decode by its number, or decodes as
                // another object's, is decoded from its bytes.
                by_number.or_else(|why| {
                    decoder
                        .filter(|_| !self.list.encrypts && !native)
                        .zip(memory.and_then(|file| self.written_stream(file, object)))
                        .and_then(|(decoder, written)| decoder.decode_written(written).ok())
                        .and_then(|data| Some((object_stream_header(object, &data).ok()?, data)))
                        .ok_or(why)
                })
            }
            Some(Err(why)) => Err(Unread::ContainerUnread {
                stream,
                why: Box::new(why.clone()),
            }),
            None => Err(Unread::ContainerMissing { stream }),
        };
        let (header, data) = match header {
            Ok((header, data)) => (Ok(header), data),
            Err(why) => (Err(why), Vec::new()),
        };
        // Whether its objects' strings are in the clear: what the file
        // holds, so the same whether it decoded the data or the decoder did.
        let clear = header.is_ok() && matches!(object, Some(Ok(o)) if self.bares_strings(o));
        let whole = header.is_ok() && native && !marks.cut && !marks.unclean;
        Container {
            header,
            data,
            cut: marks.cut,
            capped: marks.capped,
            whole,
            clear,
            faults: cx.faults,
        }
    }

    /// Whether object stream `object` leaves the strings of the objects read
    /// from it in the clear, in a file whose strings are encrypted: its
    /// data decrypted by its own crypt filter when it names one, else as
    /// the file's streams are, as [`Reader::object_stream`] decrypts it,
    /// isn't encrypted ([`List::bares`]). What its filters' values refer
    /// to is read already, as its decode reads it, or the whole read.
    fn bares_strings(&self, object: &Object) -> bool {
        let Value::Stream(stream) = object.value() else {
            return false;
        };
        if !self.list.strings {
            return false;
        }
        let resolve = |id| self.kept(id)?.ok();
        let own = filter::crypt_filter(&stream.dict, Some(&resolve));
        self.list.bares(self.handler.as_ref(), own.as_deref())
    }

    /// Every object stream the entries put objects in decoded at once, as
    /// it is when the reader asks the decoder: in plain view when it's in
    /// a file that doesn't encrypt and has no filters, else as `decoder`
    /// makes of it.
    fn decode_containers<'f, F: Bytes<'f>>(
        &self,
        file: F,
        decoder: Option<&dyn Decode>,
    ) -> Result<(), F::Error> {
        // An object stream without filters, in a file that doesn't
        // encrypt, is in plain view: its data is as written.
        let mut plain: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
        for &n in self.containers.keys().filter(|_| !self.list.encrypts) {
            let Some(Ok(object)) = self.in_use(file, ObjectId::new(n, 0))? else {
                continue;
            };
            let Value::Stream(stream) = object.value() else {
                continue;
            };
            let Some(at) = stream.data.at().filter(|at| at.stream().is_none()) else {
                continue;
            };
            let Some(data) = file.get(at.range())? else {
                continue;
            };
            if written_filters(object).is_none() {
                plain.insert(n, data.into_owned());
            }
        }
        let ids: Vec<ObjectId> = (self.containers.keys())
            .filter(|n| !plain.contains_key(n))
            .map(|&n| ObjectId::new(n, 0))
            .collect();
        let mut decoded: BTreeMap<_, _> = (decode(decoder, &ids).into_iter())
            .map(|(id, data)| (id, data.map_err(Undecoded::Other)))
            .collect();
        decoded.extend(
            plain
                .into_iter()
                .map(|(n, data)| (ObjectId::new(n, 0), Ok(data))),
        );
        let memory = file.memory();
        for (&stream, lock) in &self.containers {
            let object = self.in_use(file, ObjectId::new(stream, 0))?;
            let given = decoded.remove(&ObjectId::new(stream, 0));
            lock.get_or_init(|| {
                Box::new(self.decode_container(memory, stream, object, &[], given, decoder))
            });
        }
        Ok(())
    }

    /// Where each entry that lists an object is among the entries, in
    /// order: each in use when `member` is false, else each in an object
    /// stream. Object 0 is never one.
    fn listing(&self, member: bool) -> impl Iterator<Item = usize> + '_ {
        (0..self.entries.len()).filter(move |&i| match self.entries[i] {
            (0, _) => false,
            (_, (_, XrefEntry::InUse { .. })) => !member,
            (_, (_, XrefEntry::Compressed { .. })) => member,
            _ => false,
        })
    }

    /// Every object stream the entries put objects in, decoded and kept,
    /// by number, as the whole read decodes them: at once when the reader
    /// asks `decoder` for them.
    fn decode_all<'f, F: Bytes<'f>>(
        &self,
        file: F,
        decoder: Option<&dyn Decode>,
    ) -> Result<(), F::Error> {
        match self.native_containers() {
            true => {
                for &stream in self.containers.keys() {
                    self.container(file, stream)?;
                }
            }
            false => self.decode_containers(file, decoder)?,
        }
        Ok(())
    }

    /// Every object the entries list read, as the whole read reads them:
    /// each in use at its offset, by number; then each object stream the
    /// entries put objects in, by number, at once when the reader asks
    /// `decoder` for them; then each object in an object stream, by number.
    fn read_all<'f, F: Bytes<'f>>(
        &self,
        file: F,
        decoder: Option<&dyn Decode>,
    ) -> Result<(), F::Error> {
        for i in self.listing(false) {
            self.slot(file, i)?;
        }
        self.decode_all(file, decoder)?;
        for i in self.listing(true) {
            self.slot(file, i)?;
        }
        Ok(())
    }

    /// What it told of in the objects it has read, as a whole read says
    /// it: what it told of as it opened the file; then as it read each
    /// object in use, by number; as it decoded each object stream, by
    /// number; as it read each object in an object stream, by number; each
    /// of those that starts inside another's bytes, by stream, then where
    /// it starts ([`overlaps`]); and as it decrypted each object's strings,
    /// by number. Each once ([`Once`]). None where it looks for none.
    fn faults(&self) -> Vec<(Place, Fault)> {
        let reads = |member: bool| {
            (self.entries.iter().zip(&self.slots))
                .filter(move |&(&(n, (_, entry)), _)| {
                    n != 0 && matches!(entry, XrefEntry::Compressed { .. }) == member
                })
                .filter_map(|(&(n, (generation, entry)), slot)| {
                    let id = match entry {
                        XrefEntry::Compressed { .. } => ObjectId::new(n, 0),
                        _ => ObjectId::new(n, generation),
                    };
                    Some((id, slot.get()?))
                })
        };
        let mut cx = self.cx();
        if !cx.wants {
            return cx.faults;
        }
        let mut once = Once::default();
        for (id, read) in reads(false).chain(reads(true)) {
            once.own(id, &read.faults);
        }
        let opened = self.opened.iter().filter(|told| once.says(None, told));
        cx.faults.extend(opened.cloned());
        for (id, read) in reads(false) {
            let said = read.faults.iter().filter(|told| once.says(Some(id), told));
            cx.faults.extend(said.cloned());
        }
        for container in self.containers.values().filter_map(OnceLock::get) {
            cx.faults.extend(container.faults.iter().cloned());
        }
        for (id, read) in reads(true) {
            let said = read.faults.iter().filter(|told| once.says(Some(id), told));
            cx.faults.extend(said.cloned());
        }
        let records = reads(true).filter_map(|(_, read)| Some(&read.object.as_ref().ok()?.1));
        overlaps(records, &mut cx);
        for (_, read) in reads(false) {
            cx.faults.extend(read.decrypt.iter().cloned());
        }
        cx.faults
    }

    /// What it knows of the file beside its objects, which a document made
    /// of it holds, cloned.
    fn known(&self) -> Known {
        Known {
            opened: self.opened.clone(),
            wants: self.wants,
            trailer: self.trailer.clone(),
            version: self.version,
            update: self.update.clone(),
            encryption: self.encryption.clone(),
            facts: self.facts.clone(),
            revisions: self.revisions.clone(),
            // New ids start past every number listed, free ones too, and
            // past the cross-reference streams'.
            listed: (self.entries.last())
                .map(|&(n, _)| n)
                .max(self.facts.max_stream),
            encrypted: self.list.strings,
            natively: self.native && self.handler.is_some(),
            // Metadata that isn't encrypted is in plain view: in a file that
            // doesn't encrypt, or by `/EncryptMetadata false`, which counts
            // from version 4, whether the handler opens or not.
            plain_metadata: self.list.plain_metadata(),
            rules: self.rules,
        }
    }

    /// The file read whole, every object the entries list read as
    /// [`Reader::read_all`] reads them, with `decoder` asked for what the
    /// reader doesn't decode or decrypt itself, into a [`Document`]: each
    /// object moved out of its slot, and the faults as
    /// [`Reader::faults`] says them.
    fn whole<'f, F: Bytes<'f>>(
        self,
        file: F,
        decoder: Option<&dyn Decode>,
    ) -> Result<Whole, F::Error> {
        phase!(DEBUG, "whole", objects = self.entries.len());
        self.read_all(file, decoder)?;
        let reached = self.reached.load(Ordering::Relaxed);
        let known = self.known();
        let Reader {
            entries,
            slots,
            containers,
            handler,
            ..
        } = self;
        let mut assembly = Assembly::default();
        for (&entry, slot) in entries.iter().zip(slots.into_vec()) {
            if let Some(read) = slot.into_inner() {
                assembly.object(entry, *read);
            }
        }
        for (stream, lock) in containers {
            if let Some(container) = lock.into_inner() {
                let Container {
                    header,
                    data,
                    whole,
                    clear,
                    faults,
                    ..
                } = *container;
                let data = header.is_ok().then_some(data);
                assembly.container(stream, faults, data, whole, clear);
            }
        }
        let document = assembly.document(file, decoder, known)?;
        Ok(Whole {
            document,
            handler,
            reached,
        })
    }

    /// Every object the entries list, read as [`Reader::read_all`] reads
    /// them, into a [`Document`], the reader kept: each object it has kept
    /// cloned, and each it hasn't read without keeping it
    /// ([`Reader::read`]); each object stream decoded and kept, as a read
    /// of an object in it keeps it; and the faults as
    /// [`Reader::faults`] says them. A read the file stops keeps none of
    /// the objects it read unkept.
    fn document<'f, F: Bytes<'f>>(&self, file: F) -> Result<Document, F::Error> {
        phase!(DEBUG, "whole", objects = self.entries.len());
        let read = |i: usize| match self.slots[i].get() {
            Some(kept) => Ok(Read::clone(kept)),
            None => self.read(file, i),
        };
        let mut assembly = Assembly::default();
        for i in self.listing(false) {
            assembly.object(self.entries[i], read(i)?);
        }
        self.decode_all(file, None)?;
        for (&stream, lock) in &self.containers {
            if let Some(container) = lock.get() {
                let data = (container.header.is_ok()).then(|| container.data.clone());
                let faults = container.faults.clone();
                assembly.container(stream, faults, data, container.whole, container.clear);
            }
        }
        for i in self.listing(true) {
            assembly.object(self.entries[i], read(i)?);
        }
        assembly.document(file, None, self.known())
    }

    /// Stream `id`'s data, written at `at`, decoded by `filters`, as much
    /// as `limit`, the stream's limit and what's left of the reading's
    /// budget allow: what decoded, however far it went, and the faults on
    /// the way, each in its filter.
    fn decode_stream(
        &self,
        data: &[u8],
        filters: &[Filter],
        limit: usize,
    ) -> (Vec<u8>, Vec<(usize, pdf_filters::Fault)>) {
        let own = limit.min(self.bounds.stream_bytes);
        let left = self.budget.load(Ordering::Relaxed);
        if left < own {
            self.reached.store(true, Ordering::Relaxed);
        }
        let (decoded, faults) = match pdf_filters::decode_as(
            data,
            filters,
            own.min(left),
            self.flate,
            filter_reading(self.rules),
        ) {
            Ok(decoded) => (decoded, Vec::new()),
            Err(error) => (error.data, error.faults),
        };
        // Taken from what's left, not from what was: another decode may
        // have taken some since. Never below none, which wrapping would
        // make nearly all.
        let mut left = left;
        loop {
            let taken = left.saturating_sub(decoded.len());
            let swapped = (self.budget).compare_exchange_weak(
                left,
                taken,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            match swapped {
                Ok(_) => break,
                Err(now) => left = now,
            }
        }
        (decoded, faults)
    }

    /// A fault told on stream `id` for each of `faults` in its `filters`
    /// ([`Fault::Decode`]): at the fault's bytes, when it has a place in the
    /// data as written (`data`, in the file), else at the data.
    fn faulted(
        &self,
        cx: &mut Cx,
        id: ObjectId,
        data: Option<Span>,
        written: Option<Span>,
        filters: &[Filter],
        faults: Vec<(usize, pdf_filters::Fault)>,
    ) {
        if !cx.wants {
            return;
        }
        for (i, fault) in faults {
            let at = match (i, place(&fault), written) {
                (0, Some(at), Some(written)) => {
                    Some(span(written.start() + at, written.start() + at + 1))
                }
                _ => data,
            };
            let filter = filter_name(&filters[i]);
            let told = (Place::new(Some(id), at), Fault::Decode { filter, fault });
            // A stream two sections name, as a hybrid file's `/XRefStm`
            // can be, is decoded for each, and said once.
            if !cx.faults.contains(&told) {
                cx.faults.push(told);
            }
        }
    }

    /// Object stream `id`'s data, decoded from its own, `data`, its
    /// filters' values followed where they're references to objects in
    /// use; `marks` saying what befell it on the way ([`Marks`]).
    fn object_stream(
        &self,
        cx: &mut Cx,
        marks: &mut Marks,
        id: ObjectId,
        object: &Object,
        data: &[u8],
    ) -> Result<Vec<u8>, Undecoded> {
        let Value::Stream(stream) = object.value() else {
            return Err(Undecoded::NotAStream);
        };
        // Not decoded, and so not counted against the budget, unless it's
        // an object stream: its header says why it's not.
        if stream.dict.get(b"Type").and_then(Object::as_name) != Some(b"ObjStm") {
            return Ok(Vec::new());
        }
        // What its filters' values refer to is read and kept before its
        // decode, which reads nothing.
        let resolve = |id| self.kept(id)?.ok();
        let filters = filters(
            &stream.dict,
            Some(&pdf_objects::resolve_fn(&resolve)),
            self.rules,
        )
        .map_err(Undecoded::Filters)?;
        // In an encrypted file, decrypted first: by its own crypt filter
        // when it names one, else as the file's streams are. In one no
        // password opened whose streams aren't encrypted, its own crypt
        // filter may yet encrypt it.
        let crypt = filter::crypt_filter(&stream.dict, Some(&resolve));
        if self.handler.is_none()
            && self.list.encrypts
            && let Some(name) = crypt.as_deref().filter(|&name| name != b"Identity")
        {
            return Err(Undecoded::Encrypted {
                filter: name.to_vec(),
            });
        }
        let decrypted = (self.handler.as_ref()).map(|handler| {
            let method = crypt.map(|name| handler.named(&name));
            handler.decrypt_stream(id.into(), data, method.as_ref())
        });
        let (data, exact) = match decrypted {
            None => (data.to_vec(), true),
            Some(Ok(plain)) => (plain, false),
            Some(Err(error)) => {
                let fault = error.fault;
                if cx.wants {
                    let told = Fault::Decrypt {
                        fault: fault.clone(),
                    };
                    cx.tell(Some(id), stream.data.at(), told);
                }
                marks.unclean = true;
                match error.data {
                    Some(plain) => (plain, false),
                    None => return Err(Undecoded::Decrypt(fault)),
                }
            }
        };
        if filters.is_empty() {
            return Ok(data);
        }
        let (decoded, faults) = self.decode_stream(&data, &filters, self.bounds.stream_bytes);
        marks.capped |= (faults.iter()).any(|(_, fault)| *fault == pdf_filters::Fault::Limit);
        marks.cut |= faults.iter().any(|(_, fault)| stops(fault));
        // A fault's place is in the data as written only when it wasn't
        // decrypted first.
        let at = stream.data.at().filter(|_| exact);
        self.faulted(cx, id, stream.data.at(), at, &filters, faults);
        Ok(decoded)
    }

    /// How the data of stream `id`, whose dictionary is `dict`, is handed
    /// out ([`Reading::data`]), by the rule its object streams are decrypted
    /// by: by the stream's own `/Crypt` filter when it has one, else as the
    /// file's streams are (ISO 32000-2, 7.6.6), its filters' values
    /// followed through what's read and kept; an embedded file's
    /// (`/Type /EmbeddedFile`) without one of its own, by the crypt filter
    /// the encryption dictionary's `/EFF` names (7.6.6 and Table 20). Left
    /// as written: in a file that doesn't encrypt; a cross-reference
    /// stream's (7.5.8.2); the catalog's metadata stream's under
    /// `/EncryptMetadata false` (7.6.4.2 and 14.3.2), whether the file
    /// opens or not, but where its own crypt filter encrypts it, which then
    /// decrypts it as it does any stream's (7.6.6); and in a file no
    /// password opened whose streams aren't encrypted
    /// ([`Encryption::Plain`]), every stream's but one whose own crypt
    /// filter encrypts it, or an embedded file's without one of its own
    /// under an `/EFF` that isn't `/Identity`. Refused where it may be
    /// ciphertext the reader doesn't decrypt: in a file no password opened,
    /// every other stream's ([`Error::Locked`]); in a file whose handler it
    /// can't open, every stream's ([`Error::Unsupported`]); and one the
    /// encryption dictionary refers to, whose strings are left as written,
    /// and an embedded file's without a crypt filter of its own where
    /// `/EFF` isn't a name, which the reader neither decrypts nor leaves
    /// ([`Error::Encrypted`]).
    fn crypt<'f, F: Bytes<'f>>(
        &'f self,
        file: F,
        id: ObjectId,
        dict: &Dict,
    ) -> Result<Result<Crypt<'f>, Error>, F::Error> {
        // Its own crypt filter, its values followed through what's read
        // and kept, and the metadata stream, each read only when the list
        // asks.
        let own = || {
            let failed = Cell::new(None);
            let resolve = |id| match self.get(file, id) {
                Ok(object) => object.ok(),
                Err(error) => {
                    failed.set(Some(error));
                    None
                }
            };
            let own = filter::crypt_filter(dict, Some(&resolve));
            match failed.into_inner() {
                Some(error) => Err(error),
                None => Ok(own),
            }
        };
        let metadata = || {
            let get = |id| Ok(self.get(file, id)?.ok());
            crypt::metadata_stream(self.trailer.dict(), &get, self.rules)
        };
        let stream = self.list.stream(id, dict, own, metadata)?;
        Ok(match (stream, &self.handler) {
            (Stream::Clear, _) => Ok(Crypt::Written),
            (Stream::Dictionary, _) => Err(Error::Encrypted),
            (Stream::Unsaid, Some(_)) => Err(Error::Encrypted),
            (Stream::By(crypt), Some(handler)) => {
                let method = crypt.map(|name| handler.named(&name));
                Ok(Crypt::Decrypted(handler, method))
            }
            (stream, None) => match (stream, &self.encryption) {
                (_, Encryption::Unsupported(_)) => Err(Error::Unsupported),
                (Stream::By(crypt), Encryption::Plain) => match crypt.as_deref() {
                    Some(name) if name != b"Identity" => Err(Error::Locked),
                    _ => Ok(Crypt::Written),
                },
                _ => Err(Error::Locked),
            },
        })
    }

    /// Whether the file ends as ISO 32000-2 7.5.5 has it, its last line
    /// `%%EOF` alone; and, failing that, whether a `%%EOF` is within its last
    /// 1024 bytes, where readers look for one: what's wrong told to `cx`.
    /// Made only to say a fault, so only where faults are looked for.
    ///
    /// Read by position, its last bytes are read back from the end, as
    /// far as its last `%%EOF` and the byte before it, and its last 1024.
    fn end<'f, F: Bytes<'f>>(&mut self, file: F, cx: &mut Cx) -> Result<(), F::Error> {
        let len = file.len();
        let said = file.read_back(|w| {
            // The window's bytes are the file's from `from` to its end.
            let (bytes, from) = (w.bytes, w.base);
            let eols = bytes
                .iter()
                .rev()
                .take_while(|b| matches!(b, b'\r' | b'\n'))
                .count();
            let tail = len.saturating_sub(1024);
            // The body's last bytes, `%%EOF` and the byte before it, and the
            // file's last 1024, at the least.
            if from > 0 && (eols + 6 > bytes.len() || from > tail) {
                w.touch();
                return None;
            }
            let body = &bytes[..bytes.len() - eols];
            let alone = |at: usize| at == 0 || matches!(body[at - 1 - from], b'\r' | b'\n');
            if body.ends_with(b"%%EOF") && alone(from + body.len() - 5) {
                return None;
            }
            let body = from + body.len();
            let said = match rfind(&bytes[tail - from..], b"%%EOF").map(|i| tail + i) {
                Some(at) if at + 5 == body => (span(at, at + 5), Fault::EofNotAlone),
                Some(at) => (
                    span(at + 5, len),
                    Fault::AfterEof {
                        bytes: len - at - 5,
                    },
                ),
                None => match rfind(bytes, b"%%EOF").map(|i| from + i) {
                    Some(at) => (span(at, at + 5), Fault::EofFar { bytes: len - at }),
                    // Before the window, a %%EOF may yet be.
                    None if from > 0 => {
                        w.touch();
                        return None;
                    }
                    None => (span(len, len), Fault::NoEof),
                },
            };
            Some(said)
        })?;
        if let Some((at, fault)) = said {
            cx.tell(None, Some(at), fault);
        }
        Ok(())
    }

    /// The version `%PDF-` gives, within the first 1024 bytes; where it
    /// starts, in the facts.
    fn header<'f, F: Bytes<'f>>(
        &mut self,
        file: F,
        cx: &mut Cx,
    ) -> Result<Option<Version>, F::Error> {
        let header = file.read_from(cx, 0, 0, |w, cx| {
            // The window's bytes are the file's from its start.
            let file = w.bytes;
            let head = &file[..file.len().min(1024)];
            let Some(at) = find(head, b"%PDF-") else {
                if head.len() < 1024 {
                    w.touch();
                }
                cx.tell(None, None, Fault::NoHeader);
                return Ok(None);
            };
            if at > 0 {
                cx.tell(None, Some(span(at, at + 5)), Fault::HeaderAt { at });
            }
            let rest = &file[at + 5..];
            let end = (rest.iter()).position(|&b| is_white_space(b) || is_delimiter(b));
            let end = end.unwrap_or_else(|| {
                w.touch();
                rest.len()
            });
            let version = Version::parse(&rest[..end]);
            if version.is_none() {
                cx.tell(None, Some(span(at, at + 5 + end)), Fault::Version);
            }
            Ok(Some((at, version)))
        })?;
        let (at, version) = header.unzip();
        self.facts.header_offset = at;
        Ok(version.flatten())
    }

    /// The sections from the last `startxref` along their `/Prev` chain,
    /// their entries the newest for each number; the newest's trailer.
    /// Compressed streams' rows are decoded together, once the chain is
    /// known: each stream's dictionary, `/Prev` and all, is in plain view.
    ///
    /// Read by position, `startxref` is looked for in the file's last
    /// bytes, read back from its end until it's found.
    fn sections<'f, F: Bytes<'f>>(
        &mut self,
        file: F,
        cx: &mut Cx,
        decoder: Option<&dyn Decode>,
    ) -> Result<Result<Trailer, Unwritten>, F::Error> {
        let offset = file.read_back(|w| {
            // The window's bytes are the file's from `w.base` to its end.
            let Some(i) = rfind(w.bytes, b"startxref") else {
                w.touch();
                return Err(Unwritten::NoStartxref);
            };
            let at = w.place(i);
            let mut t = Tokenizer::at(w.bytes, i);
            if !t.next().is_some_and(|token| token.is_keyword(b"startxref")) {
                return Err(Unwritten::StartxrefInWord { at });
            }
            // Each reason built only where it's given back, as one dropped
            // unused costs its drop's call.
            let offset = t
                .next_significant()
                .filter(|token| token.kind == Kind::Integer)
                .and_then(|token| usize::try_from(token.integer().ok()?).ok());
            let Some(offset) = offset else {
                return Err(Unwritten::StartxrefNoOffset);
            };
            Ok(offset)
        })?;
        match offset {
            Ok(offset) => {
                let search = self.rules == Rules::Iso;
                self.sections_from(file, cx, self.in_bytes(offset), search, decoder)
            }
            Err(why) => Ok(Err(why)),
        }
    }

    /// Where `offset`, a position the file writes, is in its bytes: past
    /// the header's offset, as positions count from `%PDF-` (ISO 32000-2,
    /// 7.5.2), and as they are in a file without one.
    fn in_bytes(&self, offset: usize) -> usize {
        offset.saturating_add(self.facts.header_offset.unwrap_or(0))
    }

    /// The sections from the one at `offset` along their `/Prev` chain, as
    /// [`Reader::sections`] reads them from `startxref`'s; and the
    /// revisions they make, each ending where its last-written section's
    /// `%%EOF` does ([`eof_after`]). `offset` is a position in the file's
    /// bytes, taken as it is ([`Options::section`]'s among them) unless the
    /// reader is to `search` near it; each `/Prev` and `/XRefStm`, and each
    /// row, counts from the header. Under [`Rules::Iso`], a later
    /// section that doesn't read where it's said is looked for near it
    /// ([`Reader::section_found`]), and each section's entries read at a
    /// shift where the file proves one, or where a scan finds those
    /// neither there nor where they're written ([`Reader::shifted`]), each
    /// section's said once, after what's said of its rows. Under
    /// [`Rules::Pdfium`], a `/Prev` of 0 ends the chain, as PDFium reads
    /// one, and, read as of no section given, the sections are read where
    /// they're said, and where PDFium would scan the file for them
    /// ([`Stop`]), that's why they don't read, and what PDFium had read of
    /// them is kept for the scan ([`Loaded`]).
    fn sections_from<'f, F: Bytes<'f>>(
        &mut self,
        file: F,
        cx: &mut Cx,
        offset: usize,
        search: bool,
        decoder: Option<&dyn Decode>,
    ) -> Result<Result<Trailer, Unwritten>, F::Error> {
        phase!(DEBUG, "sections", at = offset);
        let mut sections: Vec<Section> = Vec::new();
        let mut offsets = Vec::new();
        // Where each section was said to be, where it was read elsewhere,
        // and every section read elsewhere, a hybrid's stream among them.
        let mut said: Vec<Option<Found>> = Vec::new();
        let mut moves: Vec<(usize, usize)> = Vec::new();
        let mut seen = HashSet::new();
        // Where each section was read, which a chain may come back to.
        let mut places = HashSet::new();
        let mut next = Some(offset);
        let mut search = search;
        // Where PDFium would scan the file rather than read it by them, and
        // why.
        let pdfium = self.rules == Rules::Pdfium && self.as_of.is_none();
        let mut stop: Option<(Unwritten, Stop)> = None;
        let header = self.facts.header_offset.unwrap_or(0);
        while let Some(offset) = next {
            if !seen.insert(offset) || places.contains(&offset) {
                cx.tell(None, None, Fault::Loop { at: offset });
                if pdfium {
                    stop = Some((Unwritten::Loop { at: offset }, Stop::Chain));
                }
                break;
            }
            if seen.len() > self.caps.sections {
                let limit = self.caps.sections;
                cx.tell(None, None, Fault::Sections { limit });
                break;
            }
            // Under Pdfium a /Prev of 0, the header's place, ends the
            // chain, as PDFium reads one: what's there isn't taken for a
            // section, nor the file scanned for want of one; that none
            // reads there is said, as under Iso.
            if self.rules == Rules::Pdfium && !sections.is_empty() && offset == header {
                let mut told = cx.apart();
                if let Err(why) = self.section_found(file, &mut told, offset, false)? {
                    cx.faults.append(&mut told.faults);
                    let why = Box::new(why);
                    cx.tell(None, None, Fault::Section { at: offset, why });
                }
                break;
            }
            let (section, found) = match self.section_found(file, cx, offset, search)? {
                Ok(section) => section,
                Err(why) if sections.is_empty() => return Ok(Err(why)),
                Err(why) => {
                    if pdfium {
                        stop = Some((why.clone(), Stop::Chain));
                    }
                    let why = Box::new(why);
                    cx.tell(None, None, Fault::Section { at: offset, why });
                    break;
                }
            };
            let place = found.map_or(offset, |found| found.found);
            if !places.insert(place) {
                cx.tell(None, None, Fault::Loop { at: place });
                if pdfium {
                    stop = Some((Unwritten::Loop { at: place }, Stop::Chain));
                }
                break;
            }
            // Every /Prev is looked for near, as startxref's is.
            search = self.rules == Rules::Iso;
            next = section.prev;
            let encrypt = section.trailer.dict().get(b"Encrypt");
            if let Some(Value::Ref(id)) = encrypt.map(Object::value) {
                self.list.dictionaries.insert(*id);
                self.list.sections.insert(*id);
            }
            moves.extend(found.map(|found| (found.at, found.found)));
            moves.extend(section.stream_found.map(|found| (found.at, found.found)));
            sections.push(section);
            offsets.push(place);
            said.push(found);
        }
        // Asked of the decoder only when the reader is made to.
        let compressed: Vec<ObjectId> = (sections.iter())
            .filter(|_| !self.native)
            .filter_map(|s| s.stream.as_ref())
            .filter(|(_, _, stream)| written_filters(stream).is_some())
            .map(|(_, id, _)| *id)
            .collect();
        let decoded = decode(decoder, &compressed);
        // What the sections say of the file, as written.
        let mut facts = Facts {
            sections: sections.len(),
            ..Facts::default()
        };
        if let (Some(section), Some(&offset)) = (sections.first(), offsets.first()) {
            let kind = match section.trailer.stream {
                Some(_) => XrefKind::Stream,
                None => XrefKind::Table,
            };
            facts.newest = Some((offset, kind));
        }
        facts.hybrid = sections.iter().any(|s| s.hybrid);
        facts.max_stream = (sections.iter())
            .filter_map(|s| s.stream.as_ref().map(|(_, id, _)| id.number))
            .max();
        // Each section's entries, its stream's rows among them, and what
        // reading those told, which is told below with the rest of what's
        // said of the section, in the sections' order.
        let mut lists: Vec<(Rows, Vec<(Place, Fault)>)> = Vec::with_capacity(sections.len());
        // The first-written section's table's own rows, which PDFium checks
        // its first object by.
        let last = sections.len().saturating_sub(1);
        let mut first_table: Option<Rows> = None;
        for (i, section) in sections.iter_mut().enumerate() {
            let mut told = cx.apart();
            let mut listed = std::mem::take(&mut section.table);
            if pdfium && i == last && section.trailer.stream.is_none() {
                first_table = Some(listed.clone());
            }
            // A first subsection numbered from 1 that starts with object
            // 0's row, read from 0 where the file proves it, where the
            // section's rows are written or at its move or the header's
            // offset taken back, which the shifts below read its entries at.
            if let Some(misnumbered) = section.misnumbered.take()
                && self.rules == Rules::Iso
            {
                let moved = said[i].as_ref().map(Found::by);
                let back = i64::try_from(header)
                    .ok()
                    .filter(|_| header > 0)
                    .map(|h| -h);
                let shifts = [Some(0), moved, back].into_iter().flatten();
                if let Some(renumbered) = self.renumbers(file, &listed, misnumbered, shifts)? {
                    section.renumbered = renumbered;
                    let count = misnumbered.count;
                    let moved: Vec<(u32, (u16, XrefEntry))> = (1..=count)
                        .filter_map(|n| listed.remove(&n).map(|entry| (n - 1, entry)))
                        .collect();
                    listed.extend(moved);
                    if let Some(later) = misnumbered.later {
                        listed.entry(count).or_insert(later);
                    }
                    let fault = Fault::Renumbered {
                        at: offsets[i],
                        count,
                    };
                    told.tell(None, None, fault);
                }
            }
            if let Some((offset, id, stream)) = &section.stream {
                let hybrid = section.trailer.stream.is_none();
                match self.rows(
                    file,
                    &mut told,
                    *offset,
                    *id,
                    stream,
                    decoded.get(id),
                    !hybrid,
                    decoder,
                )? {
                    // A section's own stream's rows are its entries.
                    Ok(rows) if listed.is_empty() => listed = rows,
                    // A hybrid file's stream lists what its table leaves free.
                    Ok(rows) => {
                        for (n, entry) in rows {
                            let free = matches!(listed.get(&n), None | Some((_, XrefEntry::Free)));
                            if free {
                                listed.insert(n, entry);
                            }
                        }
                    }
                    Err(why) if i == 0 && !hybrid => {
                        cx.faults.append(&mut told.faults);
                        return Ok(Err(why));
                    }
                    Err(why) => {
                        let (at, why) = (*offset, Box::new(why));
                        let fault = match hybrid {
                            true => Fault::XrefStm { at, why },
                            false => Fault::StreamRows { at, why },
                        };
                        told.tell(None, None, fault);
                    }
                }
            }
            lists.push((listed, told.faults));
        }
        // Where PDFium would scan the file for what it reads of its
        // sections: its first-written table's first object not where it's
        // put, or a later section's /XRefStm that doesn't read; or a scan
        // asked for; and what it had read of them by then.
        if pdfium && stop.is_none() {
            stop = self.stops(file, &sections, &lists, first_table.as_ref(), &offsets)?;
        }
        if pdfium && stop.is_none() {
            stop = self.force.take().map(|why| (why, Stop::Whole));
        }
        if let Some((_, how)) = &stop {
            let loaded = pdfium::loaded(&sections, &lists, first_table.as_ref(), *how);
            self.loaded = Some(Box::new(loaded));
        }
        // Where the file proves its entries aren't where its sections put
        // them: each section's read at one shift. Read as of a section, a
        // scan finds them only in the bytes its sections were read from, to
        // the furthest's `%%EOF` where it has one: what's past is what
        // later updates wrote.
        let within = self.as_of.map(|_| {
            (sections.iter().zip(&offsets))
                .map(|(section, &at)| section.end.map_or(at.saturating_add(1), RevisionEnd::line))
                .max()
                .unwrap_or(0)
        });
        let shifts = self.shifted(file, cx, &mut lists, &said, within)?;
        let mut moved_entries = BTreeMap::new();
        let mut entries = BTreeMap::new();
        let mut trailer = None;
        // Where each section, and each stream a section's rows are in,
        // starts.
        let streams = sections.iter().filter_map(|s| s.stream.as_ref());
        let starts: Vec<usize> = (offsets.iter().copied())
            .chain(streams.map(|&(at, _, _)| at))
            .collect();
        // Which revision each section is of, counted back from the newest,
        // 0: a section is of the one whose /Prev gives it where it's written
        // after it, as a linearized file's main section is after its first
        // page's (Annex F), the rule an update is told by below; else it's
        // of an earlier one. The first revision lists no numbers, as there's
        // none before it for them to write over; the others' are kept, as
        // read, no more of them in all than the entries the reader reads.
        let mut back = vec![0usize; offsets.len()];
        for i in 1..offsets.len() {
            back[i] = back[i - 1] + usize::from(offsets[i] < offsets[i - 1]);
        }
        let oldest = back.last().copied().unwrap_or(0);
        let mut revisions: Vec<Revision> = Vec::new();
        let mut numbers: Vec<u32> = Vec::new();
        let mut kept = 0usize;
        let mut fits = true;
        // Whether any section's entries were read elsewhere, those a newer
        // section lists anew among them.
        let mut entries_away = false;
        let each = sections
            .into_iter()
            .zip(lists)
            .zip(shifts.into_iter().zip(&said));
        for (i, ((section, (mut listed, mut told)), (shift, found))) in each.enumerate() {
            // A section's own stream, read where a recovery puts it, lists
            // itself where its row is read at the section's shift.
            if shift.is_some()
                && section.trailer.stream.is_some()
                && let Some((at, id, _)) = &section.stream
                && matches!(
                    listed.get(&id.number),
                    Some(&(g, XrefEntry::InUse { offset, .. })) if g == id.generation && offset == *at
                )
            {
                told.retain(|(_, fault)| !matches!(fault, Fault::Unlisted { id: unlisted } if unlisted == id));
            }
            cx.faults.append(&mut told);
            // What was found elsewhere, said once a section.
            let moved = shift.as_ref().map_or(0, |shift| count(shift.moved.len()));
            let scanned = shift.as_ref().map_or(0, |shift| count(shift.scanned.len()));
            let neither = shift.as_ref().map_or(0, |shift| count(shift.neither));
            match (found, &shift) {
                (Some(found), _) => {
                    let fault = Fault::Moved {
                        at: found.at,
                        found: found.found,
                        from_start: found.from_start,
                        moved,
                        scanned,
                        neither,
                    };
                    cx.tell(None, None, fault);
                }
                (None, Some(shift)) if moved > 0 || scanned > 0 => {
                    entries_away = true;
                    let back = i64::try_from(header).map(|h| -h);
                    let fault = Fault::Shifted {
                        at: offsets[i],
                        by: shift.by,
                        from_start: header > 0 && back == Ok(shift.by),
                        moved,
                        scanned,
                        neither,
                    };
                    cx.tell(None, None, fault);
                }
                _ => {}
            }
            // How each entry read elsewhere was found, by number: of a first
            // subsection renumbered from 0, each read where its row puts it,
            // at the section's shift if it's shifted.
            let mut away: BTreeMap<u32, Origin> = shift.map(Shift::origins).unwrap_or_default();
            for &n in &section.renumbered {
                let origin = away.entry(n).or_insert(Origin::Renumbered { by: 0 });
                if let Origin::Shifted { by } = *origin {
                    *origin = Origin::Renumbered { by };
                }
                entries_away = true;
            }
            // Where a revision begins, at its newest section, the one after
            // it, read before it, is done.
            let begins = i == 0 || back[i] != back[i - 1];
            if begins && let Some(last) = revisions.last_mut().filter(|_| i > 0) {
                last.numbers = Some(in_order(std::mem::take(&mut numbers)));
            }
            if back[i] != oldest && fits {
                kept = kept.saturating_add(listed.len());
                fits = kept <= self.listable;
                match fits {
                    true => numbers.extend(listed.keys().copied().filter(|&n| n != 0)),
                    false => numbers = Vec::new(),
                }
            }
            // An update is written after the section it follows: a
            // linearized file's first section, before its other, isn't one.
            if let [newest, previous, ..] = offsets[..]
                && i == 0
                && newest > previous
            {
                let objects = (listed.iter())
                    .filter(|&(&n, (_, entry))| n != 0 && *entry != XrefEntry::Free)
                    .map(|(&n, &(generation, _))| ObjectId::new(n, generation))
                    .collect();
                self.update = Some(Update { objects, previous });
            }
            let most = self.listable;
            let mut past = 0usize;
            // The newest section's entries, as many as are read, are the
            // entries so far.
            if entries.is_empty() && listed.len() <= most {
                entries = std::mem::take(&mut listed);
                moved_entries.extend(away.iter().map(|(&n, &origin)| (n, origin)));
            }
            for (n, entry) in listed {
                match entries.len() < most || entries.contains_key(&n) {
                    true => {
                        if let std::collections::btree_map::Entry::Vacant(vacant) = entries.entry(n)
                        {
                            vacant.insert(entry);
                            if let Some(&origin) = away.get(&n) {
                                moved_entries.insert(n, origin);
                            }
                        }
                    }
                    false => past += 1,
                }
            }
            if past > 0 {
                let len = file.len();
                cx.tell(None, None, Fault::Entries { past, most, len });
            }
            if i == 0 {
                trailer = Some(section.trailer.clone());
            }
            if begins {
                revisions.push(Revision::new(offsets[i], section.trailer, None));
            }
            // A revision ends where its last-written section does, the one
            // furthest into the file, read last: a linearized file's main
            // section, as its first-page section's `startxref` and `%%EOF`
            // may be left out (ISO 32000-2, F.3.4).
            if let Some(revision) = revisions.last_mut() {
                revision.end = section.end;
            }
        }
        let Some(trailer) = trailer else {
            return Ok(Err(Unwritten::NoSection));
        };
        // The first first; none where the numbers don't fit.
        revisions.reverse();
        if !fits {
            revisions.clear();
        }
        moves.sort_unstable();
        moves.dedup_by_key(|&mut (at, _)| at);
        facts.recovered = !moves.is_empty() || entries_away || !moved_entries.is_empty();
        self.revisions = revisions;
        self.entries = entries.into_iter().collect();
        self.offsets = starts.into();
        self.found = moves.into();
        self.shifts = moved_entries.into_iter().collect();
        self.facts = Facts {
            header_offset: self.facts.header_offset,
            ..facts
        };
        if let Some((why, _)) = stop {
            return Ok(Err(why));
        }
        Ok(Ok(trailer))
    }

    /// The section at `offset`, a table or a cross-reference stream, and
    /// where it was read when that isn't there: where it doesn't read at
    /// `offset`, and the reader is to `search`, at the first place near it
    /// where one reads ([`Reader::near`]). What reading at a place told is
    /// told where the section is read there, and what reading at `offset`
    /// told where none is read at all, as it would be with no search.
    fn section_found<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        offset: usize,
        search: bool,
    ) -> Result<Result<Placed, Unwritten>, F::Error> {
        let mut told = cx.apart();
        let why = match self.section(file, &mut told, offset)? {
            Ok(section) => {
                cx.faults.append(&mut told.faults);
                return Ok(Ok((section, None)));
            }
            Err(why) => why,
        };
        if search {
            for (place, from_start) in self.near(file, offset)? {
                let mut there = cx.apart();
                if let Ok(section) = self.section(file, &mut there, place)? {
                    cx.faults.append(&mut there.faults);
                    let found = Found {
                        at: offset,
                        found: place,
                        from_start,
                    };
                    return Ok(Ok((section, Some(found))));
                }
            }
        }
        cx.faults.append(&mut told.faults);
        Ok(Err(why))
    }

    /// The section at `offset`: a table, or a cross-reference stream. A
    /// hybrid table's `/XRefStm` that doesn't read where it's said is
    /// looked for near it, as a section is ([`Reader::near`]), and its move
    /// said.
    fn section<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        offset: usize,
    ) -> Result<Result<Section, Unwritten>, F::Error> {
        // What's at the offset, read in its window: a table, its trailer
        // and where its /XRefStm is, read whole.
        let at = file.read_from(cx, offset, 0, |w, cx| {
            let mut t = w.tokenizer(offset);
            Ok(match w.significant(&mut t) {
                Some(token) if token.is_keyword(b"xref") => {
                    At::Table(self.table(w, cx, &mut t).map(|(s, at)| (Box::new(s), at)))
                }
                Some(token) if token.kind == Kind::Integer => At::Stream,
                _ => At::Neither,
            })
        })?;
        match at {
            At::Table(Ok((mut section, xref_stm))) => {
                if let Some(at) = xref_stm {
                    // Under Pdfium a /XRefStm of 0, the header's place, is
                    // none, as PDFium reads one: what's there isn't taken
                    // for its stream, nor the file scanned for want of it;
                    // that none reads there is said, as under Verified.
                    let none =
                        self.rules == Rules::Pdfium && at == self.facts.header_offset.unwrap_or(0);
                    let mut told = cx.apart();
                    section.stream = match self.xref_stream(file, &mut told, at)? {
                        Ok(_) if none => None,
                        Ok((id, object, _)) => {
                            cx.faults.append(&mut told.faults);
                            Some((at, id, object))
                        }
                        Err(why) => {
                            let mut found = None;
                            for (place, from_start) in self.near(file, at)? {
                                let mut there = cx.apart();
                                if let Ok((id, object, _)) =
                                    self.xref_stream(file, &mut there, place)?
                                {
                                    cx.faults.append(&mut there.faults);
                                    let moved = Found {
                                        at,
                                        found: place,
                                        from_start,
                                    };
                                    let fault = Fault::Moved {
                                        at,
                                        found: place,
                                        from_start,
                                        moved: 0,
                                        scanned: 0,
                                        neither: 0,
                                    };
                                    cx.tell(None, None, fault);
                                    section.stream_found = Some(moved);
                                    found = Some((place, id, object));
                                    break;
                                }
                            }
                            if found.is_none() {
                                cx.faults.append(&mut told.faults);
                                if !none {
                                    section.stream_unread = Some(why.clone());
                                }
                                let why = Box::new(why);
                                cx.tell(None, None, Fault::XrefStm { at, why });
                            }
                            found
                        }
                    };
                }
                Ok(Ok(*section))
            }
            At::Table(Err(why)) => Ok(Err(why)),
            At::Stream => {
                let (id, object, after) = match self.xref_stream(file, cx, offset)? {
                    Ok(stream) => stream,
                    Err(why) => return Ok(Err(why)),
                };
                let prev = object
                    .as_dict()
                    .and_then(|d| d.get(b"Prev"))
                    .and_then(offset_of)
                    .map(|prev| self.in_bytes(prev));
                let end = file.read_from(cx, after, 0, |w, _| Ok(eof_after(w, after)))?;
                Ok(Ok(Section {
                    trailer: Trailer {
                        stream: Some(id),
                        object: object.clone(),
                        unwritten: None,
                    },
                    prev,
                    table: BTreeMap::new(),
                    stream: Some((offset, id, object)),
                    hybrid: false,
                    end,
                    stream_found: None,
                    stream_unread: None,
                    misnumbered: None,
                    renumbered: Vec::new(),
                }))
            }
            At::Neither => Ok(Err(Unwritten::Neither { at: offset })),
        }
    }

    /// A table's subsections, after `xref`, and its trailer, in window
    /// `w`; and where a hybrid file's `/XRefStm` is, which isn't read yet.
    fn table<'w>(
        &self,
        w: &Window<'w>,
        cx: &mut Cx,
        t: &mut Tokenizer<'w>,
    ) -> Result<(Section, Option<usize>), Unwritten> {
        let integer = |t: &mut Tokenizer<'w>| {
            (w.significant(t))
                .filter(|token| token.kind == Kind::Integer)
                .and_then(|token| token.integer().ok())
        };
        let mut entries = BTreeMap::new();
        // The rows not as ISO 32000-2 7.5.4 writes them, and the first:
        // looked at only to say so.
        let (mut rows, mut misshapen) = (0, 0);
        let mut first: Option<(u32, Span, RowShape)> = None;
        // A first subsection numbered from 1 whose first row is object 0's.
        let mut subsections = 0usize;
        let mut misnumbered: Option<Misnumbered> = None;
        loop {
            let at = w.place(t.offset());
            match w.significant(&mut t.clone()) {
                Some(token) if token.is_keyword(b"trailer") => {
                    w.significant(t);
                    break;
                }
                Some(token) if token.kind == Kind::Integer => {
                    let start = integer(t).and_then(|n| u32::try_from(n).ok());
                    let count = integer(t).and_then(|n| u32::try_from(n).ok());
                    let (Some(start), Some(count)) = (start, count) else {
                        return Err(Unwritten::Subsection { at });
                    };
                    let from_one = subsections == 0 && start == 1;
                    subsections += 1;
                    for i in 0..count {
                        let row = w
                            .significant(&mut t.clone())
                            .map_or(t.offset(), |t| t.start);
                        let row = w.place(row);
                        let Some(n) = start.checked_add(i) else {
                            return Err(Unwritten::RowNumber { at: row });
                        };
                        rows += 1;
                        if cx.wants
                            && let Err(why) = w.row_shape(row)
                        {
                            misshapen += 1;
                            let end = (row + 20).min(w.place(w.bytes.len()));
                            first.get_or_insert((n, span(row, end), why));
                        }
                        let offset = integer(t);
                        let generation = integer(t);
                        let kind = w.significant(t);
                        let (Some(offset), Some(generation), Some(kind @ (b"n" | b"f"))) =
                            (offset, generation, kind.as_ref().map(|k| k.bytes))
                        else {
                            return Err(Unwritten::Row { at: row });
                        };
                        if from_one && i == 0 && kind == b"f" && (offset, generation) == (0, 65535)
                        {
                            misnumbered = Some(Misnumbered { count, later: None });
                        }
                        let entry = match (usize::try_from(offset), u16::try_from(generation)) {
                            (Ok(offset), Ok(generation)) if kind == b"n" => {
                                let offset = self.in_bytes(offset);
                                (generation, XrefEntry::InUse { offset, generation })
                            }
                            (_, Ok(generation)) if kind == b"f" => (generation, XrefEntry::Free),
                            // A row in its place, but a number out of range:
                            // the rest of the table still reads.
                            _ => {
                                let at = Some(span(row, w.place(t.offset())));
                                cx.tell(None, at, Fault::FreeRow { number: n });
                                (u16::MAX, XrefEntry::Free)
                            }
                        };
                        if let Some(m) = &mut misnumbered
                            && subsections > 1
                            && n == m.count
                        {
                            m.later.get_or_insert(entry);
                        }
                        entries.entry(n).or_insert(entry);
                    }
                }
                _ => return Err(Unwritten::NoTrailer { at }),
            }
        }
        if let Some((number, at, why)) = first {
            let fault = Fault::Rows {
                misshapen,
                rows,
                number,
                why,
            };
            cx.tell(None, Some(at), fault);
        }
        let mut parser = w
            .parser(w.place(t.offset()), self.rules)
            .limits(self.caps.parser);
        let trailer = parser.value(&mut cx.parsed(None));
        let trailer = w.parsed(trailer).map_err(Unwritten::Trailer)?;
        let Some(dict) = trailer.as_dict() else {
            return Err(Unwritten::TrailerNotADictionary);
        };
        let at = |key: &[u8]| dict.get(key).and_then(offset_of).map(|o| self.in_bytes(o));
        let (prev, xref_stm) = (at(b"Prev"), at(b"XRefStm"));
        let section = Section {
            trailer: Trailer {
                stream: None,
                object: trailer,
                unwritten: None,
            },
            prev,
            table: entries,
            stream: None,
            hybrid: xref_stm.is_some(),
            end: eof_after(w, parser.offset()),
            stream_found: None,
            stream_unread: None,
            misnumbered,
            renumbered: Vec::new(),
        };
        Ok((section, xref_stm))
    }

    /// The cross-reference stream at `offset`: a stream, `/Type /XRef`; and
    /// where its bytes end, past its `endobj`.
    fn xref_stream<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        offset: usize,
    ) -> Result<XrefStream, F::Error> {
        let (id, object, record) = match self.indirect(file, cx, offset, None)? {
            Ok(read) => read,
            Err(why) => return Ok(Err(Unwritten::Unread(why))),
        };
        let Value::Stream(stream) = object.value() else {
            return Ok(Err(Unwritten::NotAStream { id, at: offset }));
        };
        if stream.dict.get(b"Type").and_then(Object::as_name) != Some(b"XRef") {
            return Ok(Err(Unwritten::NotXref { id, at: offset }));
        }
        Ok(Ok((id, object, record.at.end())))
    }

    /// The rows of cross-reference stream `id`, written at `offset`, read
    /// by its `/W` and `/Index` (ISO 32000-2, 7.5.8): from its data, decoded
    /// from its own (or, when the reader is made to ask the decoder, as
    /// `decoded` has it). A section's `own` stream lists itself; a hybrid
    /// table's `/XRefStm` is listed by the table.
    #[allow(clippy::too_many_arguments)]
    fn rows<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        offset: usize,
        id: ObjectId,
        object: &Object,
        decoded: Option<&Result<Vec<u8>, String>>,
        own: bool,
        decoder: Option<&dyn Decode>,
    ) -> Result<Result<Rows, Unwritten>, F::Error> {
        let at = match object.value() {
            Value::Stream(stream) => stream.data.at(),
            _ => None,
        };
        let written = at.map(|at| file.get(at.range())).transpose()?;
        let written = written.flatten().unwrap_or_default();
        let rows = self.rows_of(
            file, cx, offset, id, object, &written, decoded, own, decoder,
        );
        Ok(rows)
    }

    /// [`Reader::rows`], given the stream's data as `written`.
    #[allow(clippy::too_many_arguments)]
    fn rows_of<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        offset: usize,
        id: ObjectId,
        object: &Object,
        written: &[u8],
        decoded: Option<&Result<Vec<u8>, String>>,
        own: bool,
        decoder: Option<&dyn Decode>,
    ) -> Result<Rows, Unwritten> {
        let Value::Stream(stream) = object.value() else {
            return Err(Unwritten::Streamless { id });
        };
        let dict = &stream.dict;
        let widths: Option<Vec<usize>> = match dict.get(b"W").map(|w| w.value()) {
            Some(Value::Array(w)) if w.len() == 3 => (w.iter())
                .map(|n| {
                    n.as_integer()
                        .and_then(|n| usize::try_from(n).ok())
                        .filter(|&n| n <= 8)
                })
                .collect(),
            _ => None,
        };
        // Each reason built only where it's given back, as one dropped
        // unused costs its drop's call, at each row below among them.
        let Some(widths) = widths else {
            return Err(Unwritten::Widths);
        };
        let size = dict.get(b"Size").and_then(Object::as_integer);
        let index: Vec<(u32, u32)> = match dict.get(b"Index").map(|i| i.value()) {
            Some(Value::Array(index)) => {
                let pairs = (index.chunks(2))
                    .map(|pair| match pair {
                        [start, count] => Some((
                            u32::try_from(start.as_integer()?).ok()?,
                            u32::try_from(count.as_integer()?).ok()?,
                        )),
                        _ => None,
                    })
                    .collect::<Option<_>>();
                let Some(pairs) = pairs else {
                    return Err(Unwritten::Index);
                };
                pairs
            }
            _ => {
                let Some(size) = size.and_then(|s| u32::try_from(s).ok()) else {
                    return Err(Unwritten::NoSize);
                };
                vec![(0, size)]
            }
        };
        let row = widths.iter().sum::<usize>();
        let rows_size = (index.iter())
            .try_fold(0usize, |size, &(_, count)| {
                size.checked_add(usize::try_from(count).ok()?)
            })
            .and_then(|count| count.checked_mul(row));
        let again;
        let data: &[u8] = match self.native {
            // From its own data, in any file: a cross-reference stream is
            // never encrypted, and its dictionary's values are direct (ISO
            // 32000-2, 7.5.8.2). What runs past its rows, which aren't
            // read, isn't decoded.
            true => {
                let filters = filters(dict, None, self.rules).map_err(Unwritten::Filters)?;
                match filters.is_empty() {
                    true => written,
                    false => {
                        // A predictor's rows are read whole: its rows, and
                        // one of the predictor's past them.
                        let limit = rows_size.map_or(self.bounds.stream_bytes, |size| {
                            size.saturating_add(predictor_row(&filters))
                        });
                        let (decoded, mut faults) = self.decode_stream(written, &filters, limit);
                        // Data that runs past its rows is cut off there,
                        // as data that's not filtered is read only so far:
                        // with its rows whole, the limit cut only what's
                        // past them, and a predictor row past them isn't
                        // read.
                        if let Some(size) = rows_size.filter(|&size| decoded.len() >= size) {
                            let row = predictor_row(&filters);
                            faults.retain(|(_, fault)| match *fault {
                                pdf_filters::Fault::Limit => false,
                                pdf_filters::Fault::RowTag { row: i, .. } => {
                                    i.saturating_mul(row) < size
                                }
                                pdf_filters::Fault::PartialRow { .. } => {
                                    decoded.len().saturating_sub(row) < size
                                }
                                _ => true,
                            });
                        }
                        self.faulted(cx, id, stream.data.at(), stream.data.at(), &filters, faults);
                        again = decoded;
                        &again
                    }
                }
            }
            false => {
                let decoded = match (written_filters(object), decoded) {
                    (None, _) => Ok(written),
                    (Some(_), Some(Ok(data))) => Ok(&data[..]),
                    (Some(filter), Some(Err(why))) => Err(Unwritten::Decoder {
                        filter,
                        why: why.clone(),
                    }),
                    (Some(filter), None) => Err(Unwritten::Compressed { filter }),
                };
                // A decoder finds a stream by its number, which a later
                // update can give another object; then the data it gives
                // isn't the size this stream's rows are, and it's decoded
                // from its bytes instead.
                let decoded = decoded.and_then(|data| match written_filters(object) {
                    Some(_) if rows_size != Some(data.len()) => Err(Unwritten::Decoded {
                        len: data.len(),
                        size: rows_size,
                        id,
                    }),
                    _ => Ok(data),
                });
                match decoded {
                    Ok(data) => data,
                    Err(why) => {
                        let file = file.memory();
                        again = decoder
                            .zip(file.and_then(|file| self.written(file, dict, written)))
                            .and_then(|(decoder, stream)| decoder.decode_written(stream).ok())
                            // Its own data, which may run on past its
                            // rows, as data that's not compressed may.
                            .filter(|data| rows_size.is_some_and(|size| data.len() >= size))
                            .ok_or(why)?;
                        &again
                    }
                }
            }
        };
        let field = |bytes: &[u8]| bytes.iter().fold(0u64, |n, &b| (n << 8) | u64::from(b));
        let mut rows = data.chunks_exact(row.max(1));
        let mut entries = BTreeMap::new();
        // No more entries than [`listable`] allows, so that a small stream
        // can't list hundreds of millions.
        let most = self.listable;
        let mut left = u32::try_from(most).unwrap_or(u32::MAX);
        let mut past = 0usize;
        for (start, count) in index {
            let fit = count.min(left);
            left -= fit;
            let skip = usize::try_from(count - fit).unwrap_or(usize::MAX);
            past = past.saturating_add(skip);
            for i in 0..count {
                if i == fit {
                    if rows.len() < skip {
                        return Err(Unwritten::DataShort);
                    }
                    if skip > 0 {
                        rows.nth(skip - 1);
                    }
                    break;
                }
                let Some(bytes) = rows.next() else {
                    return Err(Unwritten::DataShort);
                };
                let (one, rest) = bytes.split_at(widths[0]);
                let (two, three) = rest.split_at(widths[1]);
                let kind = if widths[0] == 0 { 1 } else { field(one) };
                let (two, three) = (field(two), field(three));
                let entry = match kind {
                    0 => (u16::try_from(three).unwrap_or(u16::MAX), XrefEntry::Free),
                    1 => {
                        let generation = u16::try_from(three).unwrap_or(u16::MAX);
                        let offset = usize::try_from(two).unwrap_or(usize::MAX);
                        let offset = self.in_bytes(offset);
                        (generation, XrefEntry::InUse { offset, generation })
                    }
                    2 => {
                        let stream = u32::try_from(two).unwrap_or(u32::MAX);
                        let index = u32::try_from(three).unwrap_or(u32::MAX);
                        (0, XrefEntry::Compressed { stream, index })
                    }
                    // Readers treat an unknown type as null (ISO 32000-2,
                    // 7.5.8.3).
                    _ => continue,
                };
                let Some(n) = start.checked_add(i) else {
                    return Err(Unwritten::IndexNumber);
                };
                entries.entry(n).or_insert(entry);
            }
        }
        if past > 0 {
            let len = file.len();
            cx.tell(
                Some(id),
                object.at(),
                Fault::StreamEntries { past, most, len },
            );
        }
        // It lists itself, at the offset it's at (ISO 32000-2, 7.5.8.2):
        // looked at only to say so.
        let listed = || {
            matches!(
                entries.get(&id.number),
                Some(&(g, XrefEntry::InUse { offset: at, .. })) if g == id.generation && at == offset
            )
        };
        if own && cx.wants && !listed() {
            cx.tell(Some(id), object.at(), Fault::Unlisted { id });
        }
        Ok(entries)
    }

    /// Stream `object` as written, when it's a stream whose filters are
    /// written in its dictionary.
    fn written_stream<'a>(&self, file: &'a [u8], object: &Object) -> Option<Written<'a>> {
        let Value::Stream(stream) = object.value() else {
            return None;
        };
        let data = (stream.data.at()).and_then(|at| file.get(at.range()))?;
        self.written(file, &stream.dict, data)
    }

    /// A stream's filters, their parameters and `data`, as written, when
    /// they're written in its dictionary, not as references.
    fn written<'a>(&self, file: &'a [u8], dict: &Dict, data: &'a [u8]) -> Option<Written<'a>> {
        let as_written = |key: &[u8]| {
            let value = dict.get(key)?;
            let at = (value.at()).filter(|_| !matches!(value.value(), Value::Ref(_)))?;
            file.get(at.range())
        };
        let filter = as_written(b"Filter")?;
        let parms = match dict.has(b"DecodeParms") {
            true => Some(as_written(b"DecodeParms")?),
            false => None,
        };
        Some(Written {
            filter,
            parms,
            data,
        })
    }

    /// The objects found by scanning the file for `n g obj`, a later one
    /// of a number over an earlier, but one past a string that doesn't
    /// close the scan read past only where it reads, which is said
    /// ([`Reader::standing`]), and those whose `n g obj` starts a line
    /// inside a string the scan read, of numbers it found nowhere else,
    /// which are said ([`Fault::InString`]), when the sections don't read,
    /// each stream's data passed over as PDFium passes over it, and each
    /// the scan ended at its `endobj`, or found no end to and read on
    /// through, said ([`Fault::StreamEnd`]); and the last `trailer` that
    /// reads, or else the last cross-reference stream, looked for from the
    /// file's end: each object on the way looked at over its own bytes, to
    /// the next object listed, for its dictionary's `/Type`
    /// ([`stream_type`]), and only one whose `/Type` is `/XRef` read, what
    /// reading it told said; either with what it lacks of the document's
    /// entries from an earlier one ([`Fault::Taken`]), the earlier
    /// cross-reference streams those the scan found naming `/XRef`. So an
    /// object holding a literal string that doesn't close isn't read to the
    /// file's end for it.
    ///
    /// Read by position, the file is read whole for it.
    fn scan<'f, F: Bytes<'f>>(
        &mut self,
        file: F,
        cx: &mut Cx,
        why: Unwritten,
    ) -> Result<Trailer, F::Error> {
        phase!(DEBUG, "scan", len = file.len());
        let all = file.all()?;
        Ok(self.scan_in(&all, cx, why))
    }

    /// [`Reader::scan`] of `file`, every byte.
    fn scan_in(&mut self, file: &[u8], cx: &mut Cx, why: Unwritten) -> Trailer {
        let Scan {
            objects,
            object_streams,
            trailers,
            xref_streams,
            unended,
            unclosed,
            past,
            late,
        } = scan_of(file, self.caps.parser, self.rules, None);
        if cx.wants {
            for unended in &unended {
                cx.tell(None, Some(unended.at()), unended.fault());
            }
            if let Some((at, fault)) = unclosed.fault() {
                cx.tell(None, Some(at), fault);
            }
            for late in &late {
                cx.tell(None, Some(late.at()), late.fault());
            }
        }
        // Before any object is read, the copies a string read past checks
        // and the search for a cross-reference stream among them.
        self.ended = ended_of(&unended).into();
        self.late = late.into();
        let mut entries = BTreeMap::new();
        // The numbers found again past a string read past, where the copy
        // that stands is the last that reads ([`Reader::standing`]).
        let mut again = BTreeSet::new();
        for &(id, offset) in &objects {
            let generation = id.generation;
            let was = entries.insert(
                id.number,
                (generation, XrefEntry::InUse { offset, generation }),
            );
            if was.is_some() && past.binary_search_by_key(&offset, |&(at, _)| at).is_ok() {
                again.insert(id.number);
            }
        }
        self.entries = entries.into_iter().collect();
        if !again.is_empty() {
            let mut copies: BTreeMap<u32, Vec<(ObjectId, usize)>> = BTreeMap::new();
            for &(id, at) in objects.iter().filter(|(id, _)| again.contains(&id.number)) {
                copies.entry(id.number).or_default().push((id, at));
            }
            for (n, copies) in copies {
                let Some((id, at, later)) = self.standing(file, &copies, &past) else {
                    continue;
                };
                if let Some(i) = self.index(n) {
                    let entry = XrefEntry::InUse {
                        offset: at,
                        generation: id.generation,
                    };
                    self.entries[i].1 = (id.generation, entry);
                }
                cx.tell(
                    None,
                    Some(span(later, later + 1)),
                    Fault::Earlier { id, at, later },
                );
            }
        }
        self.scanned = true;
        self.facts.recovered = true;
        let mut object_streams: Vec<u32> = object_streams.into_iter().map(|(n, _)| n).collect();
        object_streams.sort_unstable();
        object_streams.dedup();
        self.object_streams = object_streams.into();
        // The last trailer, with what it lacks of the document's entries
        // from those before it, newest first: a linearized file's last
        // may have only /Size, its first page's the rest.
        let mut found: Option<Object> = None;
        let mut found_at: Option<Span> = None;
        let mut taken = Vec::new();
        for (at, end) in trailers.into_iter().rev() {
            let bytes = &file[..end];
            #[cfg(test)]
            scan_read(bytes.len() - at);
            let read = Parser::at(bytes, at)
                .rules(self.rules)
                .limits(self.caps.parser)
                .value(&mut cx.parsed(None));
            let Ok(object) = read else {
                continue;
            };
            let Value::Dict(earlier) = object.value().clone() else {
                continue;
            };
            let Some(trailer) = &mut found else {
                found_at = object.at();
                found = Some(object);
                continue;
            };
            take_document_keys(trailer, &earlier, &mut taken, cx.wants);
        }
        if let Some(object) = found {
            if !taken.is_empty() {
                cx.tell(None, found_at, Fault::Taken { keys: taken });
            }
            return Trailer {
                stream: None,
                object,
                unwritten: Some(why),
            };
        }
        let mut offsets: Vec<(usize, ObjectId)> = (self.entries.iter())
            .filter_map(|&(n, (g, entry))| match entry {
                XrefEntry::InUse { offset, .. } => Some((offset, ObjectId::new(n, g))),
                _ => None,
            })
            .collect();
        offsets.sort();
        // Where each object's bytes end, for a look at its dictionary: at
        // the next object listed, past those found inside a string closed
        // late, but for one of those, whose bytes end at the next of any.
        let inside: BTreeSet<usize> = (self.late.iter())
            .flat_map(|late| late.objects.iter().map(|&(_, at)| at))
            .collect();
        let outside: Vec<usize> = (offsets.iter())
            .map(|&(at, _)| at)
            .filter(|at| !inside.contains(at))
            .collect();
        let ends = |k: usize, at: usize| match inside.contains(&at) {
            true => offsets.get(k + 1).map(|&(next, _)| next),
            false => outside
                .get(outside.partition_point(|&next| next <= at))
                .copied(),
        };
        // The last cross-reference stream, with what it lacks of the
        // document's entries from those before it, newest first, as the
        // last trailer: a linearized file's last may have only /Size, its
        // first page's the rest. Past the last, only those the scan found
        // naming /XRef are read. Each is looked at over its own bytes
        // first, its dictionary's /Type, and read whole only where that's
        // /XRef: so an object holding a string that doesn't close isn't
        // read to the file's end once an object.
        let named: BTreeSet<usize> = xref_streams.into_iter().collect();
        let mut found: Option<(ObjectId, Object, Option<Span>)> = None;
        let mut taken = Vec::new();
        for (k, &(offset, id)) in offsets.iter().enumerate().rev() {
            if found.is_some() && !named.contains(&offset) {
                continue;
            }
            let bound = ends(k, offset).unwrap_or(file.len());
            if !matches!(
                stream_type(file, offset, bound, self.caps.parser, self.rules),
                Named::XRef
            ) {
                continue;
            }
            #[cfg(test)]
            scan_read(file.len() - offset);
            let mut told = cx.apart();
            let Ok(read) = self.indirect(InMemory(file), &mut told, offset, Some(id));
            match (read, &mut found) {
                (Ok((_, object, _)), found @ None) if is_xref_stream(&object) => {
                    let at = object.at();
                    *found = Some((id, object, at));
                }
                (Ok((_, object, _)), Some((_, last, _))) if is_xref_stream(&object) => {
                    if let Value::Stream(earlier) = object.value() {
                        take_document_keys(last, &earlier.dict, &mut taken, cx.wants);
                    }
                }
                _ => {}
            }
            cx.faults.append(&mut told.faults);
        }
        let Some((id, object, found_at)) = found else {
            return Trailer {
                stream: None,
                object: Object::new(Value::Dict(Dict::new())),
                unwritten: Some(why),
            };
        };
        if !taken.is_empty() {
            cx.tell(None, found_at, Fault::Taken { keys: taken });
        }
        Trailer {
            stream: Some(id),
            object,
            unwritten: Some(why),
        }
    }

    /// Of `copies`, the `n g obj` a scan of `file` found of one object, or
    /// of one number, each where its `n` starts, in the file's order, the
    /// one read where it isn't the last, with where the last is: none where
    /// the last is read, as an update appends. A copy found past a literal
    /// string that doesn't close, which the scan read past (`past`, where
    /// such copies' `n` start and their bytes end, in order), stands over
    /// an earlier one only where it reads; so a revision cut short, or
    /// bytes such a string held, past one, don't take out of the reading
    /// what a scan that read no further reads ([`Fault::Earlier`]). Each
    /// such copy is read once at most, from the last back, as the open
    /// reads, over its own bytes, a `/Length` that's a reference not
    /// followed, its data then as where no `/Length` reads: up to
    /// `endstream`, or to the `endobj` a scan ended it at
    /// ([`Reader::ended`]). So the reads of the copies one scan found read
    /// no more than the file together, whatever they hold.
    fn standing(
        &self,
        file: &[u8],
        copies: &[(ObjectId, usize)],
        past: &[(usize, usize)],
    ) -> Option<(ObjectId, usize, usize)> {
        let &(_, later) = copies.last()?;
        let mut i = copies.len() - 1;
        while i > 0 {
            let (id, at) = copies[i];
            let Ok(k) = past.binary_search_by_key(&at, |&(at, _)| at) else {
                break;
            };
            let bytes = &file[..past[k].1];
            #[cfg(test)]
            scan_read(bytes.len() - at);
            let mut cx = Cx {
                resolving: true,
                ..Cx::opening(false)
            };
            let Ok(read) = self.indirect(InMemory(bytes), &mut cx, at, Some(id));
            if read.is_ok() {
                break;
            }
            i -= 1;
        }
        let (id, at) = copies[i];
        (at != later).then_some((id, at, later))
    }

    /// Whether the file's strings are encrypted, from the trailer's
    /// `/Encrypt`: they are unless its crypt filter for strings is
    /// `/Identity`, which a version 4 or later dictionary has by default
    /// (ISO 32000-2, 7.6.6 and Table 20). The encryption dictionary's own
    /// strings never are, an earlier update's either, nor those in object
    /// streams, which are encrypted whole. Its security handler is opened
    /// with `passwords`.
    fn encryption<'f, F: Bytes<'f>>(
        &mut self,
        file: F,
        cx: &mut Cx,
        trailer: &Trailer,
        passwords: &[Password],
    ) -> Result<(), F::Error> {
        let Some(encrypt) = trailer.dict().get(b"Encrypt") else {
            return Ok(());
        };
        let (dict, own, why) = match encrypt.value() {
            // A null is no entry, and so is a reference to no object (ISO
            // 32000-2, 7.3.9 and 7.3.10).
            Value::Null => return Ok(()),
            Value::Ref(id) => match self.listed_entry(*id) {
                Some(&(_, XrefEntry::InUse { offset, .. })) => {
                    match self.indirect(file, cx, offset, Some(*id))? {
                        Ok((_, object, _)) => (
                            object.as_dict().cloned(),
                            Some(*id),
                            Uncrypt::NotADictionary,
                        ),
                        Err(_) => (None, Some(*id), Uncrypt::Unread),
                    }
                }
                Some((_, XrefEntry::Compressed { .. })) => {
                    (None, Some(*id), Uncrypt::InObjectStream)
                }
                None | Some((_, XrefEntry::Free)) => {
                    cx.tell(None, encrypt.at(), Fault::NoEncrypt { id: *id });
                    return Ok(());
                }
            },
            Value::Dict(dict) => (Some(dict.clone()), None, Uncrypt::NotADictionary),
            _ => (None, None, Uncrypt::NotADictionary),
        };
        self.list.encrypts = true;
        self.list.dictionaries.extend(own);
        self.list.sections.extend(own);
        self.encryption = match &dict {
            None => {
                self.list.undescribed();
                Encryption::Unsupported(Unsupported::Encrypt(why))
            }
            Some(dict) => self.open(file, cx, dict, trailer, own, passwords)?,
        };
        // On the trailer, whose /Encrypt it's about.
        if let Encryption::Unsupported(why) = &self.encryption
            && cx.wants
        {
            let fault = Fault::Unopened {
                why: why.clone(),
                strings: self.list.strings,
            };
            cx.tell(None, encrypt.at(), fault);
        }
        Ok(())
    }

    /// The security handler of encryption dictionary `dict` (object `own`,
    /// when it's indirect), opened by `passwords`, each in each of its
    /// encodings, given to [`Handler::open`] at once, so every password's
    /// that fit the revision are tried before any password's others, as far
    /// as it opens; its values followed where they're
    /// references, which are its own, so not encrypted. Whether its strings
    /// and metadata are plain is set by it ([`Reader::settle`]); and, when
    /// no password opens it, what opening it takes is kept
    /// ([`Reader::unlock`]).
    fn open<'f, F: Bytes<'f>>(
        &mut self,
        file: F,
        cx: &mut Cx,
        dict: &Dict,
        trailer: &Trailer,
        own: Option<ObjectId>,
        passwords: &[Password],
    ) -> Result<Encryption, F::Error> {
        // What a reference refers to, read again for the dictionary, its
        // faults told as the open's, and kept as one of the dictionary's
        // objects where it's `own`, its strings left as written; once a read
        // the file stops fails, none is read more, and the open fails by it.
        let mut failed = None;
        let mut follow = |id: ObjectId, own: bool| -> Option<Object> {
            if failed.is_some() {
                return None;
            }
            let &(_, XrefEntry::InUse { offset, .. }) = self.listed_entry(id)? else {
                return None;
            };
            if own {
                self.list.dictionaries.insert(id);
            }
            match self.indirect(file, cx, offset, Some(id)) {
                Ok(read) => read.ok().map(|(_, o, _)| o),
                Err(error) => {
                    failed = Some(error);
                    None
                }
            }
        };
        // Each value in turn, as what each refers to is read, and its
        // faults told, in this order.
        let values = encryption(dict, &mut |id| follow(id, true).map(Cow::Owned));
        let mut get = |o: Option<&Object>, own: bool| match o.map(Object::value) {
            Some(Value::Ref(id)) => follow(*id, own),
            _ => o.cloned(),
        };
        // /EFF counts from /V 4, which has crypt filters (ISO 32000-2,
        // Table 20). What it refers to is read for its value, a name, but
        // isn't the dictionary's own, as the handler doesn't open by it: its
        // strings are decrypted as any object's are, so that a crafted one
        // can't have ciphertext read as plaintext.
        let eff = dict.get(b"EFF").filter(|_| values.v >= 4);
        let eff_followed = get(eff, false);
        // The file's first /ID element, as qpdf takes it: empty, said once
        // the standard handler takes the dictionary, when it isn't a string.
        let id = match get(trailer.dict().get(b"ID"), true).map(|o| o.into_value()) {
            Some(Value::Array(id)) => match id.first().map(|o| o.value()) {
                Some(Value::String(s, _)) => s.as_bytes().map(<[u8]>::to_vec),
                _ => None,
            },
            _ => None,
        };
        if let Some(error) = failed {
            return Err(error);
        }
        let no_id = id.is_none();
        let id = id.unwrap_or_default();
        self.stored = Some(Box::new(Stored {
            dict: dict.clone(),
            at: own,
            id: id.clone(),
            values: values.clone(),
        }));
        // Each password in each of its encodings, and which password each
        // is of.
        let (encoded, of): (Vec<Encoded>, Vec<usize>) = (passwords.iter().enumerate())
            .flat_map(|(i, password)| password.encodings().into_iter().map(move |e| (e, i)))
            .unzip();
        let opened = match self.untried {
            true => Err(Refused::Password),
            false => Handler::open(&values, &id, &encoded),
        };
        // Where a key is made, or would be by a password: the handler
        // takes the dictionary.
        if no_id && matches!(opened, Ok(_) | Err(Refused::Password)) {
            let at = trailer.dict().get(b"ID").and_then(Object::at);
            cx.tell(None, at, Fault::NoId);
        }
        // Followed as /StmF is: a null is no entry (7.3.9), and so is a
        // reference to no object (7.3.10); anything else that isn't a name,
        // a reference to an object that doesn't read among them, doesn't
        // say how embedded files are encrypted.
        self.list.embedded_files = match eff_followed.as_ref().map(Object::value) {
            Some(Value::Name(name)) => Eff::Named(name.to_vec()),
            Some(Value::Null) => Eff::AsStreams,
            Some(_) => Eff::Unsaid,
            None => match eff.map(Object::value) {
                Some(Value::Ref(id)) => match self.listed_entry(*id) {
                    None | Some((_, XrefEntry::Free)) => Eff::AsStreams,
                    Some(_) => Eff::Unsaid,
                },
                _ => Eff::AsStreams,
            },
        };
        let perms = cx.faults.len();
        let encryption = self.settle(&values, opened, &of, own, &mut cx.faults, perms);
        if self.handler.is_none() {
            self.lock = Some(Box::new(Lock {
                values,
                id,
                own,
                perms,
                budget: 0,
                reached: false,
            }));
        }
        Ok(encryption)
    }

    /// What the encryption dictionary whose values are `values` makes of
    /// the file, its handler `opened` or refused: whether its strings,
    /// streams and metadata are plain, which objects' strings aren't
    /// encrypted, its handler, and how it's encrypted, by the password
    /// whose index `of` gives for the one the handler says opened it (each
    /// its own where `of` is empty), what the file grants, its methods,
    /// revision and metadata flag, and the handler's faults of the
    /// dictionary, whatever faults are looked for; those faults put in
    /// `faults` at `at`, on `own`, the encryption dictionary, too, where
    /// faults are looked for. Opening a file and unlocking one
    /// ([`Reader::unlock`]) both make it so.
    fn settle(
        &mut self,
        values: &pdf_crypt::Dictionary,
        opened: Result<Handler, Refused>,
        of: &[usize],
        own: Option<ObjectId>,
        faults: &mut Vec<(Place, Fault)>,
        at: usize,
    ) -> Encryption {
        self.list.settle(values, opened.as_ref());
        match opened {
            Ok(handler) => {
                if self.wants {
                    let told = (handler.faults().iter()).map(|fault| {
                        let fault = Fault::Dictionary {
                            fault: fault.clone(),
                        };
                        (Place::new(own, None), fault)
                    });
                    faults.splice(at..at, told);
                }
                let by = (handler.opened_by())
                    .map(|(i, encoding)| (of.get(i).copied().unwrap_or(i), encoding));
                // Embedded files as /EFF names it, else as streams are; not
                // said where it isn't a name.
                let files = match &self.list.embedded_files {
                    Eff::AsStreams => Some(handler.streams().clone()),
                    Eff::Named(name) => Some(handler.named(name)),
                    Eff::Unsaid => None,
                };
                let encryption = Encryption::opened(handler.owner())
                    .by(by)
                    .permitting(handler.permissions())
                    .encrypting_strings(handler.strings().clone())
                    .encrypting_streams(handler.streams().clone())
                    .encrypting_files(files)
                    .of_revision(handler.revision())
                    .encrypting_metadata(handler.encrypts_metadata())
                    .finding(handler.faults().to_vec());
                self.handler = Some(handler);
                encryption
            }
            // Its strings and streams aren't encrypted, as when only its
            // embedded files are: what handler it is, or the password, no
            // matter (but a stream's own crypt filter).
            Err(_) if !self.list.strings && !self.list.streams => Encryption::Plain,
            Err(Refused::Password) => Encryption::Locked,
            // Another handler, a version the standard one isn't, or a
            // dictionary that's wrong: in its words.
            Err(refused) => Encryption::Unsupported(Unsupported::Refused(refused)),
        }
    }

    /// Object `id`, the `index`th of object stream `stream`, whose header
    /// says where each object starts, read from the stream's decoded data.
    fn in_stream(
        &self,
        cx: &mut Cx,
        id: ObjectId,
        stream: u32,
        header: &[(u32, usize)],
        index: u32,
        container: &Container,
    ) -> Result<(Object, Record), Unread> {
        let &(number, offset) = usize::try_from(index)
            .ok()
            .and_then(|i| header.get(i))
            .ok_or(Unread::NoIndex { stream, index })?;
        if number != id.number {
            return Err(Unread::Numbered {
                stream,
                index,
                number,
                expected: id.number,
            });
        }
        let data = &container.data;
        let object = match (Parser::at(data, offset).in_stream(ObjectId::new(stream, 0)))
            .rules(self.rules)
            .limits(self.caps.parser)
            .value(&mut cx.parsed(Some(id)))
        {
            Ok(object) => object,
            // Where a cap cut the data off, one placed past the cut, or
            // whose read ran out of data, an array, dictionary or string
            // left open, is the cap's: what's past the cut isn't known.
            Err(error)
                if container.capped
                    && (offset >= data.len()
                        || matches!(
                            error.kind(),
                            parse::ErrorKind::End
                                | parse::ErrorKind::String { .. }
                                | parse::ErrorKind::Array { .. }
                                | parse::ErrorKind::Dict { .. }
                        )) =>
            {
                return Err(Unread::ContainerCapped { stream });
            }
            Err(error) => return Err(Unread::Parse(error)),
        };
        // One that runs to where a fault cut the data off may be cut short,
        // when it's a value nothing closes: a number, a name, a keyword.
        let open = |o: &Object| {
            !matches!(
                o.value(),
                Value::String(..) | Value::Array(_) | Value::Dict(_) | Value::Stream(_)
            )
        };
        let cut =
            container.cut && open(&object) && object.at().is_some_and(|at| at.end() == data.len());
        if cut {
            return Err(if container.capped {
                Unread::ContainerCapped { stream }
            } else {
                Unread::Cut { stream }
            });
        }
        // Every value the parser reads is placed, in the data it read.
        let at = (object.at()).unwrap_or(Span::new(Some(ObjectId::new(stream, 0)), offset, offset));
        let bytes = data.get(at.range());
        debug_assert!(
            bytes.is_some(),
            "{id}'s bytes {}..{} past its stream's data",
            at.start(),
            at.end()
        );
        let record = Record {
            source: self.id,
            id,
            origin: Origin::Stream { stream, index },
            at,
            endobj: false,
            data: None,
            hash: hash(cx, bytes),
        };
        Ok((object, record))
    }

    /// The indirect object at `offset`: `n g obj`, a value (a dictionary
    /// with its stream), `endobj`. When `expected`, it must be that one. A
    /// stream's data is as long as its `/Length` says when that ends at
    /// `endstream`, else up to `endstream`; but, read as an object the
    /// reading lists (`expected`, as a section's stream isn't), up to its
    /// `endobj` where a scan of the reading ended it there
    /// ([`Reader::ended`]) and no `endstream` comes before where the scan
    /// started it, as on the `stream` keyword's line, which the scan passes
    /// over. With it, where it was read from: from its `n` to past its
    /// `endobj`, the reader looking past the parser as the parser's own
    /// check for `endobj` looks.
    ///
    /// Read by position, it's read in a window from `offset`, at first to
    /// a byte past where it can end ([`Reader::bound`]), so that an object
    /// as it should be is one read, and larger while what it reads runs to
    /// the window's end.
    fn indirect<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        offset: usize,
        expected: Option<ObjectId>,
    ) -> Result<Indirect, F::Error> {
        let bound = self.bound(offset, file.len()).filter(|_| file.bounded());
        let min = bound.map_or(0, |bound| bound.saturating_sub(offset).saturating_add(1));
        file.read_from(cx, offset, min, |w, cx| {
            self.indirect_in(file, w, cx, offset, expected)
        })
    }

    /// [`Reader::indirect`], in window `w`.
    fn indirect_in<'f, F: Bytes<'f>>(
        &self,
        file: F,
        w: &Window<'_>,
        cx: &mut Cx,
        offset: usize,
        expected: Option<ObjectId>,
    ) -> Result<Indirect, F::Error> {
        let mut parser = w.parser(offset, self.rules).limits(self.caps.parser);
        let mut head_cx = Cx::new(cx.wants);
        let id = match w.parsed(parser.header(&mut head_cx.parsed(None))) {
            Ok(id) => id,
            Err(error) => return Ok(Err(Unread::Parse(error))),
        };
        if let Some(expected) = expected
            && expected != id
        {
            return Ok(Err(Unread::Elsewhere {
                offset,
                found: id,
                expected,
            }));
        }
        for (mut place, fault) in head_cx.faults {
            place.object = Some(id);
            cx.faults.push((place, fault));
        }
        let mut parser = parser.ciphertext(self.list.encrypted(id));
        // Where its value starts, at its first token past here.
        let value = parser.offset();
        let body = w.parsed(parser.body(id, &mut cx.parsed(Some(id))));
        let body = match body {
            Ok(body) => body,
            Err(error) => return Ok(Err(Unread::Parse(error))),
        };
        let (object, data, end, has_endobj) = match body {
            Body::Object(object) => {
                let value_end = object.at().map_or(value, |at| at.end());
                let end = parser.offset();
                (object, None, end, end > value_end)
            }
            Body::Stream(head) => {
                let length = self.length(file, cx, head.dict(), id)?;
                let declared = length.and_then(|len| head.declared(len));
                // Where no `/Length` checks, the data of a stream a scan of
                // the reading ended at its `endobj` ends there, as the scan
                // ended it, read as the object the scan listed; but where an
                // `endstream` comes before the scan's start of the data, in
                // bytes the scan didn't look at for one, the data ends at it,
                // as any stream's does.
                let ended = (declared.is_none() && expected.is_some())
                    .then(|| self.ended_at(offset))
                    .flatten()
                    .filter(|&(from, _)| !endstream_before(w, head.start(), from))
                    .map(|(_, end)| end);
                let data = match declared {
                    Some(data) => data,
                    None => {
                        let written = head.dict().get(b"Length");
                        let at = (written.and_then(Object::at)).unwrap_or(head.keyword());
                        let fault = match written.map(Object::value) {
                            Some(Value::Ref(_)) if is_xref(head.dict()) => Fault::XrefLength,
                            _ => Fault::Length { length },
                        };
                        cx.tell(Some(id), Some(at), fault);
                        match ended {
                            Some(end) => span(head.start(), end.max(head.start())),
                            None => head.scanned(),
                        }
                    }
                };
                let extent = DataExtent {
                    at: data,
                    declared: declared.is_some(),
                    indirect_length: (head.dict().get(b"Length"))
                        .is_some_and(|l| matches!(l.value(), Value::Ref(_))),
                };
                let read = match ended {
                    Some(_) => self.ended_stream(w, &mut parser, head, data, value, id, cx),
                    None => (w.parsed(parser.stream(head, data, &mut cx.parsed(Some(id))))).map(
                        |object| {
                            let stream_end = object.at().map_or(data.end(), |at| at.end());
                            let end = parser.offset();
                            (object, end, end > stream_end)
                        },
                    ),
                };
                match read {
                    Ok((object, end, has_endobj)) => (object, Some(extent), end, has_endobj),
                    Err(error) => return Ok(Err(Unread::Parse(error))),
                }
            }
        };
        let start = (w.significant(&mut w.tokenizer(offset))).map_or(offset, |n| w.place(n.start));
        // Its bytes are in the window, always: where it starts and ends are
        // a token's or the parser's in it, and a read that runs to the
        // window's end touches it and is read again in a larger one. So
        // the hash is never the empty slice's for want of them, which a
        // copy would refuse as changed.
        let bytes = (start.checked_sub(w.base))
            .zip(end.checked_sub(w.base))
            .and_then(|(from, to)| w.bytes.get(from..to));
        debug_assert!(
            bytes.is_some(),
            "{id}'s bytes {start}..{end} past its window"
        );
        let record = Record {
            source: self.id,
            id,
            origin: Origin::File,
            at: span(start, end),
            endobj: has_endobj,
            data,
            hash: hash(cx, bytes),
        };
        Ok(Ok((id, object, record)))
    }

    /// Where a scan of the reading started the data of the stream of the
    /// object whose `n` starts at byte `offset`, and where it ended it at
    /// its `endobj`, where it did ([`Reader::ended`]).
    fn ended_at(&self, offset: usize) -> Option<(usize, usize)> {
        let i = (self.ended.binary_search_by_key(&offset, |&(at, ..)| at)).ok()?;
        let (_, from, end) = self.ended[i];
        Some((from, end))
    }

    /// Stream `head` of object `id`, read in window `w` by `parser`, its
    /// value's first token at or past byte `value`, its data `data`, which
    /// a scan of the reading ended at the stream's `endobj`
    /// ([`Reader::ended`]): the object [`Parser::stream`] would make, but
    /// for the `endstream` it wants after the data, which isn't there. So
    /// it's placed from its dictionary to its data's end, and where the
    /// reader's tokens don't read `endobj` there, as the scan's, taking
    /// PDFium's white-space, may, the parser's fault for it is told, as its
    /// look past `endstream` tells it. With where its bytes end and whether
    /// `endobj` followed; or the parser's error where it would give one, as
    /// where more of the file could change what the stream's `/Length` reads
    /// (`parse::ErrorKind::Short`), so that a window read by position is read
    /// again in a larger one.
    #[allow(clippy::too_many_arguments)]
    fn ended_stream<'w>(
        &self,
        w: &Window<'w>,
        parser: &mut Parser<'w>,
        head: parse::StreamHead<'w>,
        data: Span,
        value: usize,
        id: ObjectId,
        cx: &mut Cx,
    ) -> Result<(Object, usize, bool), parse::Error> {
        // The parser's own read of the data, which looks for `endstream`
        // past it, so that the window is read again where more of the file
        // could change what that look, or the head's `/Length`, read. It
        // finds the `endobj` there, which is no `endstream`; but where the
        // data is empty at its start, the scan's end before it, which a
        // scan of the same `stream` keyword never gives, it reads as the
        // parser reads it.
        let probe = w.parsed(parser.stream(head.clone(), data, &mut ()));
        match probe {
            Err(e) if matches!(e.kind(), parse::ErrorKind::Endstream { .. }) => {}
            Err(error) => return Err(error),
            Ok(_) => {
                let object = w.parsed(parser.stream(head, data, &mut cx.parsed(Some(id))))?;
                let stream_end = object.at().map_or(data.end(), |at| at.end());
                let end = parser.offset();
                return Ok((object, end, end > stream_end));
            }
        }
        let dict = (w.significant(&mut w.tokenizer(value))).map_or(value, |t| w.place(t.start));
        let mut stream = pdf_objects::object::Stream::default();
        stream.dict = head.dict().clone();
        stream.data = pdf_objects::object::Data::At(data);
        let object = Object::from(stream).with_span(span(dict, data.end()));
        let endobj = (w.significant(&mut w.tokenizer(data.end())))
            .filter(|token| token.is_keyword(b"endobj"));
        if cx.wants && endobj.is_none() {
            let fault = parse::Fault::NoEndobj { id };
            parse::Sink::fault(&mut cx.parsed(Some(id)), span(dict, data.end()), fault);
        }
        let end = endobj
            .as_ref()
            .map_or(data.end(), |token| w.place(token.end()));
        Ok((object, end, endobj.is_some()))
    }

    /// A stream's `/Length`: an integer, or a reference to one, read again
    /// for it, its faults the stream's. The reference is followed as any
    /// is, to the object listed at its number and generation: one to a
    /// number listed at another generation is to no object (ISO 32000-2,
    /// 7.3.10), so the stream has no `/Length` that reads. An object
    /// written in plain view is read where it's written; one in an object
    /// stream, from the object stream's decoded data, as an object in it
    /// is read ([`Reader::length_member`]), where stream `id` may take its
    /// length from one ([`Reader::follows_into_members`]). An object that's
    /// itself a reference isn't followed further: it isn't an integer
    /// (7.3.1), so the stream has no `/Length` that reads. Nor is a
    /// cross-reference stream's reference followed at all, its entries
    /// being direct (7.5.8.2): the open reads its rows before it lists any
    /// object, and every other read of it reads it as the open did, which
    /// [`Fault::XrefLength`] says.
    fn length<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        dict: &Dict,
        id: ObjectId,
    ) -> Result<Option<usize>, F::Error> {
        let Some(length) = dict.get(b"Length") else {
            return Ok(None);
        };
        let n = match *length.value() {
            Value::Integer(n) => n,
            Value::Ref(to) if to != id && !cx.resolving && !is_xref(dict) => {
                let found = match self.listed_entry(to) {
                    Some(&(_, XrefEntry::InUse { offset, .. })) => {
                        cx.resolving = true;
                        let found = self.indirect(file, cx, offset, Some(to));
                        cx.resolving = false;
                        found?.ok().map(|(_, o, _)| o)
                    }
                    Some(&(_, XrefEntry::Compressed { stream, index }))
                        if self.follows_into_members(cx, dict, id) =>
                    {
                        self.length_member(file, cx, to, stream, index)?
                    }
                    _ => None,
                };
                match found.as_ref().and_then(Object::as_integer) {
                    Some(n) => n,
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        Ok(usize::try_from(n).ok())
    }

    /// Whether stream `id`, of dictionary `dict`, read by `cx`, may take its
    /// `/Length` from an object in an object stream. Not in a read as the
    /// open's ([`Cx::opening`]), nor where the reader doesn't decode object
    /// streams itself: the decoder decodes them all at once, after the
    /// objects at offsets ([`Reader::read_all`]). And not for a stream read
    /// alike whatever read comes first: an object stream, by its `/Type` or
    /// as the entries put objects in it, whose `/Length` mustn't be in one
    /// (ISO 32000-2, 7.5.7), and which may be read on the way to another's
    /// decode, so no object stream's decode waits on its own or another's;
    /// and an encryption dictionary, or what one refers to, which the open
    /// reads before it has the handler an object stream's data is
    /// decrypted by. In a file found by scanning, whose object streams'
    /// members the open lists last ([`Reader::members`]), every read after
    /// the open follows one, as the open reads none: what the open's read
    /// of such a stream told, on its way to the file's trailer, isn't said
    /// ([`Reader::awaits_members`]), so that each stream reads one way.
    fn follows_into_members(&self, cx: &Cx, dict: &Dict, id: ObjectId) -> bool {
        cx.members
            && self.native_containers()
            && !self.containers.contains_key(&id.number)
            && dict.get(b"Type").and_then(Object::as_name) != Some(b"ObjStm")
            && !self.list.dictionaries.contains(&id)
    }

    /// Whether `object`, read as the open reads, is a stream whose `/Length`
    /// refers to a number no entry lists yet: in a file found by scanning,
    /// whose object streams' members the open lists last, one that may be
    /// a member, which every read after the open follows its `/Length` into
    /// ([`Reader::follows_into_members`]), so that what the open's read of
    /// it told isn't what the stream's own read reads. Not a
    /// cross-reference stream, whose `/Length` no read follows.
    fn awaits_members(&self, object: &Object) -> bool {
        let Value::Stream(stream) = object.value() else {
            return false;
        };
        if is_xref(&stream.dict) {
            return false;
        }
        match stream.dict.get(b"Length").map(Object::value) {
            Some(&Value::Ref(to)) => self.listed_entry(to).is_none(),
            _ => false,
        }
    }

    /// Object `id`, the `index`th of object stream `stream`, read for a
    /// stream's `/Length` from the object stream's decoded data, which is
    /// decoded the first time it's asked for, as when an object in it is
    /// read: what the object stream's decode tells is its own
    /// ([`Reader::container`]), what reading the object tells the stream's.
    /// None where it doesn't read, and where the object stream's decode
    /// would read another object, its `/Filter` or `/DecodeParms` referring
    /// to one, which might be the stream that asks: so no read waits on
    /// itself.
    fn length_member<'f, F: Bytes<'f>>(
        &self,
        file: F,
        cx: &mut Cx,
        id: ObjectId,
        stream: u32,
        index: u32,
    ) -> Result<Option<Object>, F::Error> {
        if !self.containers.contains_key(&stream) {
            return Ok(None);
        }
        let refers = |key: &[u8], dict: &Dict| dict.get(key).is_some_and(holds_reference);
        if let Some(Ok(object)) = self.in_use(file, ObjectId::new(stream, 0))?
            && let Value::Stream(s) = object.value()
            && (refers(b"Filter", &s.dict) || refers(b"DecodeParms", &s.dict))
        {
            return Ok(None);
        }
        let Some(container) = self.container(file, stream)? else {
            return Ok(None);
        };
        let Ok(header) = &container.header else {
            return Ok(None);
        };
        let read = self.in_stream(cx, id, stream, header, index, container);
        Ok(read.ok().map(|(object, _)| object))
    }
}

/// What scanning a file's every byte finds ([`scan_of`]).
struct Scan {
    /// Each `n g obj`, its id and where its `n` starts, in the file's
    /// order.
    objects: Vec<(ObjectId, usize)>,
    /// The objects whose dictionaries name `/ObjStm` before `stream`, by
    /// number and where their `n` starts, in the file's order.
    object_streams: Vec<(u32, usize)>,
    /// Where each `trailer` keyword ends, in the file's order, with where
    /// the bytes its dictionary is read over end: at the first string that
    /// doesn't close the scan read past after it, else the file's end
    /// ([`Unclosed`]). Up to there the scan's tokens are those a parse
    /// from the keyword reads, so the dictionary reads there as it would
    /// over the whole file, and a string that doesn't close isn't read to
    /// the file's end once a trailer.
    trailers: Vec<(usize, usize)>,
    /// Where the `n` of each object whose dictionary names `/XRef` before
    /// `stream` starts, in the file's order: a cross-reference stream's,
    /// whose dictionary [`Rules::Pdfium`]'s scan takes as a trailer.
    xref_streams: Vec<usize>,
    /// Each stream whose data the scan ended at its `endobj`, or found no
    /// end to and read on through, in the file's order
    /// ([`Fault::StreamEnd`]).
    unended: Vec<Unended>,
    /// The literal strings the scan found no `)` closing
    /// ([`Fault::Unclosed`]).
    unclosed: Unclosed,
    /// Where the `n` of each object the scan found past the first such
    /// string it read past starts, in the file's order: what a scan that
    /// read no further than that string doesn't find
    /// ([`Reader::standing`]). With where its bytes end, as the scan
    /// found them: at the next `n g obj` it found, else the file's end.
    past: Vec<(usize, usize)>,
    /// The literal strings the verified scan read whose lines inside them
    /// start with an `n g obj`, in the file's order ([`Late`]); once
    /// [`scan_of`] has taken those objects, only the strings that gave it
    /// any that stand, each with those ([`Fault::InString`]).
    late: Vec<Late>,
}

/// A literal string the verified scan read, one that closes, whose lines
/// inside it start with an `n g obj` ([`lines_of`]): the object the scan
/// found it in, none where it was in none; where its `(` is and where its
/// `)` is; and each such `n g obj`, its id and where its `n` starts, in
/// the file's order. A string closed late, its `)` a later string's or
/// one in a stream's data, holds the objects written up to there, which
/// the scan doesn't otherwise find ([`scan_of`]).
#[derive(Debug, Clone)]
struct Late {
    id: Option<ObjectId>,
    start: usize,
    end: usize,
    objects: Vec<(ObjectId, usize)>,
}

impl Late {
    /// Where the string is, from its `(` to past its `)`.
    fn at(&self) -> Span {
        span(self.start, self.end + 1)
    }

    /// What says it gave its objects.
    fn fault(&self) -> Fault {
        Fault::InString {
            id: self.id,
            start: self.start,
            end: self.end,
            objects: count(self.objects.len()),
        }
    }
}

/// How many bytes from where a line inside a literal string starts, past
/// white-space, an `n g obj` is looked for in ([`lines_of`]): one of
/// tokens each as long as [`WORD`] allows ends within it.
const LINE: usize = 32;

/// How long each token of an `n g obj` at a line's start inside a literal
/// string may be ([`lines_of`]), as qpdf's reconstruction reads a line's
/// first tokens.
const WORD: usize = 10;

/// Each `n g obj` that starts a line inside the literal string `string`,
/// one that closes, as the verified scan read it in `file`: at the start of
/// each line after the string's first, past white-space, its first three
/// tokens, each a word of at most [`WORD`] bytes, read over the line's
/// bytes up to [`LINE`] bytes on, so that a `(` there can't read on: `n`
/// and `g` digits, `n` past 0 and `g` below 65535, and the keyword `obj`.
/// So the lines are read once each, whatever they hold. qpdf's
/// reconstruction reads every line of a file so (its first tokens, then
/// on to the line's end); here only those inside a string, where a string
/// closed late hides what's written up to its `)`.
fn lines_of(file: &[u8], string: &Token) -> Vec<(ObjectId, usize)> {
    let mut found = Vec::new();
    let Some(close) = string.end().checked_sub(1) else {
        return found;
    };
    let eol = |b: &u8| matches!(b, b'\r' | b'\n');
    let mut p = string.start + 1;
    while p < close
        && let Some(i) = file[p..close].iter().position(eol)
    {
        let line = p + i + 1;
        let end = (file[line..close].iter().position(eol)).map_or(close, |j| line + j);
        p = end;
        let Some(skip) = file[line..end].iter().position(|&b| !is_white_space(b)) else {
            continue;
        };
        let from = line + skip;
        let to = end.min(from + LINE);
        #[cfg(test)]
        scan_read(to - from);
        let mut t = Tokenizer::at(&file[..to], from);
        let mut words = std::iter::from_fn(|| t.next_significant());
        let (Some(n), Some(g), Some(obj)) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        let digits = |w: &Token| {
            w.kind == Kind::Integer
                && w.bytes.len() <= WORD
                && w.bytes.iter().all(u8::is_ascii_digit)
        };
        // `obj` a word of its own in the file, not one the line's bound
        // cut short.
        let alone = file
            .get(obj.end())
            .is_none_or(|&b| is_white_space(b) || is_delimiter(b));
        if !(digits(&n) && digits(&g) && obj.is_keyword(b"obj") && alone) {
            continue;
        }
        let number = n.integer().ok().and_then(|n| u32::try_from(n).ok());
        let generation = g.integer().ok().and_then(|g| u16::try_from(g).ok());
        if let (Some(number), Some(generation)) = (number, generation)
            && number > 0
            && generation < u16::MAX
        {
            found.push((ObjectId::new(number, generation), n.start));
        }
    }
    found
}

/// The literal strings that don't close that a scan met ([`scan_from`]):
/// the first, where its `(` is and the object the scan found it in, none
/// where it was in none; and how many the scan read on past, each from
/// just past its `(`, none where it read the first to the file's end, as
/// PDFium's scan does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Unclosed {
    first: Option<(Option<ObjectId>, usize)>,
    past: u32,
}

impl Unclosed {
    /// One more, at byte `start`, in object `id`.
    fn add(&mut self, id: Option<ObjectId>, start: usize) {
        self.first.get_or_insert((id, start));
        self.past = self.past.saturating_add(1);
    }

    /// Where the first's `(` is, and what says so; none where the scan met
    /// none.
    fn fault(&self) -> Option<(Span, Fault)> {
        let (id, start) = self.first?;
        let fault = Fault::Unclosed {
            id,
            start,
            past: self.past,
        };
        Some((span(start, start + 1), fault))
    }
}

/// Which `(` of a file start a literal string that doesn't close: one bit
/// a byte, made in one pass from the file's end, so that a scan reading on
/// past each such string reads each byte as a token at most once more,
/// however many there are. pdf-tokenizer's rule, restated (ISO 32000-2,
/// 7.3.4.2): a backslash takes the byte after it, and the parentheses
/// that aren't so taken nest. Whether a byte is taken so is its own: an
/// odd run of backslashes right before it, which can't reach back past a
/// string's own `(`. So the string at `q` doesn't close where no running
/// sum from `q + 1`, +1 at each `(` and -1 at each `)` not taken, comes to
/// -1.
struct Unclosing {
    bits: Vec<u64>,
}

impl Unclosing {
    /// `file`'s.
    fn of(file: &[u8]) -> Unclosing {
        let mut bits = vec![0u64; file.len().div_ceil(64)];
        // The least running sum from the byte after the one looked at to
        // the end, or 0, whichever is less.
        let mut least: i64 = 0;
        for (i, &b) in file.iter().enumerate().rev() {
            if !matches!(b, b'(' | b')') {
                continue;
            }
            if b == b'(' && least == 0 {
                bits[i / 64] |= 1 << (i % 64);
            }
            let run = (file[..i].iter().rev())
                .take_while(|&&c| c == b'\\')
                .count();
            if run % 2 == 1 {
                continue;
            }
            least = (least + if b == b'(' { 1 } else { -1 }).min(0);
        }
        Unclosing { bits }
    }

    /// Whether the literal string a `(` at byte `q` starts doesn't close.
    fn at(&self, q: usize) -> bool {
        (self.bits.get(q / 64)).is_some_and(|&word| word >> (q % 64) & 1 == 1)
    }
}

#[cfg(test)]
thread_local! {
    /// How many bytes a scan has read as strings that don't close, and
    /// handed its own parses to read: a test's measure that it reads a
    /// file's bytes a bounded number of times ([`Unclosing`]).
    pub(crate) static SCAN_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`SCAN_READ`], `bytes` more.
#[cfg(test)]
fn scan_read(bytes: usize) {
    SCAN_READ.with(|read| read.set(read.get() + bytes));
}

/// How a scan passed over a stream's data ([`pdfium::stream_end`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// As long as its `/Length` says, which `endstream` follows.
    Length,
    /// At the first `endstream` after it.
    Endstream,
    /// At the first `endobj` after it, no `endstream` before that.
    Endobj,
    /// Not at all, neither coming after it: the scan reads on through the
    /// data from where it starts.
    Neither,
}

/// Where a scan passed over a stream's data: where it starts, where the
/// scan ended it, and how ([`pdfium::stream_end`]); whether the verified
/// recovery passed it by its `/Length` over an `endstream` inside it; and,
/// where it ended it at its `endobj` before an `endstream`, where that
/// `endstream` is.
#[derive(Debug, Clone, Copy)]
struct Passed {
    start: usize,
    end: usize,
    by: Ended,
    over: bool,
    endstream: Option<usize>,
}

/// Where a verified scan ended an object's stream's data at its `endobj`,
/// before the first `endstream` after it ([`scan_from`]): that `endstream`,
/// and how much of each of its lists the scan had found by then, and the
/// strings that don't close it had met, which it takes back to where it
/// meets that `endstream` on its own between objects.
#[derive(Debug, Clone, Copy)]
struct EndedAt {
    endstream: usize,
    objects: usize,
    object_streams: usize,
    xref_streams: usize,
    trailers: usize,
    unended: usize,
    unclosed: Unclosed,
    late: usize,
    over: usize,
    diverged: bool,
}

/// A stream whose data a scan ended at its `endobj`, or found no end to
/// and read on through: the object whose stream it is, as the scan found
/// its `n g obj` before its `stream`, and where that `n` starts; where its
/// data starts, and where it ended it, none where it found no end.
#[derive(Debug, Clone, Copy)]
struct Unended {
    id: Option<ObjectId>,
    offset: Option<usize>,
    start: usize,
    end: Option<usize>,
}

impl Unended {
    /// Where the data the scan took is: none of it where it found no end,
    /// at the data's start.
    fn at(&self) -> Span {
        span(self.start, self.end.unwrap_or(self.start))
    }

    /// What says so.
    fn fault(&self) -> Fault {
        Fault::StreamEnd {
            id: self.id,
            start: self.start,
            end: self.end,
        }
    }
}

/// Of `unended`, each stream of an object whose data the scan ended at its
/// `endobj`: where the object's `n` starts, with where the scan started its
/// data and where that `endobj` is, by the first `endobj`
/// ([`Reader::ended`]).
fn ended_of(unended: &[Unended]) -> Vec<(usize, usize, usize)> {
    let mut ended: Vec<(usize, usize, usize)> = (unended.iter())
        .filter_map(|unended| Some((unended.offset?, unended.start, unended.end?)))
        .collect();
    ended.sort_unstable_by_key(|&(at, _, end)| (at, end));
    ended.dedup_by_key(|&mut (at, ..)| at);
    ended
}

/// Whether an `endstream` starts in window `w` at or past byte `start`,
/// where the parser starts a stream's data, and before byte `from`, where
/// a scan started it, past the end of the `stream` keyword's line, as
/// PDFium's does: bytes the scan didn't look at for one, which hold data
/// written on that line. One that starts there ends there too, as the end
/// of line is in no `endstream`; so where the window doesn't hold the bytes
/// to `from`, and none is found in what it holds, the read of the data to
/// the scan's end, past `from`, runs past the window and is read again in
/// a larger one.
fn endstream_before(w: &Window<'_>, start: usize, from: usize) -> bool {
    let bytes = (start.checked_sub(w.base))
        .zip(from.checked_sub(w.base))
        .and_then(|(start, from)| w.bytes.get(start..from.min(w.bytes.len())));
    bytes.is_some_and(|bytes| pdfium::bytes_after(bytes, 0, b"endstream").is_some())
}

/// The `n g obj` headers, object streams and `trailer` keywords in `file`,
/// read token by token, each stream's data passed over as PDFium's scan
/// passes over it under `rules` ([`pdfium::stream_end`]), its `/Length`
/// read under `limits`, and read on through where no end is found: what
/// [`Reader::scan`] reads a file whose sections don't read by, what
/// [`Reader::shifted`] finds an entry neither where its section puts it nor
/// at its shift by, and what [`Rules::Pdfium`]'s rebuild lists. Under
/// [`Rules::Pdfium`] a stream no `n g obj` comes before isn't passed
/// over: PDFium's scan reads a stream's data as it reads the object it
/// found, and reads on through one of no object as through any words.
/// Under [`Rules::Iso`], where the scan ended an object's stream's
/// data before the first `endstream` after it (at its `endobj`), and then
/// meets that `endstream` on its own between objects, not where a pass
/// over another stream's data put it nor inside an object whose `stream`
/// it didn't find, the data ran there: what the scan found since is taken
/// back, and the stream is ended there, as this crate's scan before ended
/// it. So a document embedded in a stream's data, with no stream of its
/// own, doesn't stand over the file's own objects; one with streams of its
/// own is read as PDFium and qpdf read it, what's past its first stream
/// standing, as it did in the scan before. Where the scan still ended a
/// stream's data before the first `endstream` after it, or passed it by
/// its `/Length` over one inside it, the file is scanned again as this
/// crate's scan read it before either did, skipping the data the first
/// passed so by its `/Length`, which is the stream's (ISO 32000-2,
/// 7.3.8.1); and what that finds is taken too ([`Pass::ToEndstream`]):
/// each object of a number the first scan found nowhere, its object
/// streams and cross-reference streams so, and each `trailer`. So a scan
/// that reads on from an `endobj` into data it can't read as tokens (a
/// comment, a string closed late) finds no less than that one did outside
/// such data; and nothing inside data passed by its `/Length` is taken, a
/// document embedded there among it, as PDFium's scan takes nothing
/// there.
///
/// A literal string the scan finds no `)` closing (ISO 32000-2, 7.3.4.2)
/// would take every byte after it, so under [`Rules::Iso`] each
/// scan reads on from just past its `(`, the bytes it held read as tokens,
/// and the first scan counts them, but only those before byte `within`
/// where that's given, as a reading as of a section takes nothing later
/// updates wrote ([`Fault::Unclosed`]); reading on so reads each byte as
/// a token at most once more, however many such strings there are
/// ([`Unclosing`], made once, for both scans). Under [`Rules::Pdfium`]
/// the scan reads the first such string to the file's end, as PDFium's
/// does where it reads a string, and says so.
///
/// A literal string that lacks its own `)` closes late, at a later
/// string's or one in a stream's data, and the scan reads what's written
/// up to there as its bytes. So under [`Rules::Iso`] the first
/// scan looks at the lines inside each string it reads that closes, as
/// qpdf's reconstruction reads a line's first tokens ([`lines_of`]): an
/// object whose `n g obj` starts one, of a number neither scan found
/// elsewhere, is taken, once the second scan's are, so that none stands
/// over an object a scan found as written ([`take_late`]); its dictionary's
/// `/Type`, read over its own bytes, says whether it's an object stream or
/// a cross-reference stream. Of a number found so more than once, the
/// last stands, as a later `n g obj` does. A `trailer` there isn't taken.
/// Each string that gave any that stand is kept, with those it gave before
/// byte `within` where that's given ([`Fault::InString`]). The second scan
/// looks at no string's lines: what it's for is what this crate's scan
/// found before, which looked at none.
fn scan_of(file: &[u8], limits: parse::Limits, rules: Rules, within: Option<usize>) -> Scan {
    let mut unclosing = None;
    let first = Pass::As(rules);
    let (mut scan, diverged, over) = scan_from(file, limits, first, within, &mut unclosing);
    if diverged {
        scan_again(file, limits, &mut scan, &over, &mut unclosing);
    }
    take_late(file, limits, rules, &mut scan, within);
    scan
}

/// What [`scan_of`] takes of `file` scanned again, each stream's data to
/// its first `endstream` but that of each stream the first scan passed by
/// its `/Length` over one inside it, from where it starts to where its
/// `/Length` ends in `over` ([`Pass::ToEndstream`]), into `scan`, the first
/// scan's: each object of a number the first found nowhere, its object
/// streams and cross-reference streams so, and each `trailer`; each string
/// that doesn't close read past by `unclosing`, the first scan's.
fn scan_again(
    file: &[u8],
    limits: parse::Limits,
    scan: &mut Scan,
    over: &[(usize, usize)],
    unclosing: &mut Option<Unclosing>,
) {
    let second = Pass::ToEndstream(over);
    let (earlier, _, _) = scan_from(file, limits, second, None, unclosing);
    let found: BTreeSet<u32> = scan.objects.iter().map(|(id, _)| id.number).collect();
    let new = |n: &u32| !found.contains(n);
    let added: BTreeSet<usize> = (earlier.objects.iter())
        .filter(|(id, _)| new(&id.number))
        .map(|&(_, at)| at)
        .collect();
    (scan.objects).extend(
        earlier
            .objects
            .into_iter()
            .filter(|(id, _)| new(&id.number)),
    );
    (scan.object_streams).extend(earlier.object_streams.into_iter().filter(|(n, _)| new(n)));
    (scan.xref_streams).extend(
        earlier
            .xref_streams
            .into_iter()
            .filter(|at| added.contains(at)),
    );
    (scan.past).extend(
        earlier
            .past
            .into_iter()
            .filter(|(at, _)| added.contains(at)),
    );
    scan.trailers.extend(earlier.trailers);
    scan.objects.sort_by_key(|&(_, at)| at);
    scan.object_streams.sort_by_key(|&(_, at)| at);
    scan.xref_streams.sort_unstable();
    scan.past.sort_unstable();
    // A `trailer` both found, read over the fewer bytes either gives it:
    // each reads it alike.
    scan.trailers.sort_unstable();
    scan.trailers.dedup_by_key(|&mut (at, _)| at);
}

/// The objects whose `n g obj` starts a line inside a literal string the
/// first scan read ([`Late`]) taken into `scan` (the first scan's, with
/// what a second took), each of a number neither scan found elsewhere,
/// before byte `within` where that's given, so that none stands over an
/// object a scan found as written in what the reading holds; each read
/// for its dictionary's `/Type` over its own bytes ([`stream_type`]),
/// listed as an object stream or a cross-reference stream where it is
/// one. Each string is left in `scan` with those it gave before byte
/// `within`, where that's given, as a reading as of a section takes
/// nothing later updates wrote, and of those only the ones that stand:
/// of a number taken more than once, inside one string or two, the last,
/// as a later `n g obj` of a number stands over an earlier. One left with
/// none isn't.
fn take_late(
    file: &[u8],
    limits: parse::Limits,
    rules: Rules,
    scan: &mut Scan,
    within: Option<usize>,
) {
    if scan.late.is_empty() {
        return;
    }
    // The numbers a scan found as written, before `within` where that's
    // given: what's past it, later updates wrote, which a reading as of a
    // section doesn't hold.
    let found: BTreeSet<u32> = (scan.objects.iter())
        .filter(|&&(_, at)| within.is_none_or(|within| at < within))
        .map(|(id, _)| id.number)
        .collect();
    // Where the last of each number taken before `within` is, the strings
    // and their objects being in the file's order.
    let mut last: BTreeMap<u32, usize> = BTreeMap::new();
    for late in &mut scan.late {
        let objects = std::mem::take(&mut late.objects);
        for (i, &(id, at)) in objects.iter().enumerate() {
            if found.contains(&id.number) {
                continue;
            }
            let bound = objects.get(i + 1).map_or(late.end, |&(_, next)| next);
            match stream_type(file, at, bound, limits, rules) {
                Named::ObjStm => scan.object_streams.push((id.number, at)),
                Named::XRef => scan.xref_streams.push(at),
                Named::Neither => {}
            }
            scan.objects.push((id, at));
            if within.is_none_or(|within| at < within) {
                last.insert(id.number, at);
                late.objects.push((id, at));
            }
        }
    }
    for late in &mut scan.late {
        (late.objects).retain(|(id, at)| last.get(&id.number) == Some(at));
    }
    scan.late.retain(|late| !late.objects.is_empty());
    scan.objects.sort_by_key(|&(_, at)| at);
    scan.object_streams.sort_by_key(|&(_, at)| at);
    scan.xref_streams.sort_unstable();
}

/// Which name the dictionary of the object at byte `at` gives as its
/// `/Type`, where that object is a stream: read over `file`'s bytes up to
/// `bound` alone. Inside a string closed late, that's the next object's `n
/// g obj` found in the same string, or the string's `)` ([`take_late`]);
/// in the open's search for a cross-reference stream, the next object
/// listed ([`Reader::scan`]). So each is read over bytes of its own,
/// whatever its dictionary holds; one whose dictionary or `stream` keyword
/// runs past them is named neither.
fn stream_type(file: &[u8], at: usize, bound: usize, limits: parse::Limits, rules: Rules) -> Named {
    let bytes = &file[..bound];
    #[cfg(test)]
    scan_read(bound - at);
    let mut parser = Parser::at(bytes, at).rules(rules).limits(limits);
    let Ok(id) = parser.header(&mut ()) else {
        return Named::Neither;
    };
    let Ok(Body::Stream(head)) = parser.body(id, &mut ()) else {
        return Named::Neither;
    };
    match head.dict().get(b"Type").and_then(Object::as_name) {
        Some(b"ObjStm") => Named::ObjStm,
        Some(b"XRef") => Named::XRef,
        _ => Named::Neither,
    }
}

/// How a scan passes over a stream's data ([`scan_from`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass<'a> {
    /// As the policy's scan does ([`pdfium::stream_end`]).
    As(Rules),
    /// Up to the first `endstream` after its `stream` keyword, found as its
    /// bytes are, else to the file's end: the scan this crate made before a
    /// `/Length` or an `endobj` ended a stream's data, which the verified
    /// recovery's scan reads beside its own ([`scan_of`]). But for the data
    /// of each stream that scan passed by its `/Length` over an `endstream`
    /// inside it, from where it starts to where its `/Length` ends, in the
    /// file's order: none of it is read as tokens, and the scan goes on from
    /// its end, as that one did. So at such a stream's `stream` this scan
    /// comes to its first `endstream`, inside the data, and goes on from the
    /// data's end.
    ToEndstream(&'a [(usize, usize)]),
}

/// [`scan_of`] of `file`, each stream's data passed over as `pass` says,
/// without what a second scan adds, its strings that don't close counted
/// before byte `within` where that's given, each read past by `unclosing`
/// where that's made, else made the first time one is met, and, where
/// `pass` is the verified recovery's, each string that closes whose lines
/// start with an `n g obj` ([`Late`]), none of those objects yet taken;
/// whether, under [`Rules::Iso`], it ended a stream's data at its
/// `endobj`, or passed one by its `/Length` over an `endstream` inside it,
/// where the scan before either ended it at the first `endstream`; and,
/// for the second, where each such stream's data starts and its `/Length`
/// ends, in the file's order, which the second scan skips
/// ([`Pass::ToEndstream`]).
fn scan_from(
    file: &[u8],
    limits: parse::Limits,
    pass: Pass,
    within: Option<usize>,
    unclosing: &mut Option<Unclosing>,
) -> (Scan, bool, Vec<(usize, usize)>) {
    let mut objects = Vec::new();
    let mut t = Tokenizer::new(file);
    let mut diverged = false;
    // The two tokens before this one, none for one that's no integer the
    // scan read past (a string's `(`).
    let mut before: [Option<Token>; 2] = [None, None];
    let mut trailers: Vec<(usize, usize)> = Vec::new();
    // The first trailer not yet given the end of its dictionary's bytes,
    // the next string read past giving it.
    let mut open_trailers = 0;
    // Whether the scan reads on past a string that doesn't close, and
    // those it met.
    let resumes = pass != Pass::As(Rules::Pdfium);
    let mut unclosed = Unclosed::default();
    // Where the first string read past is, which a take-back leaves: what
    // the scan finds after it, a scan that read no further doesn't.
    let mut resumed = None;
    // Whether the scan looks at the lines inside each string that closes,
    // and those whose lines start with an `n g obj`.
    let looks = pass == Pass::As(Rules::Iso);
    let mut late = Vec::new();
    // The object whose `obj` was last seen, where its `n` starts, and
    // whether its dictionary names `/ObjStm`, an object stream's, whose
    // members the reading lists once its handler is open, or `/XRef`.
    let mut object: Option<(ObjectId, usize, Named)> = None;
    let mut object_streams = Vec::new();
    let mut xref_streams = Vec::new();
    let mut unended = Vec::new();
    let mut ends = pdfium::Ends::default();
    // The verified scan's streams of an object ended at `endobj` before an
    // `endstream`, in the file's order, and whether the token before was
    // where a pass over a stream's data put the scan, so that an
    // `endstream` there is that stream's.
    let mut ended_at: Vec<EndedAt> = Vec::new();
    let mut after_data = false;
    // The verified scan's streams passed by their `/Length` over an
    // `endstream` inside their data: where that data starts, and where the
    // `/Length` ends it.
    let mut over: Vec<(usize, usize)> = Vec::new();
    loop {
        let at = t.offset();
        // Data the first scan passed by its `/Length` over an `endstream`
        // inside it, which is the stream's (ISO 32000-2, 7.3.8.1): the
        // second scan reads none of it, an embedded document's objects and
        // trailer among it, and goes on from its end as the first did, the
        // data a token that's no integer and in no object's head.
        if let Pass::ToEndstream(skips) = pass
            && let Some(&(start, end)) = skips.get(skips.partition_point(|&(_, end)| end <= at))
            && start <= at
        {
            t = Tokenizer::at(file, end);
            before = [before[1], None];
            object = None;
            continue;
        }
        // A string that doesn't close, where the scan reads on past it: the
        // tokenizer gives the first to the file's end; each after it,
        // which `unclosing` then says, isn't read at all.
        let marked = resumes
            && file.get(at) == Some(&b'(')
            && unclosing.as_ref().is_some_and(|unclosing| unclosing.at(at));
        let next = match marked {
            true => Next::Past(at),
            false => match t.next() {
                None => break,
                Some(token) if matches!(token.kind, Kind::Space | Kind::Comment) => continue,
                Some(token) if token.kind == Kind::LiteralString && !token.closed => {
                    #[cfg(test)]
                    scan_read(token.bytes.len());
                    if resumes {
                        unclosing.get_or_insert_with(|| Unclosing::of(file));
                        Next::Past(token.start)
                    } else {
                        if within.is_none_or(|within| token.start < within) {
                            let id = object.map(|(id, _, _)| id);
                            unclosed.first.get_or_insert((id, token.start));
                        }
                        Next::Token(token)
                    }
                }
                Some(token) => Next::Token(token),
            },
        };
        // Read past, from the byte after its `(`: the bytes it held read as
        // tokens, the `(` taken as a token that's no integer, before them,
        // and as the one after any data passed over before it. The trailers
        // since the last one read past have their dictionaries' bytes end
        // there.
        let token = match next {
            Next::Token(token) => token,
            Next::Past(q) => {
                if within.is_none_or(|within| q < within) {
                    unclosed.add(object.map(|(id, _, _)| id), q);
                }
                resumed.get_or_insert(q);
                for (_, end) in &mut trailers[open_trailers..] {
                    *end = q;
                }
                open_trailers = trailers.len();
                after_data = false;
                before = [before[1], None];
                t = Tokenizer::at(file, q + 1);
                continue;
            }
        };
        // An `endstream` on its own between objects, the first after the
        // data of a stream the scan ended at its `endobj`: the scan was in
        // that data, which ran there, as this crate's scan before ended it.
        // What it found since is taken back, the stream ended there, so that
        // a document embedded in it doesn't stand over the file's own
        // objects. One inside an object whose `n g obj` the scan found and
        // whose `stream` it didn't is that object's.
        let passed_to = std::mem::take(&mut after_data);
        let between = object.is_none();
        if !ended_at.is_empty() && !passed_to && between && token.kind == Kind::Keyword {
            if let Some(i) = ended_at.iter().position(|e| e.endstream == token.start) {
                let back = ended_at[i];
                objects.truncate(back.objects);
                object_streams.truncate(back.object_streams);
                xref_streams.truncate(back.xref_streams);
                trailers.truncate(back.trailers);
                open_trailers = open_trailers.min(trailers.len());
                unended.truncate(back.unended);
                unclosed = back.unclosed;
                late.truncate(back.late);
                // Nothing since was passed by its `/Length` over an
                // `endstream`: that `endstream`, past this data's start,
                // would come no earlier than this one, the first after it,
                // and the scan, past it, wouldn't be here.
                debug_assert_eq!(over.len(), back.over, "taken back past data passed over");
                over.truncate(back.over);
                diverged = back.diverged;
                ended_at.truncate(i);
                object = None;
                before = [None, Some(token)];
                continue;
            }
            ended_at.retain(|e| e.endstream > token.start);
        }
        // A string that closes, which may have closed late, at a later
        // string's `)` or one in a stream's data: the objects whose `n g
        // obj` starts a line inside it, which [`scan_of`] takes where
        // neither scan finds their numbers elsewhere.
        if looks && token.kind == Kind::LiteralString && token.closed {
            let objects = lines_of(file, &token);
            if !objects.is_empty() {
                late.push(Late {
                    id: object.map(|(id, _, _)| id),
                    start: token.start,
                    end: token.end() - 1,
                    objects,
                });
            }
        }
        match token.kind {
            Kind::Keyword if token.bytes == b"obj" => {
                object = None;
                if let [Some(n), Some(g)] = before
                    && n.kind == Kind::Integer
                    && g.kind == Kind::Integer
                    && let (Some(number), Some(generation)) = (
                        n.integer().ok().and_then(|n| u32::try_from(n).ok()),
                        g.integer().ok().and_then(|g| u16::try_from(g).ok()),
                    )
                {
                    let id = ObjectId::new(number, generation);
                    objects.push((id, n.start));
                    object = Some((id, n.start, Named::Neither));
                }
            }
            Kind::Name if is_name(token.bytes, b"ObjStm") => {
                if let Some((_, _, named)) = &mut object {
                    *named = Named::ObjStm;
                }
            }
            Kind::Name if is_name(token.bytes, b"XRef") => {
                if let Some((_, _, named @ Named::Neither)) = &mut object {
                    *named = Named::XRef;
                }
            }
            Kind::Keyword if token.bytes == b"endobj" => object = None,
            Kind::Keyword if token.bytes == b"stream" => {
                let start = object.map(|(id, at, _)| (id, at));
                match object.take() {
                    Some((id, at, Named::ObjStm)) => object_streams.push((id.number, at)),
                    Some((_, at, Named::XRef)) => xref_streams.push(at),
                    _ => {}
                }
                let rules = match pass {
                    Pass::As(rules) => rules,
                    Pass::ToEndstream(_) => {
                        let end = pdfium::bytes_after(file, token.end(), b"endstream");
                        t = Tokenizer::at(file, end.unwrap_or(file.len()));
                        before = [before[1], Some(token)];
                        continue;
                    }
                };
                if start.is_some() || rules != Rules::Pdfium {
                    let at = start.map(|(_, at)| at);
                    let passed =
                        pdfium::stream_end(file, token.end(), at, limits, rules, &mut ends);
                    let end = match passed.by {
                        Ended::Length | Ended::Endstream => None,
                        Ended::Endobj => Some(Some(passed.end)),
                        Ended::Neither => Some(None),
                    };
                    if rules == Rules::Iso
                        && start.is_some()
                        && let Some(endstream) = passed.endstream
                    {
                        ended_at.push(EndedAt {
                            endstream,
                            objects: objects.len(),
                            object_streams: object_streams.len(),
                            xref_streams: xref_streams.len(),
                            trailers: trailers.len(),
                            unended: unended.len(),
                            unclosed,
                            late: late.len(),
                            over: over.len(),
                            diverged,
                        });
                    }
                    if rules == Rules::Iso && passed.over {
                        over.push((passed.start, passed.end));
                    }
                    if let Some(end) = end {
                        unended.push(Unended {
                            id: start.map(|(id, _)| id),
                            offset: at,
                            start: passed.start,
                            end,
                        });
                    }
                    diverged |= rules == Rules::Iso && (passed.by == Ended::Endobj || passed.over);
                    after_data = passed.by != Ended::Endobj;
                    t = Tokenizer::at(file, passed.end);
                }
            }
            Kind::Keyword if token.bytes == b"trailer" => trailers.push((token.end(), file.len())),
            _ => {}
        }
        before = [before[1], Some(token)];
    }
    // An object's `n` comes after any string read past before its `obj`.
    let mut past = Vec::new();
    if let Some(q) = resumed {
        let first = objects.partition_point(|&(_, at)| at < q);
        for (i, &(_, at)) in objects.iter().enumerate().skip(first) {
            let end = objects.get(i + 1).map_or(file.len(), |&(_, next)| next);
            past.push((at, end));
        }
    }
    let scan = Scan {
        objects,
        object_streams,
        trailers,
        xref_streams,
        unended,
        unclosed,
        past,
        late,
    };
    (scan, diverged, over)
}

/// What a scan reads next ([`scan_from`]): a token, or a literal string
/// that doesn't close, which it reads past from just past its `(`, where
/// that `(` is.
enum Next<'a> {
    Token(Token<'a>),
    Past(usize),
}

/// Which name a scanned object's dictionary gives before its `stream`
/// ([`scan_of`]).
#[derive(Clone, Copy)]
enum Named {
    Neither,
    /// `/ObjStm`, which wins over `/XRef`: an object stream's.
    ObjStm,
    XRef,
}

/// Whether a name token's bytes, `/` and the name as written, are the name
/// `name`, its `#xx` escapes read (ISO 32000-2, 7.3.5).
fn is_name(token: &[u8], name: &[u8]) -> bool {
    let Some(written) = token.strip_prefix(b"/") else {
        return false;
    };
    if !written.contains(&b'#') {
        return written == name;
    }
    let mut read = Vec::with_capacity(written.len());
    let mut bytes = written.iter();
    while let Some(&b) = bytes.next() {
        let escaped = (b == b'#')
            .then(|| bytes.as_slice().get(..2))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match escaped {
            Some(byte) => {
                read.push(byte);
                bytes.nth(1);
            }
            None => read.push(b),
        }
    }
    read == name
}

/// Whether `o` is a reference, or holds one, at any depth.
fn holds_reference(o: &Object) -> bool {
    match o.value() {
        Value::Ref(_) => true,
        Value::Array(array) => array.iter().any(holds_reference),
        Value::Dict(dict) => dict.iter().any(|(_, value)| holds_reference(value)),
        _ => false,
    }
}

/// An object stream's header, from its decoded `data`: each object's
/// number and where it starts, from the stream's `/First` (ISO 32000-2,
/// 7.5.7). It's read as far as its `/N` says, and no further than the
/// data holds pairs of integers.
fn object_stream_header(object: &Object, data: &[u8]) -> Result<Vec<(u32, usize)>, Unindexed> {
    let dict = object.as_dict().ok_or(Unindexed::NotAStream)?;
    if dict.get(b"Type").and_then(Object::as_name) != Some(b"ObjStm") {
        return Err(Unindexed::NotAnObjectStream);
    }
    let count = dict
        .get(b"N")
        .and_then(Object::as_integer)
        .and_then(|n| usize::try_from(n).ok());
    let first = dict
        .get(b"First")
        .and_then(Object::as_integer)
        .and_then(|n| usize::try_from(n).ok());
    let (Some(count), Some(first)) = (count, first) else {
        return Err(Unindexed::Counts);
    };
    let mut t = Tokenizer::new(data.get(..first.min(data.len())).unwrap_or_default());
    let mut header = Vec::new();
    while header.len() < count {
        let integer = |t: &mut Tokenizer| {
            t.next_significant()
                .filter(|token| token.kind == Kind::Integer)
                .and_then(|token| token.integer().ok())
        };
        let (Some(number), Some(offset)) = (integer(&mut t), integer(&mut t)) else {
            return Err(Unindexed::Pairs {
                pairs: header.len(),
                count,
            });
        };
        let number = u32::try_from(number).map_err(|_| Unindexed::Number)?;
        let offset = usize::try_from(offset)
            .ok()
            .and_then(|offset| offset.checked_add(first))
            .ok_or(Unindexed::Offset)?;
        header.push((number, offset));
    }
    Ok(header)
}

/// Whether object stream `object`'s header, short of the pairs its `/N`
/// says ([`Unindexed::Pairs`]), is so for its data `data` being cut off at
/// a cap: its `/First` puts the header's end past the cut, and up to the
/// cut it holds integers alone, so the pairs it lacks would be past it.
/// Where its `/First` falls inside the data, or a word that isn't an
/// integer comes before the cut, the header is short in the file itself.
fn header_cut(object: &Object, data: &[u8]) -> bool {
    let first = (object.as_dict())
        .and_then(|dict| dict.get(b"First"))
        .and_then(Object::as_integer)
        .and_then(|n| usize::try_from(n).ok());
    if first.is_none_or(|first| first <= data.len()) {
        return false;
    }
    let mut t = Tokenizer::new(data);
    while let Some(token) = t.next_significant() {
        if token.kind != Kind::Integer {
            return false;
        }
    }
    true
}

/// Whether `o` is a cross-reference stream.
fn is_xref_stream(o: &Object) -> bool {
    matches!(o.value(), Value::Stream(s) if is_xref(&s.dict))
}

/// What the last trailer of a scanned file, `trailer`, a dictionary or a
/// cross-reference stream's, lacks of the document's entries, given from
/// an earlier one's dictionary, `earlier`: each key taken added to `taken`
/// where faults are wanted (`wants`) ([`Fault::Taken`]).
fn take_document_keys(trailer: &mut Object, earlier: &Dict, taken: &mut Vec<Vec<u8>>, wants: bool) {
    let existing = match trailer.value() {
        Value::Dict(dict) => dict,
        Value::Stream(stream) => &stream.dict,
        _ => return,
    };
    let mut to_add: Vec<(&[u8], Entry)> = Vec::new();
    for key in [&b"Root"[..], b"Encrypt", b"ID", b"Info"] {
        if let (false, Some(entry)) = (existing.has(key), earlier.entry(key)) {
            to_add.push((key, entry.clone()));
        }
    }
    if to_add.is_empty() {
        return;
    }
    let last = match trailer.value_mut() {
        Value::Dict(dict) => dict,
        Value::Stream(stream) => &mut stream.dict,
        _ => return,
    };
    for (key, entry) in to_add {
        last.push_entry(entry);
        if wants {
            taken.push(key.to_vec());
        }
    }
}

/// In an encrypted file it opened, object `id`'s strings in plain view
/// decrypted by `handler`, each where it is, but a signature's `/Contents`,
/// which isn't encrypted; where faults are wanted (`wants`), one that
/// doesn't decrypt cleanly said, once an object and a fault, in the order
/// of the faults' words ([`Fault::Strings`]).
fn decrypt_strings(
    handler: &Handler,
    id: ObjectId,
    object: &mut Object,
    wants: bool,
) -> Vec<(Place, Fault)> {
    if ciphertexts(object.value()) == 0 {
        return Vec::new();
    }
    let mut faults: Option<Unclean> = wants.then(BTreeMap::new);
    plaintext(object.decrypt(), id, handler, &mut faults);
    (faults.unwrap_or_default().into_values())
        .map(|(fault, count, at)| (Place::new(Some(id), at), Fault::Strings { count, fault }))
        .collect()
}

/// The faults of strings that didn't decrypt cleanly, by their words: each
/// with how many, and where the first was.
type Unclean = BTreeMap<String, (pdf_crypt::Fault, usize, Option<Span>)>;

/// In an `encrypted` file, the strings in plain view decrypted by
/// `decoder`: the objects holding ciphertext asked of it, and each string
/// replaced by the one where it is in the decoder's object. A string it
/// can't place stays ciphertext, and so does one the decoder can't
/// decrypt, and the reader tells `sink` so.
fn decrypt(
    decoder: Option<&dyn Decode>,
    encrypted: bool,
    objects: &mut BTreeMap<ObjectId, Held>,
    sink: &mut impl Sink<Fault>,
) {
    let Some(decoder) = decoder.filter(|_| encrypted) else {
        return;
    };
    let ids: Vec<ObjectId> = (objects.iter())
        .filter(|(_, o)| o.as_ref().is_ok_and(|(o, _)| ciphertexts(o.value()) > 0))
        .map(|(&id, _)| id)
        .collect();
    if ids.is_empty() {
        return;
    }
    let mut why_not: BTreeMap<String, usize> = BTreeMap::new();
    for (id, plain) in decoder.plaintext(&ids) {
        let Some(Ok((object, _))) = objects.get_mut(&id) else {
            continue;
        };
        match plain {
            Ok(plain) => {
                let left = decrypted(object.decrypt(), &plain);
                if left > 0 {
                    let place = Place::new(Some(id), object.at());
                    sink.fault(place, Fault::Ciphertext { left, id });
                }
            }
            Err(why) => *why_not.entry(why).or_default() += 1,
        }
    }
    for (why, objects) in why_not {
        sink.fault(Place::new(None, None), Fault::Undecrypted { objects, why });
    }
}

/// `handle`'s ciphertext strings, of object `id`, decrypted by `handler`, each
/// where it is; a signature's `/Contents` (a dictionary with `/ByteRange`
/// and a string `/Contents`, of `/Type /Sig`, `/DocTimeStamp` or none)
/// taken as plain, as it isn't encrypted (ISO 32000-2, 7.6.2). Each fault
/// counted in `faults`, with where it was first, where they're counted.
fn plaintext(
    mut handle: pdf_objects::Decrypt<'_>,
    id: ObjectId,
    handler: &Handler,
    faults: &mut Option<Unclean>,
) {
    if let Some((at, result)) = match handle.object().value() {
        Value::String(Str::Encrypted(bytes), _) => Some((
            handle.object().at(),
            handler.decrypt_string(id.into(), bytes),
        )),
        _ => None,
    } {
        match result {
            Ok(plain) => {
                handle.decrypt_string(plain);
            }
            Err(error) => {
                if let Some(faults) = faults {
                    let words = error.fault.to_string();
                    let fault = error.fault;
                    faults.entry(words).or_insert((fault, 0, at)).1 += 1;
                }
                if let Some(plain) = error.data {
                    handle.decrypt_string(plain);
                }
            }
        }
        return;
    }
    if let Some(signature) = handle.object().as_dict().map(crypt::signature) {
        if let Some(entries) = handle.into_dict_entries() {
            for (key, value) in entries {
                match signature && key == b"Contents" {
                    true => plain_strings(value),
                    false => plaintext(value, id, handler, faults),
                }
            }
        }
        return;
    }
    if let Some(items) = handle.into_array() {
        for item in items {
            plaintext(item, id, handler, faults);
        }
    }
}

/// `handle` with each string in it taken as plain, not ciphertext.
fn plain_strings(handle: pdf_objects::Decrypt<'_>) {
    let mut stack = vec![handle];
    while let Some(mut handle) = stack.pop() {
        if handle.mark_string_plain() {
            continue;
        }
        match handle.object().value() {
            Value::Array(_) => {
                if let Some(items) = handle.into_array() {
                    stack.extend(items);
                }
            }
            Value::Dict(_) | Value::Stream(_) => {
                if let Some(entries) = handle.into_dict_entries() {
                    stack.extend(entries.map(|(_, value)| value));
                }
            }
            _ => {}
        }
    }
}

/// How many strings in `value` are ciphertext.
fn ciphertexts(value: &Value) -> usize {
    let entries = |d: &Dict| -> usize {
        d.entries()
            .iter()
            .map(|e| ciphertexts(e.value().value()))
            .sum()
    };
    match value {
        Value::String(Str::Encrypted(_), _) => 1,
        Value::Array(a) => a.iter().map(|o| ciphertexts(o.value())).sum(),
        Value::Dict(d) => entries(d),
        Value::Stream(s) => entries(&s.dict),
        _ => 0,
    }
}

/// `handle`'s ciphertext strings, each replaced by the string where it is in
/// `plain`, the same object as the decoder read it; how many it couldn't
/// place, which stay ciphertext. Of a key written twice, only the last
/// entry has a place in `plain`, as a reader keeps only that.
fn decrypted(mut handle: pdf_objects::Decrypt<'_>, plain: &Object) -> usize {
    // Two dictionaries' entries, or two streams' dictionaries'.
    let entries = |handle: pdf_objects::Decrypt<'_>, p: &Dict| -> usize {
        let mut placed = HashSet::new();
        let Some(iter) = handle.into_dict_entries() else {
            return 0;
        };
        iter.rev()
            .map(|(key, value)| match p.get(key.as_bytes()) {
                Some(p) if placed.insert(key.clone()) => decrypted(value, p),
                _ => ciphertexts(value.object().value()),
            })
            .sum()
    };
    if let (Value::String(Str::Encrypted(_), _), Value::String(Str::Bytes(p), _)) =
        (handle.object().value(), plain.value())
    {
        handle.decrypt_string(p.clone());
        return 0;
    }
    if let (Value::Array(a), Value::Array(p)) = (handle.object().value(), plain.value())
        && a.len() == p.len()
    {
        return handle
            .into_array()
            .into_iter()
            .flatten()
            .zip(p)
            .map(|(a, p)| decrypted(a, p))
            .sum();
    }
    if let (Value::Dict(_), Value::Dict(p)) = (handle.object().value(), plain.value()) {
        return entries(handle, p);
    }
    if let (Value::Stream(_), Value::Stream(p)) = (handle.object().value(), plain.value()) {
        return entries(handle, &p.dict);
    }
    ciphertexts(handle.object().value())
}

/// Whether the cross-reference table's row at `row` is written as ISO
/// 32000-2 7.5.4 writes one, 20 bytes: a 10-digit offset, a space, a
/// 5-digit generation, a space, `n` or `f`, and a two-byte end of line
/// (a space and CR or LF, or CR LF); else what's wrong.
fn row_shape(file: &[u8], row: usize) -> Result<(), RowShape> {
    let b = file.get(row..).unwrap_or_default();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    let fields = digits(0..10)
        && b.get(10) == Some(&b' ')
        && digits(11..16)
        && b.get(16) == Some(&b' ')
        && matches!(b.get(17), Some(b'n' | b'f'));
    if !fields {
        return Err(RowShape::Fields);
    }
    match b.get(18..20) {
        Some(b" \r" | b" \n" | b"\r\n") => Ok(()),
        _ => Err(RowShape::Eol),
    }
}

/// An offset an integer gives.
fn offset_of(o: &Object) -> Option<usize> {
    usize::try_from(o.as_integer()?).ok()
}

/// Whether a linearization holds in `file`, whose header, `%PDF-`, starts
/// at `header` (ISO 32000-2, Annex F): its first object, whole within the
/// 1024 bytes from the header, is a dictionary whose `/Linearized` is 1,
/// the format's version (or a real whose floor is 1, as qpdf reads it),
/// and whose `/L`, a direct integer, is the file's length counted from the
/// header. A first object that doesn't end within those bytes (qpdf asks
/// only that it start there: Annex F has it all within them), a
/// `/Linearized` of another value or type, or an `/L` that's missing,
/// indirect, a real or another length, says it doesn't; and so does a
/// stream's dictionary.
///
/// Its dictionary is read from those bytes and one more, which settles a
/// token that ends at the last of them, so that a large first object costs
/// no more; what follows it, to tell a stream, is read from where it ends.
fn holds_linearization<'f, F: Bytes<'f>>(
    file: F,
    header: usize,
    limits: parse::Limits,
    rules: Rules,
) -> Result<bool, F::Error> {
    let length = file.len() - header;
    let end = header.saturating_add(1025).min(file.len());
    let Some(head) = file.get(header..end)? else {
        return Ok(false);
    };
    let mut parser = (Parser::at(&head, 0).window(header, end == file.len()))
        .rules(rules)
        .limits(limits);
    if parser.header(&mut ()).is_err() {
        return Ok(false);
    };
    // A dictionary that doesn't end within the bytes read runs past the
    // 1024, and so does one the window cuts short.
    let Ok(first) = parser.value(&mut ()) else {
        return Ok(false);
    };
    let within = first
        .at()
        .is_some_and(|at| at.end() <= header.saturating_add(1024));
    let Some(dict) = first.as_dict().filter(|_| within) else {
        return Ok(false);
    };
    let version = match dict.get(b"Linearized").map(Object::value) {
        Some(&Value::Integer(v)) => v == 1,
        Some(&Value::Real(v)) => v.floor() == 1.0,
        _ => false,
    };
    let l = matches!(dict.get(b"L").map(Object::value), Some(&Value::Integer(l)) if usize::try_from(l) == Ok(length));
    if !(version && l) {
        return Ok(false);
    }
    // A stream's dictionary when `stream` follows it.
    let after = parser.offset();
    file.read_from(&mut Cx::new(false), after, 0, |w, _| {
        let next = w.significant(&mut w.tokenizer(after));
        Ok(!next.is_some_and(|token| token.is_keyword(b"stream")))
    })
}

#[cfg(test)]
mod faults;
#[cfg(test)]
mod glue;
#[cfg(test)]
mod header;
#[cfg(test)]
pub(crate) mod lazy;
#[cfg(test)]
pub(crate) mod lengths;
#[cfg(test)]
mod once;
#[cfg(test)]
mod revisions;
#[cfg(test)]
mod rules;
#[cfg(test)]
pub(crate) mod streams;
#[cfg(test)]
mod words;

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;

    use pdf_fixtures::fixture::{self, Body, Xref};
    use pdf_objects::dict;
    use pdf_objects::object::Form;

    use super::*;
    use crate::source::Source;

    /// pdf-tokenizer's `next_significant`, which the reader takes each
    /// token by, passes white-space and comments, and nothing else: a `)`
    /// that closes no string is a token it gives, like any other kind; and
    /// `Token::is_keyword` tells the keyword from a name of the same bytes.
    #[test]
    fn a_significant_token_may_be_junk() {
        let mut t = Tokenizer::new(b" % a comment\n ) startxref /startxref");
        let junk = t.next_significant().unwrap();
        assert_eq!((junk.kind, junk.bytes), (Kind::Junk, &b")"[..]));
        let startxref =
            |token: Option<Token>| token.is_some_and(|token| token.is_keyword(b"startxref"));
        assert!(startxref(t.next_significant()));
        assert!(!startxref(t.next_significant()));
        assert!(!startxref(t.next_significant()));
        assert_eq!(t.next_significant(), None);
    }

    /// Options given passwords print each as pdf-crypt's `Password` does,
    /// without its text, however they're printed.
    #[test]
    fn options_print_no_password() {
        let given = [Password("hunter2"), Password("s3cr3t!")];
        let mut options = Options::DEFAULT;
        options.passwords = &given;
        for shown in [format!("{options:?}"), format!("{options:#?}")] {
            assert!(
                !shown.contains("hunter2") && !shown.contains("s3cr3t!"),
                "{shown}"
            );
            assert_eq!(shown.matches("Password(..)").count(), 2, "{shown}");
        }
        assert!(!format!("{:?}", Options::DEFAULT).contains("Password"));
    }

    /// `document` reads a file under the options it's given: by their
    /// passwords, where it's encrypted, as of their section, and both, each
    /// what `Reading::open` reads whole under them; the empty password alone
    /// given none.
    #[test]
    fn document_reads_by_the_passwords_and_as_of_the_section_its_options_give() {
        let kind = pdf_crypt::writer::Kind::Aes128;
        let first = fixture::encrypted(&settings(kind, b"user"), &to_encrypt(&[]), root());
        let previous = startxref(&first);
        let file = encryption_updated(&first, "/P -4", "/P -4", &[(7, "<< /N 7 >>")]);
        let given = [Password("user")];
        let seven = ObjectId::new(7, 0);
        let cases = [
            (&given[..], None, true, true),
            (&given[..], Some(previous), true, false),
            (&[][..], None, false, true),
            (&[][..], Some(previous), false, false),
        ];
        for (passwords, section, opened, newest) in cases {
            let mut options = Options::DEFAULT;
            options.passwords = passwords;
            options.section = section;
            let doc = document(&file, &options);
            let what = format!("{} passwords, as of {section:?}", passwords.len());
            match opened {
                true => assert!(
                    matches!(
                        doc.encryption,
                        Encryption::Opened {
                            owner: false,
                            by: Some((0, _)),
                            ..
                        }
                    ),
                    "{what}: {:?}",
                    doc.encryption
                ),
                false => assert_eq!(doc.encryption, Encryption::Locked, "{what}"),
            }
            assert_eq!(doc.contains(seven), newest, "{what}");
            assert_eq!(doc.update.is_some(), newest, "{what}");
            let lang = (doc.get(ObjectId::new(1, 0)).ok())
                .and_then(|catalog| catalog.as_dict()?.get(b"Lang")?.as_bytes());
            assert_eq!(lang == Some(&b"en"[..]), opened, "{what}");
            let reading = Reading::open(&file[..], &options).unwrap();
            assert_eq!(reading.into_document().unwrap(), doc, "{what}");
        }
    }

    /// A reading's iterators walk as the adapters they were: its ids, each
    /// in use or in an object stream but object 0's, and its entries,
    /// every one; with a table, a stream, and a file scanned.
    #[test]
    fn a_readings_ids_and_entries_walk_as_they_did() {
        let (stream, _) = compressed(false);
        let scanned = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n\
            2 0 obj\n(two)\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
        let files = [
            fixture::file("1.7", &clean(), root(), Xref::Table),
            fixture::file("1.7", &clean(), root(), Xref::Stream),
            stream,
            scanned.to_vec(),
        ];
        for file in &files {
            let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
            let entries = reading.reader.entries.iter();
            let ids = entries
                .clone()
                .filter_map(|&(n, (generation, entry))| match entry {
                    _ if n == 0 => None,
                    XrefEntry::InUse { .. } => Some(ObjectId::new(n, generation)),
                    XrefEntry::Compressed { .. } => Some(ObjectId::new(n, 0)),
                    _ => None,
                });
            crate::source::tests::walked_alike_forward(reading.ids(), ids);
            let old = entries.map(|&(n, (generation, entry))| (n, generation, entry));
            crate::source::tests::walked_alike_forward(reading.entries(), old);
            assert!(reading.ids().count() > 0);
        }
    }

    /// An object stream a document read whole holds is lent as its data
    /// decoded while its object is as read; put, taken to edit, set unread
    /// or removed, it isn't, and the objects read from it keep their places
    /// in its data, which the document holds still. Another object edited
    /// leaves it lent.
    #[test]
    fn an_object_stream_is_lent_decoded_only_while_its_object_is_as_read() {
        use pdf_objects::{Streams, Why};

        let (file, _) = compressed(false);
        let (objects, _) = objects_2_and_3();
        let container = ObjectId::new(4, 0);
        let read = document(&file, &Options::DEFAULT);
        let lent = Streams::decoded(&read, container, usize::MAX).unwrap();
        assert_eq!(lent, &objects[..]);
        type Edit = fn(&mut Document, ObjectId);
        let edits: [(&str, Edit, Why); 7] = [
            (
                "set",
                |doc, id| {
                    let object = doc.get(id).unwrap().clone();
                    doc.set(id, object);
                },
                Why::Detached,
            ),
            (
                "get_mut",
                |doc, id| {
                    doc.get_mut(id);
                },
                Why::Detached,
            ),
            (
                "get_dict_mut",
                |doc, id| {
                    doc.get_dict_mut(id);
                },
                Why::Detached,
            ),
            (
                "set_unread",
                |doc, id| drop(doc.set_unread(id, Unread::Other("gone".to_string()))),
                Why::Damaged,
            ),
            ("remove", |doc, id| drop(doc.remove(id)), Why::Damaged),
            (
                "insert",
                |doc, id| doc.insert(id.number, Object::null()),
                Why::Damaged,
            ),
            (
                "an object put there again",
                |doc, id| {
                    let object = doc.remove(id).unwrap();
                    doc.set(id, object);
                },
                Why::Detached,
            ),
        ];
        for (name, edit, why) in edits {
            let mut doc = read.clone();
            edit(&mut doc, container);
            let given = Streams::decoded(&doc, container, usize::MAX);
            assert_eq!(given.map_err(|u| u.why), Err(why), "{name}");
            assert_eq!(doc.held(container), Some(&objects[..]), "{name}");
            for id in [ObjectId::new(2, 0), ObjectId::new(3, 0)] {
                let record = doc.record(id);
                assert!(
                    record.is_some_and(|r| r.at.stream() == Some(container)),
                    "{name}"
                );
                assert_eq!(record, read.record(id), "{name}: {id:?}");
            }
        }
        let mut doc = read.clone();
        doc.get_mut(ObjectId::new(2, 0));
        doc.insert(9, 9);
        assert_eq!(Streams::decoded(&doc, container, usize::MAX).unwrap(), lent);
    }

    /// `o` with every place it was written, and every string's form, left
    /// out.
    fn plain(o: &Object) -> Object {
        Object::new(match o.value() {
            Value::String(s, _) => Value::String(s.clone(), None),
            Value::Array(a) => Value::Array(a.iter().map(plain).collect()),
            Value::Dict(d) => Value::Dict(plain_dict(d)),
            Value::Stream(s) => Object::stream(plain_dict(&s.dict)).into_value(),
            other => other.clone(),
        })
    }

    /// [`plain`], with ciphertext as bytes: a value read again outside
    /// its object doesn't know its file is encrypted.
    fn plain_bytes(o: &Object) -> Object {
        let mut o = plain(o);
        o.mark_strings_plain();
        o
    }

    fn plain_dict(d: &Dict) -> Dict {
        let mut plain_d = Dict::new();
        for entry in d.entries() {
            plain_d.push(entry.key(), plain(entry.value()));
        }
        plain_d
    }

    /// Checks that every value in `o`, at every depth, was written where
    /// it says: read again from there, it's itself, there. A stream's
    /// place runs from its dictionary through `endstream`, its data's
    /// inside it; a key's starts with its `/`.
    fn placed(file: &[u8], o: &Object) {
        placed_as(file, o, true);
    }

    /// [`placed`], comparing strings' values when `strings`: an encrypted
    /// file's are plaintext, which their bytes, read again, aren't.
    fn placed_as(file: &[u8], o: &Object, strings: bool) {
        let same = |o: &Object| {
            let mut o = plain_bytes(o);
            if !strings {
                let mut stack = vec![&mut o];
                while let Some(o) = stack.pop() {
                    match o.value_mut() {
                        Value::String(s, _) => *s = Str::bytes(Vec::new()),
                        Value::Array(a) => stack.extend(a.iter_mut()),
                        Value::Dict(d) => {
                            stack.extend(d.entries_mut().map(|entry| entry.value_mut()));
                        }
                        Value::Stream(s) => {
                            stack.extend(s.dict.entries_mut().map(|entry| entry.value_mut()));
                        }
                        _ => {}
                    }
                }
            }
            o
        };
        let at = o
            .at()
            .expect("a value from the file says where it was written");
        let written = &file[at.range()];
        assert!(!written.is_empty(), "a value is a byte or more");
        let (first, last) = (written[0], written[written.len() - 1]);
        assert!(
            !is_white_space(first) && !is_white_space(last),
            "{:?}",
            String::from_utf8_lossy(written)
        );
        let ends =
            |open: &[u8], close: &[u8]| written.starts_with(open) && written.ends_with(close);
        match o.value() {
            Value::Dict(_) | Value::Stream(_) => assert!(written.starts_with(b"<<")),
            Value::Array(_) => assert!(ends(b"[", b"]")),
            Value::Name(_) => assert_eq!(first, b'/'),
            Value::String(_, Some(Form::Literal)) => assert!(ends(b"(", b")")),
            Value::String(_, Some(Form::Hex)) => assert!(ends(b"<", b">")),
            Value::String(_, None) => panic!("a string read from its bytes has its form"),
            Value::Ref(_) => assert_eq!(last, b'R'),
            _ => {}
        }
        // Read again from the file cut at the value's end: a place that
        // ends short leaves it unfinished.
        let cut = &file[..at.end()];
        let again = Parser::at(cut, at.start()).value(&mut ()).unwrap();
        match o.value() {
            Value::Stream(s) => {
                let dict = same(&Object::new(Value::Dict(s.dict.clone())));
                assert_eq!(same(&again), dict);
                assert!(file[at.range()].ends_with(b"endstream"));
                let data = s.data.at().expect("a stream says where its data is");
                assert!(at.start() < data.start() && data.end() < at.end());
            }
            _ => {
                assert_eq!(same(&again), same(o));
                // Read again, it's placed in what it's read from.
                let range = |o: &Object| o.at().map(|at| at.range());
                assert_eq!(
                    range(&again),
                    range(o),
                    "{:?}",
                    String::from_utf8_lossy(&file[at.range()])
                );
            }
        }
        let entries = |d: &Dict| {
            for entry in d.entries() {
                let key_at = entry
                    .key_at()
                    .expect("a key from the file says where it was written");
                assert_eq!(file[key_at.start()], b'/');
                placed_as(file, entry.value(), strings);
            }
        };
        match o.value() {
            Value::Array(a) => a.iter().for_each(|e| placed_as(file, e, strings)),
            Value::Dict(d) => entries(d),
            Value::Stream(s) => entries(&s.dict),
            _ => {}
        }
    }

    fn numbers(n: &[f64]) -> Object {
        n.iter()
            .map(|&n| Object::from(n))
            .collect::<Vec<_>>()
            .into()
    }

    /// A catalog, its page tree, a page with an annotation, and the
    /// annotation's appearance stream; every kind of value somewhere.
    pub(super) fn clean() -> Vec<(u32, Body)> {
        vec![
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) }.into(),
            ),
            (
                2,
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![Object::reference(3)], "Count" => 1 }
                    .into(),
            ),
            (
                3,
                dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "MediaBox" => numbers(&[0.0, 0.0, 612.5, 792.0]),
                    "Annots" => vec![Object::reference(4)],
                }
                .into(),
            ),
            (
                4,
                dict! {
                    "Type" => Object::name("Annot"),
                    "Subtype" => Object::name("Text"),
                    "Rect" => numbers(&[100.0, 100.0, 120.0, 120.0]),
                    "Contents" => Object::text("A (note) é\\"),
                    "NM" => Object::bytes(vec![0, 255, b'\r']),
                    "A#B" => true,
                    "Gone" => Object::null(),
                    "F" => -4,
                    "AP" => dict! { "N" => Object::reference(5) },
                }
                .into(),
            ),
            (
                5,
                Body::stream(dict! { "Subtype" => Object::name("Form") }, b"0 0 m 20 20 l S"),
            ),
        ]
    }

    pub(super) fn root() -> Dict {
        dict! { "Root" => Object::reference(1) }
    }

    #[test]
    fn a_file_reads_as_written_with_every_value_where_it_was_written() {
        for kind in [Xref::Table, Xref::Stream] {
            let file = fixture::file("1.7", &clean(), root(), kind);
            let doc = document(&file, &Options::DEFAULT);
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            assert_eq!(doc.header, Some(Version::new(1, 7)));
            assert_eq!(doc.trailer.unwritten, None);
            assert_eq!(doc.trailer.stream.is_some(), kind == Xref::Stream);
            for (n, body) in clean() {
                let read = doc.get(ObjectId::new(n, 0)).unwrap();
                match body {
                    Body::Object(o) => assert_eq!(plain(read), plain(&o)),
                    Body::Stream(mut d, data) => {
                        let Value::Stream(s) = read.value() else {
                            panic!("{n} 0 R isn't a stream");
                        };
                        d.set("Length", data.len() as i64);
                        assert_eq!(plain_dict(&s.dict), plain_dict(&d));
                        let at = s.data.at().unwrap();
                        assert_eq!(&file[at.range()], &data[..]);
                    }
                }
                placed(&file, read);
            }
            placed(&file, &doc.trailer.object);
            assert!((1..=5).all(|n| doc.ids().contains(&ObjectId::new(n, 0))));
        }
    }

    #[test]
    fn an_indirect_length_is_followed() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog >>"),
                (2, b"<< /Length 3 0 R >>\nstream\r\nabcdef\nendstream"),
                (3, b"6"),
            ],
            "<< /Size 4 /Root 1 0 R >>",
        );
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        let Value::Stream(s) = doc.get(ObjectId::new(2, 0)).unwrap().value() else {
            panic!("not a stream");
        };
        let at = s.data.at().unwrap();
        assert_eq!(&file[at.range()], b"abcdef");
        assert_eq!(
            *s.dict.get(b"Length").unwrap().value(),
            Value::Ref(ObjectId::new(3, 0)),
            "as written"
        );
    }

    /// A `/Length` reference to a number listed at another generation is to
    /// no object (ISO 32000-2, 7.3.10), whatever is written at the entry's
    /// offset, here the very object the reference names: the stream has no
    /// `/Length` that reads, its data found by `endstream`, and said.
    #[test]
    fn a_length_by_reference_to_another_generation_is_none() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog >>"),
                (2, b"<< /Length 3 1 R >>\nstream\r\nabcdef\nendstream"),
                (3, b"6"),
            ],
            "<< /Size 4 /Root 1 0 R >>",
        );
        // Written as 3 1 obj, which the table lists at generation 0.
        let at = find(&file, b"3 0 obj").unwrap();
        let file = [&file[..at], b"3 1 obj", &file[at + 7..]].concat();
        let reading = Reading::open(file.clone(), &Options::DEFAULT).unwrap();
        assert!(reading.entries().any(|(n, g, _)| (n, g) == (3, 0)));
        for doc in [
            document(&file, &Options::DEFAULT),
            Reading::open(file.clone(), &Options::DEFAULT)
                .unwrap()
                .into_document()
                .unwrap(),
        ] {
            let Value::Stream(s) = doc.get(ObjectId::new(2, 0)).unwrap().value() else {
                panic!("not a stream");
            };
            let at = s.data.at().unwrap();
            assert_eq!(&file[at.range()], b"abcdef");
            let length = s.dict.get(b"Length").unwrap();
            assert_eq!(
                *length.value(),
                Value::Ref(ObjectId::new(3, 1)),
                "as written"
            );
            let fault = (
                Place::new(Some(ObjectId::new(2, 0)), length.at()),
                Fault::Length { length: None },
            );
            assert_eq!(doc.faults(), [fault]);
            let record = doc.record(ObjectId::new(2, 0)).unwrap();
            let extent = record.data.unwrap();
            assert!(!extent.declared && extent.indirect_length, "{extent:?}");
        }
    }

    #[test]
    fn a_length_that_misses_endstream_is_said_and_the_data_found_by_it() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog >>"),
                (2, b"<< /Length 99 >>\nstream\nabcdef\nendstream"),
                (3, b"<< >>\rstream\rxy\nendstream"),
                (4, b"<< /Length 2 >>stream\nxy\nendstream"),
            ],
            "<< /Size 5 /Root 1 0 R >>",
        );
        let doc = document(&file, &Options::DEFAULT);
        let messages: Vec<String> = doc.faults().iter().map(|w| w.1.to_string()).collect();
        let messages: Vec<&str> = messages.iter().map(String::as_str).collect();
        assert!(
            messages.contains(&"its /Length, 99, doesn't end at endstream"),
            "{messages:?}"
        );
        assert!(
            messages.contains(&"it has no /Length that reads"),
            "{messages:?}"
        );
        assert!(
            messages.contains(&"a lone CR after `stream`, where ISO 32000-2 wants CR LF or LF"),
            "{messages:?}"
        );
        let data = |n: u32| match doc.get(ObjectId::new(n, 0)).unwrap().value() {
            Value::Stream(s) => {
                let at = s.data.at().unwrap();
                file[at.range()].to_vec()
            }
            _ => panic!("{n} 0 R isn't a stream"),
        };
        assert_eq!(data(2), b"abcdef");
        assert_eq!(data(3), b"xy");
        assert_eq!(data(4), b"xy");
        assert!(
            doc.faults()
                .iter()
                .all(|w| w.0.object.is_some() && w.0.at().is_some())
        );
    }

    /// Where the last `startxref` points, in `file`.
    pub(super) fn startxref(file: &[u8]) -> usize {
        let at = rfind(file, b"startxref").unwrap() + 9;
        let digits: String = (file[at..].iter())
            .skip_while(|b| b.is_ascii_whitespace())
            .take_while(|b| b.is_ascii_digit())
            .map(|&b| b as char)
            .collect();
        digits.parse().unwrap()
    }

    #[test]
    fn an_update_reads_newest_first() {
        let base: Vec<(u32, Body)> = vec![
            (1, dict! { "Type" => Object::name("Catalog") }.into()),
            (2, dict! { "A" => 1 }.into()),
            (3, dict! { "B" => 2 }.into()),
        ];
        let mut file = fixture::file("1.7", &base, root(), Xref::Table);
        let prev = startxref(&file);
        let changed = file.len();
        file.extend_from_slice(b"2 0 obj\n<< /A 9 >>\nendobj\n");
        let xref = file.len();
        file.extend_from_slice(
            format!(
                "xref\n0 1\n0000000000 65535 f \n2 2\n{changed:010} 00000 n \n0000000000 00001 f \n\
                 trailer\n<< /Size 4 /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        let a = doc
            .get(ObjectId::new(2, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"A")
            .unwrap();
        assert_eq!(a.as_integer(), Some(9));
        assert_eq!(
            doc.ids(),
            [ObjectId::new(1, 0), ObjectId::new(2, 0)],
            "3 is freed"
        );
        assert!(doc.get(ObjectId::new(3, 0)).is_err());
        assert!(doc.trailer.dict().has(b"Prev"));

        // The update wrote 2, and freed 3; the revision before it is the
        // file read from the section it follows.
        let update = doc.update.expect("an update");
        assert_eq!(update.objects, BTreeSet::from([ObjectId::new(2, 0)]));
        assert_eq!(update.previous, prev);
        let before = document(
            &file,
            &Options {
                section: Some(update.previous),
                ..Options::DEFAULT
            },
        );
        assert!(before.faults().is_empty(), "{:?}", before.faults());
        assert_eq!(
            before.ids(),
            [
                ObjectId::new(1, 0),
                ObjectId::new(2, 0),
                ObjectId::new(3, 0)
            ]
        );
        let a = before
            .get(ObjectId::new(2, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"A");
        assert_eq!(a.and_then(Object::as_integer), Some(1));
        assert_eq!(before.update, None, "one section");
        assert_eq!(
            document(
                &fixture::file("1.7", &base, root(), Xref::Table),
                &Options::DEFAULT
            )
            .update,
            None
        );

        // A linearized file's first section, read first, is written before
        // the one it follows: it isn't an update.
        let mut file = b"%PDF-1.7\n".to_vec();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog >>\nendobj\n");
        let first = file.len();
        let last = first + 120;
        let section = format!(
            "xref\n0 2\n0000000000 65535 f \n{one:010} 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R /Prev {last} >>\n"
        );
        file.extend_from_slice(section.as_bytes());
        file.resize(last, b' ');
        file.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \ntrailer\n<< /Size 2 >>\n");
        file.extend_from_slice(format!("startxref\n{first}\n%%EOF\n").as_bytes());
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert!(doc.get(ObjectId::new(1, 0)).is_ok());
        assert_eq!(doc.update, None);
    }

    /// A linearized file's first section, its catalog in it, and its main
    /// section, after it, which its `/Prev` gives: one revision, written
    /// before the main section's (Annex F). With where its first section
    /// starts, what its `startxref` gives.
    pub(super) fn linearized() -> (Vec<u8>, usize) {
        let mut file = b"%PDF-1.7\n".to_vec();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog >>\nendobj\n");
        let first = file.len();
        let last = first + 120;
        let section = format!(
            "xref\n0 2\n0000000000 65535 f \n{one:010} 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R /Prev {last} >>\n"
        );
        file.extend_from_slice(section.as_bytes());
        file.resize(last, b' ');
        file.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \ntrailer\n<< /Size 2 >>\n");
        file.extend_from_slice(format!("startxref\n{first}\n%%EOF\n").as_bytes());
        (file, first)
    }

    /// `file` with an update appended, writing object `n` and listing it
    /// alone, after the section at `prev`; and where its section starts.
    pub(super) fn updated(mut file: Vec<u8>, n: u32, prev: usize) -> (Vec<u8>, usize) {
        let at = file.len();
        file.extend_from_slice(format!("{n} 0 obj\n<< /N {n} >>\nendobj\n").as_bytes());
        let xref = file.len();
        let size = n + 1;
        file.extend_from_slice(
            format!(
                "xref\n{n} 1\n{at:010} 00000 n \ntrailer\n<< /Size {size} /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        (file, xref)
    }

    /// Each revision, the first first: where its newest section starts,
    /// its trailer, a cross-reference stream's or a table's, and the
    /// numbers its sections list, in use or free, but 0, the first's none;
    /// the last's trailer the document's; a file of one section's, ending
    /// where the file does. A linearized file's two sections are one
    /// revision, and an update after it another; a file scanned has none.
    /// Read as of an earlier section, the revisions up to it; and a reading
    /// on demand, the whole read's.
    #[test]
    fn each_revision_is_kept_with_its_trailer_and_the_numbers_it_lists() {
        // One section.
        let base: Vec<(u32, Body)> = vec![
            (1, dict! { "Type" => Object::name("Catalog") }.into()),
            (2, dict! { "A" => 1 }.into()),
            (3, dict! { "B" => 2 }.into()),
        ];
        let file = fixture::file("1.7", &base, root(), Xref::Table);
        let doc = document(&file, &Options::DEFAULT);
        let one = Revision::new(startxref(&file), doc.trailer.clone(), None);
        let one = one.ending(RevisionEnd::new(file.len() - 1, file.len()).unwrap());
        assert_eq!(doc.revisions, [one]);

        // A cross-reference stream, its stream object 4; then an update
        // that writes 2 and frees 3, its table listing 0 too; then one that
        // writes 5.
        let mut file = fixture::file("1.7", &base, root(), Xref::Stream);
        let first = startxref(&file);
        let changed = file.len();
        file.extend_from_slice(b"2 0 obj\n<< /A 9 >>\nendobj\n");
        let second = file.len();
        file.extend_from_slice(
            format!(
                "xref\n0 1\n0000000000 65535 f \n2 2\n{changed:010} 00000 n \n0000000000 00001 f \n\
                 trailer\n<< /Size 5 /Root 1 0 R /Prev {first} >>\nstartxref\n{second}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let (file, third) = updated(file, 5, second);
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        let ats: Vec<usize> = doc.revisions.iter().map(|r| r.at).collect();
        assert_eq!(ats, [first, second, third]);
        let numbers: Vec<Option<&[u32]>> = (doc.revisions.iter())
            .map(|r| r.numbers.as_deref())
            .collect();
        assert_eq!(numbers, [None, Some(&[2, 3][..]), Some(&[5][..])]);
        let streams: Vec<Option<ObjectId>> =
            (doc.revisions.iter()).map(|r| r.trailer.stream).collect();
        assert_eq!(streams, [Some(ObjectId::new(4, 0)), None, None]);
        let sizes: Vec<Option<i64>> = (doc.revisions.iter())
            .map(|r| r.trailer.dict().get(b"Size").and_then(Object::as_integer))
            .collect();
        assert_eq!(sizes, [Some(5), Some(5), Some(6)]);
        assert_eq!(doc.revisions[2].trailer, doc.trailer);

        // As of an earlier section, the revisions up to it; and on demand,
        // the whole read's, as the document made of it has them.
        assert_eq!(
            document(
                &file,
                &Options {
                    section: Some(second),
                    ..Options::DEFAULT
                }
            )
            .revisions,
            doc.revisions[..2]
        );
        assert_eq!(
            document(
                &file,
                &Options {
                    section: Some(first),
                    ..Options::DEFAULT
                }
            )
            .revisions,
            doc.revisions[..1]
        );
        let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
        assert_eq!(reading.revisions(), &doc.revisions[..]);
        assert_eq!(reading.to_document().unwrap().revisions, doc.revisions);
        assert_eq!(reading.into_document().unwrap().revisions, doc.revisions);

        // The numbers kept no more in all than the entries the reader
        // reads: past them, no revision is kept.
        assert_eq!(read_listing(&file, 4).revisions.len(), 3);
        assert!(read_listing(&file, 3).revisions.is_empty());

        // A linearized file: one revision of two sections, its trailer its
        // first section's, read first; updated, two.
        let (file, first) = linearized();
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.facts.sections, 2);
        assert_eq!(doc.revisions.len(), 1);
        let only = &doc.revisions[0];
        assert_eq!((only.at, &only.numbers), (first, &None));
        assert_eq!(only.trailer, doc.trailer);
        assert!(only.trailer.dict().has(b"Root"));
        let (file, update) = updated(file, 2, first);
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.facts.sections, 3);
        let ats: Vec<usize> = doc.revisions.iter().map(|r| r.at).collect();
        assert_eq!(ats, [first, update]);
        assert_eq!(doc.revisions[0].numbers, None);
        assert_eq!(doc.revisions[1].numbers.as_deref(), Some(&[2][..]));
        assert!(doc.revisions[0].trailer.dict().has(b"Root"));

        // Scanned, as its sections don't read: none.
        let file = fixture::file("1.7", &base, root(), Xref::Table);
        let at = rfind(&file, b"startxref").unwrap();
        let file = [&file[..at], b"startxreF", &file[at + 9..]].concat();
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.trailer.unwritten.is_some());
        assert!(doc.revisions.is_empty());
    }

    #[test]
    fn object_0_is_never_an_object() {
        let mut file = fixture::assembled(
            "1.7",
            &[(1, &b"<< /Type /Catalog >>"[..])],
            "<< /Size 2 /Root 1 0 R >>",
        );
        let xref = startxref(&file);
        let row = xref + b"xref\n0 2\n".len();
        assert_eq!(&file[row..row + 18], b"0000000000 65535 f");
        file[row..row + 18].copy_from_slice(b"0000000009 00000 n");
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(doc.ids(), [ObjectId::new(1, 0)]);
        assert_eq!(doc.faults().len(), 1, "{:?}", doc.faults());
        assert_eq!(doc.faults()[0].1, Fault::ObjectZero);
    }

    #[test]
    fn a_table_row_out_of_range_is_read_as_free_and_the_rest_read() {
        let mut file = fixture::assembled(
            "1.7",
            &[
                (1, &b"<< /Type /Catalog /Pages 3 0 R >>"[..]),
                (2, b"<< /A 1 >>"),
                (3, b"<< /Type /Pages /Kids [] /Count 0 >>"),
            ],
            "<< /Size 4 /Root 1 0 R >>",
        );
        let xref = startxref(&file);
        // Object 2's row, its generation one past the largest.
        let row = xref + b"xref\n0 4\n".len() + 2 * 20;
        assert_eq!(&file[row + 11..row + 16], b"00000");
        file[row + 11..row + 16].copy_from_slice(b"65536");
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(doc.trailer.unwritten, None);
        assert!(doc.get(ObjectId::new(1, 0)).is_ok() && doc.get(ObjectId::new(3, 0)).is_ok());
        assert!(doc.get(ObjectId::new(2, 0)).is_err(), "read as free");
        assert_eq!(doc.faults().len(), 1, "{:?}", doc.faults());
        let warning = &doc.faults()[0];
        assert!(warning.1.to_string().contains("object 2"), "{warning:?}");
        let at = warning.0.at().unwrap();
        let written = &file[at.range()];
        assert_eq!(at.start(), row, "the row");
        assert!(
            written.ends_with(b" 65536 n") && written.len() == 18,
            "{:?}",
            String::from_utf8_lossy(written)
        );
    }

    /// The faults reading `file` gives, each in its words, and where each is.
    fn warned(file: &[u8]) -> Vec<(String, Option<ObjectId>, Option<std::ops::Range<usize>>)> {
        (document(file, &Options::DEFAULT).faults().iter())
            .map(|w| (w.1.to_string(), w.0.object, w.0.at().map(|at| at.range())))
            .collect()
    }

    /// A catalog and an empty page tree, with a table.
    pub(super) fn small() -> Vec<u8> {
        fixture::assembled(
            "1.7",
            &[
                (1, &b"<< /Type /Catalog /Pages 2 0 R >>"[..]),
                (2, b"<< /Type /Pages /Kids [] /Count 0 >>"),
            ],
            "<< /Size 3 /Root 1 0 R >>",
        )
    }

    #[test]
    fn a_tables_rows_not_twenty_bytes_are_said_once_with_the_first() {
        let file = small();
        assert_eq!(warned(&file), []);
        let rows = startxref(&file) + b"xref\n0 3\n".len();
        let with_rows = |row: &dyn Fn(&[u8]) -> Vec<u8>| {
            let table: Vec<u8> = file[rows..rows + 60].chunks(20).flat_map(row).collect();
            [&file[..rows], &table, &file[rows + 60..]].concat()
        };
        // A bare LF, each row 19 bytes, as many writers end them; or CR LF,
        // as ISO 32000-2 allows.
        let lf = with_rows(&|r| [&r[..18], b"\n"].concat());
        let warnings = warned(&lf);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let (message, object, at) = &warnings[0];
        assert_eq!(
            message,
            "3 of the table's 3 rows aren't 20 bytes as ISO 32000-2 7.5.4 writes them, the first object 0's: its end of line isn't a space and CR or LF, or CR LF"
        );
        assert_eq!(
            (*object, at.as_ref().map(|at| at.start)),
            (None, Some(rows))
        );
        assert!(
            document(&lf, &Options::DEFAULT)
                .get(ObjectId::new(2, 0))
                .is_ok(),
            "it reads all the same"
        );
        let crlf = with_rows(&|r| [&r[..18], b"\r\n"].concat());
        assert_eq!(warned(&crlf), []);
        // A row of numbers not as wide as the table's.
        let narrow = with_rows(&|r| match r.ends_with(b" f \n") {
            true => r.to_vec(),
            false => format!(
                "{} 0 n \n",
                String::from_utf8_lossy(&r[..10]).trim_start_matches('0')
            )
            .into_bytes(),
        });
        let warnings = warned(&narrow);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].0.starts_with("2 of the table's 3 rows")
                && warnings[0].0.ends_with(
                    "object 1's: it isn't ten digits, a space, five digits, a space and n or f"
                ),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_file_whose_last_line_isnt_eof_alone_is_said() {
        let file = small();
        assert!(file.ends_with(b"\n%%EOF\n"));
        let end = file.len();
        let without = |cut: usize| file[..end - cut].to_vec();
        // Its end of line, any or none.
        for ok in [
            file.clone(),
            without(1),
            [&file[..end - 1], b"\r\n"].concat(),
        ] {
            assert_eq!(warned(&ok), []);
        }
        // Bytes after it.
        let padded = [&file[..], b"\0\0\0"].concat();
        let said = |file: &[u8]| {
            let warnings = warned(file);
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            let (message, object, at) = warnings.into_iter().next().unwrap();
            assert_eq!(object, None);
            (message, at.unwrap())
        };
        assert_eq!(
            said(&padded),
            (
                "the file goes on for 4 bytes after its last %%EOF".to_string(),
                end - 1..end + 3
            )
        );
        // On a line with something else.
        let joined = [&file[..end - 7], b" %%EOF\n"].concat();
        assert_eq!(
            said(&joined),
            (
                "the file's last %%EOF isn't on a line of its own".to_string(),
                end - 6..end - 1
            )
        );
        // Further from the end than readers look.
        let far = [&file[..], &[b' '; 1100][..]].concat();
        assert_eq!(
            said(&far).0,
            "the file's last %%EOF is 1106 bytes from its end, past the 1024 readers look in"
        );
        // None at all.
        let none = without(6);
        assert_eq!(
            said(&none),
            ("the file has no %%EOF".to_string(), end - 6..end - 6)
        );
        // A previous revision's end isn't the file's: an update's isn't asked.
        let (file, _) = updated_with_padding();
        assert!(
            document(
                &file,
                &Options {
                    section: Some(startxref_of_first(&file)),
                    ..Options::DEFAULT
                }
            )
            .faults()
            .iter()
            .all(|w| !w.1.to_string().contains("%%EOF"))
        );
    }

    /// A file updated incrementally, its first revision's `%%EOF` followed
    /// by more than its end of line; and the first revision's `startxref`.
    pub(super) fn updated_with_padding() -> (Vec<u8>, usize) {
        let mut file = small();
        let first = startxref(&file);
        file.extend_from_slice(b"\0\0");
        let update = file.len();
        file.extend_from_slice(b"3 0 obj\n<< /A 1 >>\nendobj\n");
        let xref = file.len();
        file.extend_from_slice(format!("xref\n3 1\n{update:010} 00000 n \n").as_bytes());
        file.extend_from_slice(
            format!("trailer\n<< /Size 4 /Root 1 0 R /Prev {first} >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        (file, first)
    }

    fn startxref_of_first(file: &[u8]) -> usize {
        let at = find(file, b"startxref").unwrap() + b"startxref\n".len();
        let digits: String = file[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .map(|&b| b as char)
            .collect();
        digits.parse().unwrap()
    }

    #[test]
    fn a_names_stray_hash_or_nul_is_said_where_it_is() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, &b"<< /Type /Catalog /Pages 2 0 R /Ca#zt 1 >>"[..]),
                (
                    2,
                    b"<< /Type /Pages /Kids [] /Count 0 /S /N#00 /T /#4E#41 >>",
                ),
            ],
            "<< /Size 3 /Root 1 0 R >>",
        );
        let doc = document(&file, &Options::DEFAULT);
        let at = |needle: &[u8]| {
            let start = find(&file, needle).unwrap();
            Some(start..start + needle.len())
        };
        assert_eq!(
            warned(&file),
            [
                (
                    "the name /Ca#zt has a # without two hex digits after it, which readers read differently".to_string(),
                    Some(ObjectId::new(1, 0)),
                    at(b"/Ca#zt")
                ),
                (
                    "the name /N#00 has #00, NUL, which a name can't hold, which readers read differently".to_string(),
                    Some(ObjectId::new(2, 0)),
                    at(b"/N#00")
                ),
            ]
        );
        // They read as before: the stray # as itself, #00 as NUL; and a
        // name's well-formed escapes are no fault.
        assert!(
            doc.get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .has(b"Ca#zt")
        );
        let pages = doc.get(ObjectId::new(2, 0)).unwrap().as_dict().unwrap();
        assert_eq!(pages.get(b"S").and_then(Object::as_name), Some(&b"N\0"[..]));
        assert_eq!(pages.get(b"T").and_then(Object::as_name), Some(&b"NA"[..]));
    }

    #[test]
    fn a_file_whose_sections_dont_read_is_scanned() {
        let mut file = fixture::file("1.7", &clean(), root(), Xref::Table);
        let at = rfind(&file, b"startxref").unwrap();
        file.truncate(at);
        file.extend_from_slice(b"startxref\n999999\n%%EOF\n");
        let doc = document(&file, &Options::DEFAULT);
        assert!(
            (doc.trailer.unwritten.as_ref()).is_some_and(|why| why.to_string().contains("999999"))
        );
        assert!(doc.trailer.dict().has(b"Root"));
        for n in 1..=5 {
            placed(&file, doc.get(ObjectId::new(n, 0)).unwrap());
        }

        // A cross-reference stream's file, scanned, has it for its trailer.
        let mut file = fixture::file("1.7", &clean(), root(), Xref::Stream);
        let at = rfind(&file, b"startxref").unwrap();
        file.truncate(at);
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(
            doc.trailer
                .unwritten
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("no startxref")
        );
        assert_eq!(doc.trailer.stream, Some(ObjectId::new(6, 0)));
    }

    #[test]
    fn a_scanned_files_last_trailer_takes_what_it_lacks_from_an_earlier_one() {
        // As a linearized file's: the first page's trailer has /Root and
        // /ID, the last only /Size; and startxref misses.
        let mut file = fixture::file("1.7", &clean(), root(), Xref::Table);
        let at = rfind(&file, b"startxref").unwrap();
        file.truncate(at);
        file.extend_from_slice(b"trailer\n<< /Size 6 /Root 9 0 R >>\ntrailer\n<< /Size 6 >>\nstartxref\n999999\n%%EOF\n");
        let doc = document(&file, &Options::DEFAULT);
        let root = doc
            .trailer
            .dict()
            .get(b"Root")
            .and_then(Object::as_reference);
        // The newest earlier trailer's /Root, said.
        assert_eq!(root, Some(ObjectId::new(9, 0)));
        let message = "the last trailer lacks /Root, which it's given from an earlier one";
        assert!(
            doc.faults().iter().any(|w| w.1.to_string() == message),
            "{:?}",
            doc.faults()
        );
        // Given what it lacks, the merged trailer object no longer matches the
        // bytes written for the last trailer so its span is cleared, while the
        // fault stays placed where the last trailer was written.
        assert_eq!(doc.trailer.object.at(), None);
        let warning = doc.faults().iter().find(|w| w.1.to_string() == message);
        let at = warning.and_then(|w| w.0.at()).expect("fault placed");
        assert_eq!(&file[at.range()], b"<< /Size 6 >>");
    }

    #[test]
    fn a_key_written_twice_is_kept() {
        let file = fixture::assembled(
            "1.7",
            &[(1, b"<< /Type /Catalog /Type /Pages >>")],
            "<< /Size 2 /Root 1 0 R >>",
        );
        let doc = document(&file, &Options::DEFAULT);
        let catalog = doc.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        assert_eq!(catalog.entries().len(), 2);
        assert_eq!(
            catalog.get(b"Type").and_then(Object::as_name),
            Some(&b"Pages"[..])
        );
        let first = catalog.duplicates().next().unwrap();
        assert_eq!(first.value().as_name(), Some(&b"Catalog"[..]));
        let key_at = first.key_at().unwrap();
        assert_eq!(&file[key_at.range()], b"/Type");
    }

    #[test]
    fn an_encrypted_files_strings_are_ciphertext_but_its_encryption_dictionarys() {
        let encrypted = |v: &str| {
            let encrypt = format!("<< /Filter /Standard /V {v} /O (owner) >>");
            let file = fixture::assembled(
                "1.7",
                &[
                    (1, b"<< /Type /Catalog /Lang (en) >>"),
                    (2, encrypt.as_bytes()),
                ],
                "<< /Size 3 /Root 1 0 R /Encrypt 2 0 R /ID [<01> <02>] >>",
            );
            document(&file, &Options::DEFAULT)
        };
        let string = |doc: &Document, n: u32, key: &[u8]| match doc
            .get(ObjectId::new(n, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(key)
            .unwrap()
            .value()
        {
            Value::String(s, _) => s.clone(),
            _ => panic!("not a string"),
        };
        let doc = encrypted("2");
        assert_eq!(string(&doc, 1, b"Lang"), Str::encrypted(b"en"));
        assert_eq!(string(&doc, 2, b"O"), Str::bytes(b"owner"));
        let id = doc.trailer.dict().get(b"ID").unwrap();
        assert!(
            matches!(id.value(), Value::Array(a) if matches!(a[0].value(), Value::String(Str::Bytes(_), _)))
        );
        // A version 4 dictionary without /StrF leaves strings as they are.
        let doc = encrypted("4");
        assert_eq!(string(&doc, 1, b"Lang"), Str::bytes(b"en"));

        // A null /Encrypt, or one that refers to no object, is none.
        for (encrypt, warned) in [("null", false), ("9 0 R", true)] {
            let file = fixture::assembled(
                "1.7",
                &[(1, &b"<< /Type /Catalog /Lang (en) >>"[..])],
                &format!("<< /Size 2 /Root 1 0 R /Encrypt {encrypt} >>"),
            );
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(string(&doc, 1, b"Lang"), Str::bytes(b"en"), "{encrypt}");
            assert_eq!(
                doc.faults().len(),
                usize::from(warned),
                "{:?}",
                doc.faults()
            );
        }

        // A cross-reference stream's strings are plain, read as the
        // trailer or as an object.
        let objects: Vec<(u32, Body)> = vec![
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Lang" => Object::text("en") }.into(),
            ),
            (
                2,
                dict! { "Filter" => Object::name("Standard"), "V" => 2 }.into(),
            ),
        ];
        let trailer = dict! {
            "Root" => Object::reference(1),
            "Encrypt" => Object::reference(2),
            "ID" => vec![Object::bytes(b"01".to_vec())],
        };
        let file = fixture::file("1.7", &objects, trailer, Xref::Stream);
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(string(&doc, 1, b"Lang"), Str::encrypted(b"en"));
        let id = |o: &Object| o.as_dict().unwrap().get(b"ID").unwrap().clone();
        let written = Object::from(vec![Object::bytes(b"01".to_vec())]);
        assert_eq!(plain(&id(&doc.trailer.object)), written);
        assert_eq!(plain(&id(doc.get(ObjectId::new(3, 0)).unwrap())), written);
    }

    #[test]
    fn a_reference_may_be_broken_by_comments_and_lines() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog /Pages 2 % a comment\n 0\r\nR >>"),
                (2, b"<< >>"),
            ],
            "<< /Size 3 /Root 1 0 R >>",
        );
        let doc = document(&file, &Options::DEFAULT);
        let pages = doc
            .get(ObjectId::new(1, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Pages")
            .unwrap();
        assert_eq!(*pages.value(), Value::Ref(ObjectId::new(2, 0)));
        let at = pages.at().unwrap();
        assert_eq!(&file[at.range()], b"2 % a comment\n 0\r\nR");
    }

    #[test]
    fn a_malformed_object_says_why() {
        let deep = format!("{}{}", "[".repeat(300), "]".repeat(300));
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog >>"),
                (2, b"<< /Type /Catalog"),
                (3, b"<< 3 /X >>"),
                (4, b"[1 2"),
                (5, b"<< >> stray"),
                (6, deep.as_bytes()),
                (7, b"(open"),
                (8, b"<< /Pg 18446744073284681740 0 R >>"),
            ],
            "<< /Size 9 /Root 1 0 R >>",
        );
        let doc = document(&file, &Options::DEFAULT);
        let why = |n: u32| {
            doc.get(ObjectId::new(n, 0))
                .err()
                .map(|why| why.to_string())
                .unwrap_or_default()
        };
        assert!(why(2).contains("isn't a name"), "{}", why(2));
        assert!(why(3).contains("isn't a name"), "{}", why(3));
        assert!(why(4).contains("`endobj`"), "{}", why(4));
        assert!(doc.get(ObjectId::new(5, 0)).is_ok());
        assert!(
            doc.faults()
                .iter()
                .any(|w| w.1.to_string() == "5 0 obj has no endobj")
        );
        assert!(why(6).contains("nested deeper"), "{}", why(6));
        assert!(why(7).contains("doesn't end"), "{}", why(7));
        assert!(
            why(8).contains("18446744073284681740 0 R, numbers no object"),
            "{}",
            why(8)
        );

        // An offset at another object.
        let mut file = fixture::file("1.7", &clean(), root(), Xref::Table);
        let one = find(&file, b"1 0 obj").unwrap();
        let two = find(&file, b"2 0 obj").unwrap();
        let row = format!("{two:010} 00000 n");
        let at = find(&file, row.as_bytes()).unwrap();
        file[at..at + 10].copy_from_slice(format!("{one:010}").as_bytes());
        let doc = document(&file, &Options::DEFAULT);
        let why = doc.get(ObjectId::new(2, 0)).unwrap_err().to_string();
        assert!(
            why.contains("holds 1 0 obj, where the cross-references put 2 0 R"),
            "{why}"
        );
    }

    /// Every PDF under `PDF_LINT_CORPUS` read, with how much of each
    /// it read and why not the rest, and a sample of values placed.
    #[test]
    #[ignore = "needs PDF_LINT_CORPUS, a folder of PDF files"]
    fn a_corpus_reads() {
        use std::collections::BTreeMap as Counts;
        use std::path::PathBuf;
        use std::time::Instant;

        let dir = std::env::var_os("PDF_LINT_CORPUS").expect("PDF_LINT_CORPUS names a folder");
        let mut folders = vec![PathBuf::from(dir)];
        let mut files = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                {
                    files.push(path);
                }
            }
        }
        files.sort();
        let class = |why: &str| {
            for (needle, class) in [
                ("in object stream", "in an object stream"),
                ("is compressed", "a compressed cross-reference stream"),
                ("no `n g obj`", "no object at its offset"),
                (
                    "where the cross-references put",
                    "another object at its offset",
                ),
                ("no startxref", "no startxref"),
                ("isn't a name", "a key that isn't a name"),
                ("where a value should be", "a word where a value should be"),
                ("doesn't end", "something that doesn't end"),
                ("no endstream", "no endstream"),
            ] {
                if why.contains(needle) {
                    return class.to_string();
                }
            }
            let cut: String = why.chars().take(48).collect();
            format!("other: {cut}")
        };
        let (mut ok, mut bad, mut written) = (0usize, Counts::new(), 0usize);
        let mut unwritten = Counts::new();
        let mut warnings: Counts<String, usize> = Counts::new();
        let mut seconds = 0.0;
        for (i, path) in files.iter().enumerate() {
            let data = std::fs::read(path).unwrap();
            let start = Instant::now();
            let doc = match std::panic::catch_unwind(|| document(&data, &Options::DEFAULT)) {
                Ok(doc) => doc,
                Err(_) => panic!("{} panicked", path.display()),
            };
            seconds += start.elapsed().as_secs_f64();
            match &doc.trailer.unwritten {
                None => written += 1,
                Some(why) => *unwritten.entry(class(&why.to_string())).or_insert(0) += 1,
            }
            for (_, object) in doc.objects() {
                ok += 1;
                if i % 50 == 0 {
                    // In the file, or in an object stream's data.
                    let within = match object.at().and_then(|at| at.stream()) {
                        Some(stream) => &doc.decoded[&stream][..],
                        None => &data[..],
                    };
                    let encrypted = doc.trailer.dict().has(b"Encrypt");
                    placed_as(within, object, !encrypted);
                }
            }
            for (_, why) in doc.unread() {
                *bad.entry(class(&why.to_string())).or_insert(0usize) += 1;
            }
            for w in doc.faults() {
                let cut: String = (w.1.to_string())
                    .chars()
                    .filter(|c| !c.is_ascii_digit())
                    .take(60)
                    .collect();
                *warnings.entry(cut).or_insert(0) += 1;
            }
        }
        println!(
            "{} files in {seconds:.1} s: {written} with their sections read",
            files.len()
        );
        for (why, n) in &unwritten {
            println!("  scanned, {why}: {n}");
        }
        println!("objects read: {ok}");
        for (why, n) in &bad {
            println!("  not read, {why}: {n}");
        }
        let mut warnings: Vec<_> = warnings.into_iter().collect();
        warnings.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        for (message, n) in warnings.iter().take(12) {
            println!("  warning: {message}: {n}");
        }
    }

    /// A cross-reference stream's row, its fields 1, 2 and 1 bytes wide.
    pub(super) fn xref_row(kind: u8, field: usize, index: u8) -> [u8; 4] {
        let [high, low] = (field as u16).to_be_bytes();
        [kind, high, low, index]
    }

    /// Objects 2 and 3, the page tree and its page, as an object stream
    /// holds them, and where the first begins (`/First`).
    pub(super) fn objects_2_and_3() -> (Vec<u8>, usize) {
        let pages: &[u8] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Mine (plain) >>";
        let page: &[u8] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> >>";
        let header = format!("2 0 3 {} ", pages.len() + 1);
        let first = header.len();
        let mut objects = header.into_bytes();
        objects.extend_from_slice(pages);
        objects.push(b' ');
        objects.extend_from_slice(page);
        (objects, first)
    }

    /// A file whose cross-reference stream and object stream are both
    /// compressed: objects 2 and 3 are in object stream 4, and the
    /// cross-reference stream is 5. With `encrypted`, the trailer says the
    /// file is, and the object stream's data is junk a decoder replaces,
    /// as given.
    pub(crate) fn compressed(encrypted: bool) -> (Vec<u8>, BTreeMap<ObjectId, Vec<u8>>) {
        let (file, mut decoded) = streams(encrypted, true, b"", None);
        decoded.remove(&ObjectId::new(5, 0));
        if !encrypted {
            decoded.clear();
        }
        (file, decoded)
    }

    /// [`compressed`]'s file with both streams' data junk, which only a
    /// decoder asked for every stream ([`read_through`]) decodes, as given.
    pub(super) fn junk(encrypted: bool) -> (Vec<u8>, BTreeMap<ObjectId, Vec<u8>>) {
        streams(encrypted, false, b"", None)
    }

    /// The file [`compressed`] and [`junk`] write, its streams' data zlib
    /// data when `real` (but an encrypted file's object stream), else
    /// junk, the cross-reference stream's rows followed by `past`, and
    /// with `png`, PNG-predicted (by none) in rows of that many columns,
    /// the last filled out with zeros; and what each decodes to.
    pub(super) fn streams(
        encrypted: bool,
        real: bool,
        past: &[u8],
        png: Option<usize>,
    ) -> (Vec<u8>, BTreeMap<ObjectId, Vec<u8>>) {
        let (objects, first) = objects_2_and_3();
        let mut file = b"%PDF-1.7\n".to_vec();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Lang (en) >>\nendobj\n");
        let four = file.len();
        let data = match real && !encrypted {
            true => fixture::zlib(&objects),
            false => b"OBJS".to_vec(),
        };
        file.extend_from_slice(
            format!("4 0 obj\n<< /Type /ObjStm /N 2 /First {first} /Filter /FlateDecode /Length {} >>\nstream\n", data.len())
                .as_bytes(),
        );
        file.extend_from_slice(&data);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let five = file.len();
        let encrypt = if encrypted {
            " /Encrypt << /Filter /Standard /V 2 >>"
        } else {
            ""
        };
        let rows = [
            xref_row(0, 0, 255),
            xref_row(1, one, 0),
            xref_row(2, 4, 0),
            xref_row(2, 4, 1),
            xref_row(1, four, 0),
            xref_row(1, five, 0),
        ]
        .concat();
        let mut written = [&rows[..], past].concat();
        let parms = match png {
            Some(columns) => {
                written.resize(written.len().div_ceil(columns) * columns, 0);
                written = (written.chunks(columns))
                    .flat_map(|row| [&[0][..], row].concat())
                    .collect();
                format!(" /DecodeParms << /Predictor 12 /Columns {columns} >>")
            }
            None => String::new(),
        };
        let data = match real {
            true => fixture::zlib(&written),
            false => b"JUNK".to_vec(),
        };
        file.extend_from_slice(
            format!("5 0 obj\n<< /Type /XRef /Size 6 /W [1 2 1] /Root 1 0 R{encrypt} /Filter /FlateDecode{parms} /Length {} >>\nstream\n", data.len())
                .as_bytes(),
        );
        file.extend_from_slice(&data);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{five}\n%%EOF\n").as_bytes(),
        );
        let decoded = BTreeMap::from([(ObjectId::new(5, 0), rows), (ObjectId::new(4, 0), objects)]);
        (file, decoded)
    }

    /// A file all in plain view but for `encrypted`, which says in the
    /// trailer that the file is: [`compressed`]'s objects, with neither
    /// stream filtered.
    pub(super) fn unfiltered(encrypted: bool) -> Vec<u8> {
        let (objects, _) = objects_2_and_3();
        filtered(encrypted, "", &objects)
    }

    /// [`unfiltered`]'s file, its object stream's dictionary given
    /// `filter`'s entries, and its data `data`.
    pub(crate) fn filtered(encrypted: bool, filter: &str, data: &[u8]) -> Vec<u8> {
        let (_, first) = objects_2_and_3();
        filtered_at(encrypted, filter, first, data)
    }

    /// [`filtered`]'s file, its object stream's header ending at `first`.
    pub(crate) fn filtered_at(encrypted: bool, filter: &str, first: usize, data: &[u8]) -> Vec<u8> {
        let mut file = b"%PDF-1.7\n".to_vec();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Lang (en) >>\nendobj\n");
        let four = file.len();
        let length = data.len();
        file.extend_from_slice(
            format!("4 0 obj\n<< /Type /ObjStm /N 2 /First {first}{filter} /Length {length} >>\nstream\n")
                .as_bytes(),
        );
        file.extend_from_slice(data);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let five = file.len();
        let rows = [
            xref_row(0, 0, 255),
            xref_row(1, one, 0),
            xref_row(2, 4, 0),
            xref_row(2, 4, 1),
            xref_row(1, four, 0),
            xref_row(1, five, 0),
        ]
        .concat();
        let encrypt = if encrypted {
            " /Encrypt << /Filter /Standard /V 2 >>"
        } else {
            ""
        };
        file.extend_from_slice(
            format!("5 0 obj\n<< /Type /XRef /Size 6 /W [1 2 1] /Root 1 0 R{encrypt} /Length {} >>\nstream\n", rows.len())
                .as_bytes(),
        );
        file.extend_from_slice(&rows);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{five}\n%%EOF\n").as_bytes(),
        );
        file
    }

    #[test]
    fn an_unfiltered_object_stream_is_read_in_plain_view_unless_the_file_encrypts() {
        // No decoder: what it holds is read as written, and placed in it.
        let file = unfiltered(false);
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.trailer.unwritten, None);
        let pages = doc.get(ObjectId::new(2, 0)).unwrap();
        let at = pages.at().unwrap();
        assert_eq!(at.stream(), Some(ObjectId::new(4, 0)));
        assert_eq!(
            &doc.decoded[&ObjectId::new(4, 0)][at.range()],
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Mine (plain) >>"
        );
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        // A decoder isn't asked for it.
        struct Unasked;
        impl Decode for Unasked {
            fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
                panic!("asked to decode {ids:?}")
            }
        }
        assert!(read_with(&file, &Unasked).get(ObjectId::new(2, 0)).is_ok());
        // In a file that encrypts, its data is ciphertext, which only a
        // decoder decodes.
        let why = document(&unfiltered(true), &Options::DEFAULT)
            .get(ObjectId::new(2, 0))
            .unwrap_err()
            .to_string();
        assert!(why.contains("nothing decodes that"), "{why}");
    }

    #[test]
    fn an_object_stream_decodes_through_each_filter_without_a_decoder() {
        let (objects, _) = objects_2_and_3();
        let hex = |data: &[u8]| {
            let digits: String = data.iter().map(|b| format!("{b:02x} ")).collect();
            format!("{digits}>").into_bytes()
        };
        let cases = [
            (" /Filter /FlateDecode", fixture::zlib(&objects)),
            (" /Filter /Fl", fixture::zlib(&objects)),
            (" /Filter /LZWDecode", fixture::lzw(&objects)),
            (
                " /Filter /LZW /DecodeParms << /EarlyChange 1 >>",
                fixture::lzw(&objects),
            ),
            (" /Filter /ASCIIHexDecode", hex(&objects)),
            (" /Filter /AHx", hex(&objects)),
            (" /Filter /ASCII85Decode", fixture::ascii85(&objects)),
            (" /Filter /A85", fixture::ascii85(&objects)),
            (" /Filter /RunLengthDecode", fixture::run_length(&objects)),
            (" /Filter /RL", fixture::run_length(&objects)),
            (
                " /Filter [/AHx /Fl] /DecodeParms [null null]",
                hex(&fixture::zlib(&objects)),
            ),
            (
                " /Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /Identity >> null]",
                fixture::zlib(&objects),
            ),
            (" /Filter []", objects.clone()),
            (" /Filter null", objects.clone()),
        ];
        struct Unasked;
        impl Decode for Unasked {
            fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
                panic!("asked to decode {ids:?}")
            }
        }
        for (filter, data) in cases {
            let doc = read_with(&filtered(false, filter, &data), &Unasked);
            assert!(doc.faults().is_empty(), "{filter}: {:?}", doc.faults());
            assert_eq!(doc.decoded[&ObjectId::new(4, 0)], objects, "{filter}");
            assert!(
                doc.get(ObjectId::new(2, 0)).is_ok() && doc.get(ObjectId::new(3, 0)).is_ok(),
                "{filter}"
            );
        }
    }

    #[test]
    fn a_streams_faults_are_warnings_on_it_at_their_bytes() {
        let (objects, _) = objects_2_and_3();
        let hex: Vec<u8> = (objects.iter())
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect();
        let warned = |filter: &str, data: &[u8]| {
            let file = filtered(false, filter, data);
            let doc = document(&file, &Options::DEFAULT);
            assert!(
                doc.get(ObjectId::new(2, 0)).is_ok() && doc.get(ObjectId::new(3, 0)).is_ok(),
                "{filter}: what decoded reads"
            );
            let [warning] = doc.faults() else {
                panic!("{filter}: {:?}", doc.faults());
            };
            assert_eq!(warning.0.object, Some(ObjectId::new(4, 0)), "{filter}");
            let at = warning.0.at().unwrap();
            (warning.1.to_string(), file[at.range()].to_vec())
        };
        // A fault with a place in the data as written: its byte.
        let (message, at) = warned(" /Filter /AHx", &[&hex[..], b"zz>"].concat());
        let n = hex.len();
        let expected = format!(
            "its data doesn't decode cleanly through /ASCIIHexDecode: byte 0x7a at {n} isn't one it takes"
        );
        assert_eq!((message, at), (expected, b"z".to_vec()));
        // One without: the data.
        let (message, at) = warned(" /Filter /AHx", &hex);
        let expected =
            "its data doesn't decode cleanly through /ASCIIHexDecode: no end-of-data marker";
        assert_eq!((message.as_str(), at), (expected, hex.clone()));
        // One in a filter after the first, whose input isn't in the file:
        // the data. The checksum's last byte gone, everything decoded.
        let zlib = fixture::zlib(&objects);
        let cut: Vec<u8> = (zlib[..zlib.len() - 1].iter())
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect();
        let data = [&cut[..], b">"].concat();
        let (message, at) = warned(" /Filter [/AHx /Fl]", &data);
        let expected = "its data doesn't decode cleanly through /FlateDecode: the data ends early";
        assert_eq!((message.as_str(), at), (expected, data.clone()));
        // A checksum that doesn't match.
        let mut zlib = zlib;
        *zlib.last_mut().unwrap() ^= 1;
        let (message, _) = warned(" /Filter /FlateDecode", &zlib);
        assert_eq!(
            message,
            "its data doesn't decode cleanly through /FlateDecode: the Adler-32 checksum doesn't match"
        );
        // A cross-reference stream whose data runs past its rows, as data
        // that's not filtered may: no fault, its rows PNG-predicted or not.
        for png in [None, Some(4)] {
            let (file, _) = streams(false, true, &[0; 40], png);
            let doc = document(&file, &Options::DEFAULT);
            assert!(doc.faults().is_empty(), "{png:?}: {:?}", doc.faults());
            assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        }
    }

    #[test]
    fn a_cross_reference_streams_predictor_rows_needn_t_divide_its_rows() {
        // Six rows of four bytes in predictor rows of seven, the last
        // filled out: read whole, with or without data past them.
        for past in [&[][..], &[0; 40]] {
            let (file, _) = streams(false, true, past, Some(7));
            let doc = document(&file, &Options::DEFAULT);
            assert!(doc.faults().is_empty(), "{:?}", doc.faults());
            assert_eq!(doc.trailer.unwritten, None);
            assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        }
    }

    #[test]
    fn objects_past_where_a_fault_cut_an_object_stream_off_dont_read() {
        // Its stored block cut short, inside object 3: object 2 reads.
        let (objects, _) = objects_2_and_3();
        let zlib = fixture::zlib(&objects);
        let cut = &zlib[..zlib.len() - 20];
        let doc = document(
            &filtered(false, " /Filter /FlateDecode", cut),
            &Options::DEFAULT,
        );
        assert!(doc.get(ObjectId::new(2, 0)).is_ok());
        assert!(doc.get(ObjectId::new(3, 0)).is_err());
        let truncated =
            (doc.faults().iter()).any(|w| w.1.to_string().ends_with("the data ends early"));
        assert!(truncated, "{:?}", doc.faults());
    }

    #[test]
    fn a_number_where_a_fault_cut_an_object_stream_off_doesnt_read() {
        // Object 3 is 12345, cut off at 123.
        let objects = b"2 0 3 6 << >>\n12345";
        let zlib = fixture::zlib(objects);
        let cut = &zlib[..zlib.len() - 6];
        let stream = format!(
            "<< /Type /ObjStm /N 2 /First 8 /Filter /FlateDecode /Length {} >>",
            cut.len()
        );
        let mut file = b"%PDF-1.7\n".to_vec();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        let four = file.len();
        file.extend_from_slice(format!("4 0 obj\n{stream}\nstream\n").as_bytes());
        file.extend_from_slice(cut);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let five = file.len();
        let rows = [
            xref_row(0, 0, 255),
            xref_row(1, one, 0),
            xref_row(2, 4, 0),
            xref_row(2, 4, 1),
            xref_row(1, four, 0),
            xref_row(1, five, 0),
        ]
        .concat();
        file.extend_from_slice(
            format!(
                "5 0 obj\n<< /Type /XRef /Size 6 /W [1 2 1] /Root 1 0 R /Length {} >>\nstream\n",
                rows.len()
            )
            .as_bytes(),
        );
        file.extend_from_slice(&rows);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{five}\n%%EOF\n").as_bytes(),
        );
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(doc.decoded[&ObjectId::new(4, 0)], b"2 0 3 6 << >>\n123");
        let why = doc.get(ObjectId::new(3, 0)).unwrap_err().to_string();
        assert!(why.contains("so it may be cut short"), "{why}");
        assert!(doc.get(ObjectId::new(2, 0)).is_ok());
    }

    /// A file whose catalog is 1 and whose object stream 4 holds `data`,
    /// unfiltered, its `/N` `n` and its `/First` `first`, listed by
    /// cross-reference stream 5 with each of `members`, a number and its
    /// index in 4, and every other number free.
    pub(super) fn holding(data: &[u8], n: usize, first: usize, members: &[(u32, u8)]) -> Vec<u8> {
        let mut file = b"%PDF-1.7\n".to_vec();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        let four = file.len();
        let length = data.len();
        file.extend_from_slice(
            format!(
                "4 0 obj\n<< /Type /ObjStm /N {n} /First {first} /Length {length} >>\nstream\n"
            )
            .as_bytes(),
        );
        file.extend_from_slice(data);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let five = file.len();
        let size = members.iter().map(|&(n, _)| n).fold(5, u32::max) + 1;
        let row = |m: u32| match (m, members.iter().find(|&&(n, _)| n == m)) {
            (1, _) => xref_row(1, one, 0),
            (4, _) => xref_row(1, four, 0),
            (5, _) => xref_row(1, five, 0),
            (_, Some(&(_, index))) => xref_row(2, 4, index),
            (0, None) => xref_row(0, 0, 255),
            (_, None) => xref_row(0, 0, 0),
        };
        let rows: Vec<u8> = (0..size).flat_map(row).collect();
        file.extend_from_slice(
            format!(
                "5 0 obj\n<< /Type /XRef /Size {size} /W [1 2 1] /Root 1 0 R /Length {} >>\nstream\n",
                rows.len()
            )
            .as_bytes(),
        );
        file.extend_from_slice(&rows);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{five}\n%%EOF\n").as_bytes(),
        );
        file
    }

    /// The fault that object `n`, at `start` to `end` in object stream
    /// 4's data, starts inside `outer`, at `from` to `to`.
    fn inside(
        n: u32,
        (start, end): (usize, usize),
        outer: u32,
        (from, to): (usize, usize),
    ) -> (Place, Fault) {
        let place = Place::new(
            Some(ObjectId::new(n, 0)),
            Some(Span::new(Some(ObjectId::new(4, 0)), start, end)),
        );
        let fault = Fault::Inside {
            start,
            stream: 4,
            id: ObjectId::new(outer, 0),
            from,
            to,
        };
        (place, fault)
    }

    #[test]
    fn an_object_starting_inside_anothers_bytes_in_an_object_stream_is_said() {
        // Two at one offset: the second said, at its bytes, the first
        // named; each read all the same, after what each told of.
        let file = holding(b"2 0 3 0 << /A#zz 1 >>", 2, 8, &[(2, 0), (3, 1)]);
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(doc.get(ObjectId::new(2, 0)), doc.get(ObjectId::new(3, 0)));
        let (overlap, before) = doc.faults().split_last().unwrap();
        assert_eq!(*overlap, inside(3, (8, 21), 2, (8, 21)));
        let of: Vec<_> = before.iter().map(|w| w.0.object).collect();
        assert_eq!(
            of,
            [Some(ObjectId::new(2, 0)), Some(ObjectId::new(3, 0))],
            "{:?}",
            doc.faults()
        );
        // One inside a member two before it, past the one between: each
        // inside the one reaching furthest.
        let file = holding(b"2 0 3 2 6 6 [ (x) (y) ]", 3, 12, &[(2, 0), (3, 1), (6, 2)]);
        let doc = document(&file, &Options::DEFAULT);
        let said = [
            inside(3, (14, 17), 2, (12, 23)),
            inside(6, (18, 21), 2, (12, 23)),
        ];
        assert_eq!(doc.faults(), said);
        // One that starts where the one before ends isn't inside it; nor
        // is either of two apart whose header gives them out of order.
        for data in [&b"2 0 3 3 [1][2]"[..], b"2 4 3 0 [1] [2]"] {
            let doc = document(&holding(data, 2, 8, &[(2, 0), (3, 1)]), &Options::DEFAULT);
            assert!(doc.get(ObjectId::new(2, 0)).is_ok() && doc.get(ObjectId::new(3, 0)).is_ok());
            assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        }
        // A neighbour no entry lists isn't read, so isn't said; listed, it
        // is.
        let data = b"9 0 2 2 3 6 [ (x) (y) ]";
        let doc = document(&holding(data, 3, 12, &[(2, 1), (3, 2)]), &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        let doc = document(
            &holding(data, 3, 12, &[(9, 0), (2, 1), (3, 2)]),
            &Options::DEFAULT,
        );
        let said = [
            inside(2, (14, 17), 9, (12, 23)),
            inside(3, (18, 21), 9, (12, 23)),
        ];
        assert_eq!(doc.faults(), said);
    }

    /// A reading that reads two objects at one offset of an object stream,
    /// each on a thread of its own, in either order, says the overlap once
    /// it has read both, as the whole read does.
    #[test]
    fn a_reading_says_an_overlap_once_it_has_read_both_as_the_whole_read() {
        let file = holding(b"2 0 3 0 << /A 1 >>", 2, 8, &[(2, 0), (3, 1)]);
        let whole = document(&file, &Options::DEFAULT);
        assert_eq!(whole.faults(), [inside(3, (8, 18), 2, (8, 18))]);
        for (first, second) in [
            (ObjectId::new(2, 0), ObjectId::new(3, 0)),
            (ObjectId::new(3, 0), ObjectId::new(2, 0)),
        ] {
            let reading = Reading::open(file.as_slice(), &Options::DEFAULT).unwrap();
            let get = |id| {
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| assert!(reading.get(id).is_ok()))
                        .join()
                        .unwrap();
                });
            };
            get(first);
            assert!(reading.faults().is_empty(), "{first:?}");
            get(second);
            assert_eq!(reading.faults(), whole.faults(), "{first:?}");
            assert_eq!(reading.to_document().unwrap(), whole, "{first:?}");
            assert_eq!(reading.into_document().unwrap(), whole, "{first:?}");
        }
    }

    #[test]
    fn a_stream_decodes_to_its_limit_and_a_file_to_its_budget() {
        let (file, _) = compressed(false);
        let (objects, _) = objects_2_and_3();
        // The budget is the file's: the cross-reference stream's 24 bytes
        // of rows first, then 40 for the object stream.
        for (stream, budget) in [
            (40, Bounds::DEFAULT.memory),
            (Bounds::DEFAULT.stream_bytes, 24 + 40),
        ] {
            let doc = read_limited(&file, stream, budget);
            assert_eq!(
                doc.decoded[&ObjectId::new(4, 0)],
                objects[..40],
                "{stream} {budget}"
            );
            let over = (doc.faults().iter())
                .any(|w| w.1.to_string().ends_with("its output is over the limit"));
            assert!(over, "{:?}", doc.faults());
            assert!(doc.get(ObjectId::new(3, 0)).is_err());
        }
    }

    #[test]
    fn objects_may_be_numbered_sparsely_but_not_listed_without_end() {
        // Two more objects, numbered 900000 and 900001, in a file of a few
        // hundred bytes (in use at byte 9, where neither is): listed.
        let (file, _) = streams(false, true, &[1, 0, 9, 0, 1, 0, 9, 0], None);
        let from = b"/Size 6 /W";
        let to = b"/Size 6 /Index [0 6 900000 2] /W";
        let at = find(&file, from).unwrap();
        let file = [&file[..at], &to[..], &file[at + from.len()..]].concat();
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        assert!(
            doc.ids().contains(&ObjectId::new(900_000, 0))
                && doc.ids().contains(&ObjectId::new(900_001, 0))
        );
        // Reading no more than six entries, the two aren't, and it says so.
        let doc = read_listing(&file, 6);
        let message = format!(
            "its rows list 2 entries past the first 6, as many as the reader reads of a file of {} bytes, which aren't read",
            file.len()
        );
        assert!(
            doc.faults().iter().any(|w| w.1.to_string() == message),
            "{:?}",
            doc.faults()
        );
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        assert!(!doc.ids().contains(&ObjectId::new(900_000, 0)));
    }

    #[test]
    fn the_revision_before_an_update_decodes_its_streams_itself() {
        let (mut file, _) = compressed(false);
        let five = find(&file, b"5 0 obj").unwrap();
        let one = file.len();
        file.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Lang (fr) >>\nendobj\n");
        let xref = file.len();
        file.extend_from_slice(
            format!("xref\n1 1\n{one:010} 00000 n \ntrailer\n<< /Size 6 /Root 1 0 R /Prev {five} >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        struct Unasked;
        impl Decode for Unasked {
            fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
                panic!("asked to decode {ids:?}")
            }
        }
        let doc = read_with(&file, &Unasked);
        let update = doc.update.clone().expect("an update");
        assert_eq!(update.previous, five);
        let before = document(
            &file,
            &Options {
                section: Some(update.previous),
                ..Options::DEFAULT
            },
        );
        assert!(before.faults().is_empty(), "{:?}", before.faults());
        assert!(before.get(ObjectId::new(2, 0)).is_ok() && before.get(ObjectId::new(3, 0)).is_ok());
    }

    /// A catalog with a language, a page with a note, a signature, and
    /// `extra` strings of the note's object as written, to be encrypted.
    pub(super) fn to_encrypt(extra: &[&[u8]]) -> Vec<(u32, Body)> {
        let mut note = dict! {
            "Type" => Object::name("Annot"),
            "Subtype" => Object::name("Text"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(9), Object::from(9)],
            "Contents" => Object::text("A note"),
        };
        if !extra.is_empty() {
            let raw: Vec<Object> = (extra.iter())
                .map(|b| Object::new(Value::String(Str::encrypted(*b), None)))
                .collect();
            note.set("Raw", raw);
        }
        let signature = dict! {
            "Type" => Object::name("Sig"),
            "Filter" => Object::name("Adobe.PPKLite"),
            "ByteRange" => vec![Object::from(0), Object::from(1), Object::from(2), Object::from(3)],
            "Contents" => Object::new(Value::String(Str::bytes(vec![0x30, 0x82, 0x00, 0x01]), None)),
        };
        vec![
            (1, dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2), "Lang" => Object::text("en") }.into()),
            (2, dict! { "Type" => Object::name("Pages"), "Kids" => vec![Object::reference(3)], "Count" => 1 }.into()),
            (3, dict! { "Type" => Object::name("Page"), "Parent" => Object::reference(2), "Annots" => vec![Object::reference(4)] }.into()),
            (4, note.into()),
            (5, signature.into()),
        ]
    }

    pub(super) fn settings(
        kind: pdf_crypt::writer::Kind,
        user: &'static [u8],
    ) -> pdf_crypt::writer::Settings<'static> {
        pdf_crypt::writer::Settings {
            kind,
            user,
            owner: b"owner",
            p: -4,
            id: b"0123456789abcdef",
            encrypt_metadata: true,
        }
    }

    pub(super) const KINDS: [pdf_crypt::writer::Kind; 5] = [
        pdf_crypt::writer::Kind::Rc4By40,
        pdf_crypt::writer::Kind::Rc4By128,
        pdf_crypt::writer::Kind::Aes128,
        pdf_crypt::writer::Kind::Aes256R5,
        pdf_crypt::writer::Kind::Aes256,
    ];

    #[test]
    fn each_kind_of_encryption_decrypts_its_strings_where_they_are() {
        let root = || dict! { "Root" => Object::reference(1) };
        for kind in KINDS {
            let file = fixture::encrypted(&settings(kind, b"user"), &to_encrypt(&[]), root());
            for (password, owner) in [("user", false), ("owner", true)] {
                let doc = document(
                    &file,
                    &Options {
                        passwords: &[Password(password)],
                        ..Options::DEFAULT
                    },
                );
                let by = Some((0, pdf_crypt::Encoding::Utf8));
                assert_eq!(
                    doc.encryption.as_opened(),
                    Encryption::opened(owner)
                        .by(by)
                        .permitting(pdf_crypt::Permissions::ALL),
                    "{kind:?}"
                );
                assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
                let get = |n: u32, key: &[u8]| {
                    doc.get(ObjectId::new(n, 0))
                        .unwrap()
                        .as_dict()
                        .unwrap()
                        .get(key)
                        .unwrap()
                        .clone()
                };
                let lang = get(1, b"Lang");
                assert_eq!(
                    *lang.value(),
                    Value::String(Str::bytes(b"en"), Some(Form::Literal)),
                    "{kind:?}"
                );
                // Where the string is written, as ciphertext.
                let at = lang.at().unwrap();
                assert!(
                    matches!(file[at.start()], b'(' | b'<')
                        && !file[at.range()].starts_with(b"(en)"),
                    "{kind:?}"
                );
                assert_eq!(
                    *get(4, b"Contents").value(),
                    Value::String(Str::bytes(b"A note"), Some(Form::Literal)),
                    "{kind:?}"
                );
                // A signature's /Contents isn't encrypted, so not decrypted.
                assert_eq!(
                    *get(5, b"Contents").value(),
                    Value::String(
                        Str::bytes(vec![0x30, 0x82, 0x00, 0x01]),
                        Some(Form::Literal)
                    ),
                    "{kind:?}"
                );
            }
        }
    }

    /// A new file's encryption, as the test writer writes it under the
    /// handler and dictionary pdf-crypt creates for a password prepared,
    /// opens by the password as typed, as the owner's (its owner's password
    /// is the user's), its strings decrypted where they are and a
    /// signature's `/Contents` as written: an ASCII password; `pässwörd`,
    /// its own SASLprep form, by its UTF-8; and Ⅸ, set as its SASLprep form,
    /// `IX`, by that form, by `IX` typed too, but not by its UTF-8 as given.
    /// A wrong password, or none, leaves it locked. Under `/EncryptMetadata
    /// false` its metadata stream is in plain view, opened or not.
    #[test]
    fn a_new_files_encryption_opens_by_its_password_as_typed() {
        use chacha20::ChaCha20Rng;
        use pdf_crypt::Encoding;
        use pdf_crypt::rand_core::SeedableRng;

        let root = || dict! { "Root" => Object::reference(1) };
        let created = |typed: &str, encrypt_metadata: bool, objects: &[(u32, Body)]| {
            let password = Password(typed).prepared().unwrap();
            let mut protection = pdf_crypt::Protection::new(&password);
            protection.encrypt_metadata = encrypt_metadata;
            let mut rng = ChaCha20Rng::seed_from_u64(6);
            fixture::created(&protection, objects, root(), &mut rng)
        };
        let cases = [
            ("user", Encoding::Utf8),
            ("p\u{e4}ssw\u{f6}rd", Encoding::Utf8),
            ("\u{2168}", Encoding::Saslprep),
        ];
        for (typed, by) in cases {
            let file = created(typed, true, &to_encrypt(&[]));
            let doc = document(
                &file,
                &Options {
                    passwords: &[Password(typed)],
                    ..Options::DEFAULT
                },
            );
            let opened = Encryption::opened(true)
                .by(Some((0, by)))
                .permitting(pdf_crypt::Permissions::ALL);
            assert_eq!(doc.encryption.as_opened(), opened, "{typed}");
            assert!(doc.faults().is_empty(), "{typed}: {:?}", doc.faults());
            let get = |n: u32, key: &[u8]| {
                let object = doc.get(ObjectId::new(n, 0)).unwrap();
                object.as_dict().unwrap().get(key).unwrap().clone()
            };
            let lang = get(1, b"Lang");
            assert_eq!(
                *lang.value(),
                Value::String(Str::bytes(b"en"), Some(Form::Literal)),
                "{typed}"
            );
            let at = lang.at().unwrap();
            assert!(!file[at.range()].starts_with(b"(en)"), "{typed}");
            assert_eq!(
                *get(4, b"Contents").value(),
                Value::String(Str::bytes(b"A note"), Some(Form::Literal)),
                "{typed}"
            );
            assert_eq!(
                *get(5, b"Contents").value(),
                Value::String(
                    Str::bytes(vec![0x30, 0x82, 0x00, 0x01]),
                    Some(Form::Literal)
                ),
                "{typed}"
            );
            for passwords in [&[][..], &[Password("wrong")][..]] {
                let doc = document(
                    &file,
                    &Options {
                        passwords,
                        ..Options::DEFAULT
                    },
                );
                assert_eq!(doc.encryption, Encryption::Locked, "{typed}");
            }
        }
        let ix = created("\u{2168}", true, &to_encrypt(&[]));
        let doc = document(
            &ix,
            &Options {
                passwords: &[Password("IX")],
                ..Options::DEFAULT
            },
        );
        let by = Some((0, Encoding::Utf8));
        assert_eq!(
            doc.encryption.as_opened(),
            Encryption::opened(true)
                .by(by)
                .permitting(pdf_crypt::Permissions::ALL)
        );
        let locked = Reading::open(&ix[..], &Options::DEFAULT).unwrap();
        let utf8 = [Encoded::verbatim("\u{2168}".as_bytes())];
        let Err((_, why)) = locked.unlock(&utf8) else {
            panic!("Ⅸ's UTF-8 as given opened it")
        };
        assert_eq!(why, pdf_crypt::Refused::Password);
        // Metadata not encrypted.
        let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
        let metadata =
            dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") };
        let objects = [
            (1, dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2), "Metadata" => Object::reference(3) }.into()),
            (2, dict! { "Type" => Object::name("Pages"), "Kids" => vec![], "Count" => 0 }.into()),
            (3, Body::stream(metadata, xmp)),
        ];
        let file = created("user", false, &objects);
        for passwords in [&[][..], &[Password("user")][..]] {
            let doc = document(
                &file,
                &Options {
                    passwords,
                    ..Options::DEFAULT
                },
            );
            let encryption = &doc.encryption;
            assert_eq!(doc.metadata.as_deref(), Some(&xmp[..]), "{encryption:?}");
        }
    }

    /// A new file protected by each combination of passwords opens in the
    /// reader by each as its protection says, its strings decrypted: both
    /// apart, the owner's as the owner's and the user's as the user's; the
    /// user's alone, or both the same, as the owner's; the owner's alone,
    /// by the owner's as the owner's, and by none as the user's, no
    /// password given (`by` none). A wrong password leaves it locked, and
    /// no password does too where there's a user's.
    #[test]
    fn a_new_files_encryption_opens_by_each_password_as_its_protection_says() {
        use chacha20::ChaCha20Rng;
        use pdf_crypt::rand_core::SeedableRng;
        use pdf_crypt::{Encoding, Permissions, Printing, Protection};

        let user = Password("user").prepared().unwrap();
        let owner = Password("owner").prepared().unwrap();
        let low = Permissions::from(Printing::Low) | Permissions::COPY;
        let by = Some((0, Encoding::Utf8));
        // The user's password and the owner's, given or not, the
        // permissions, and what opens it as whose.
        let cases = [
            (
                Some(&user),
                Some(&owner),
                low,
                vec![("owner", true), ("user", false)],
            ),
            (Some(&user), None, Permissions::ALL, vec![("user", true)]),
            (
                Some(&user),
                Some(&user),
                Permissions::ALL,
                vec![("user", true)],
            ),
            (None, Some(&owner), low, vec![("owner", true), ("", false)]),
        ];
        for (u, o, permissions, opens) in cases {
            let mut protection = Protection::DEFAULT;
            protection.user = u;
            protection.owner = o;
            protection.permissions = permissions;
            let mut rng = ChaCha20Rng::seed_from_u64(6);
            let root = dict! { "Root" => Object::reference(1) };
            let file = fixture::created(&protection, &to_encrypt(&[]), root, &mut rng);
            for (typed, owner) in opens {
                let what = format!("{protection:?}: {typed:?}");
                let passwords: &[Password] = match typed {
                    "" => &[],
                    _ => &[Password(typed)],
                };
                let doc = document(
                    &file,
                    &Options {
                        passwords,
                        ..Options::DEFAULT
                    },
                );
                let by = if typed.is_empty() { None } else { by };
                // What it grants a user, whoever opened it: as written,
                // which grants accessibility always.
                let written = permissions | Permissions::ACCESSIBILITY;
                let opened = Encryption::opened(owner).by(by).permitting(written);
                assert_eq!(doc.encryption.as_opened(), opened, "{what}");
                assert!(doc.faults().is_empty(), "{what}: {:?}", doc.faults());
                let object = doc.get(ObjectId::new(4, 0)).unwrap();
                let note = object.as_dict().unwrap().get(b"Contents").unwrap();
                let plain = Value::String(Str::bytes(b"A note"), Some(Form::Literal));
                assert_eq!(*note.value(), plain, "{what}");
                let (_, handler) = read_opened_by(&file, passwords);
                assert_eq!(handler.unwrap().permissions(), written, "{what}");
            }
            let mut locked: Vec<&[Password]> = vec![&[Password("wrong")]];
            if u.is_some() {
                locked.push(&[]);
            }
            for passwords in locked {
                let doc = document(
                    &file,
                    &Options {
                        passwords,
                        ..Options::DEFAULT
                    },
                );
                assert_eq!(doc.encryption, Encryption::Locked, "{protection:?}");
            }
        }
    }

    /// A revision 6 file whose user's password a writer set as SASLprep's
    /// form by Unicode 3.2, the conforming one, or by a later Unicode,
    /// where the two differ, opens by the password as typed, saying which
    /// form did: Corrigendum #4's U+2F874, set as 3.2's U+5F33 or as the
    /// correction's U+5F53; Corrigendum #5's U+1100 U+0300 U+1161 U+0323,
    /// set as 3.2's U+AC00 U+0300 U+0323 or as the later Unicode leaves it,
    /// the text as typed; and 3.2's form composed once, typed, a file set
    /// with it composed again, as both have it. The owner's password is
    /// another, so each opens as the user's, by the one password given.
    #[test]
    fn a_file_set_with_saslprep_by_either_unicode_opens_by_it_saying_which() {
        use pdf_crypt::Encoding::{Saslprep, SaslprepCurrentUnicode, Utf8};

        let kind = pdf_crypt::writer::Kind::Aes256;
        let p1 = "\u{1100}\u{300}\u{1161}\u{323}";
        let once = "\u{AC00}\u{300}\u{323}";
        let cases = [
            ("Password\u{2F874}!", "Password\u{5F33}!", (0, Saslprep)),
            (
                "Password\u{2F874}!",
                "Password\u{5F53}!",
                (0, SaslprepCurrentUnicode),
            ),
            (p1, once, (0, Saslprep)),
            (p1, p1, (0, Utf8)),
            (once, "\u{AC00}\u{323}\u{300}", (0, Saslprep)),
        ];
        for (typed, set, by) in cases {
            let root = dict! { "Root" => Object::reference(1) };
            let file = fixture::encrypted(&settings(kind, set.as_bytes()), &to_encrypt(&[]), root);
            let doc = document(
                &file,
                &Options {
                    passwords: &[Password(typed)],
                    ..Options::DEFAULT
                },
            );
            let opened = Encryption::opened(false)
                .by(Some(by))
                .permitting(pdf_crypt::Permissions::ALL);
            assert_eq!(doc.encryption.as_opened(), opened, "{typed:?} {set:?}");
            assert!(doc.faults().is_empty(), "{typed:?}: {:?}", doc.faults());
        }
        // The two forms of U+2F874 each open only the file set with it.
        let set = "Password\u{5F53}!";
        let root = dict! { "Root" => Object::reference(1) };
        let file = fixture::encrypted(&settings(kind, set.as_bytes()), &to_encrypt(&[]), root);
        let doc = document(
            &file,
            &Options {
                passwords: &[Password("Password\u{5F33}!")],
                ..Options::DEFAULT
            },
        );
        assert_eq!(doc.encryption, Encryption::Locked);
    }

    /// Several passwords: every one's encodings that fit the file's
    /// revision are tried before any one's others, so in a file of revision
    /// 4 whose user's password is `IX`, Ⅸ, which opens it only by its
    /// SASLprep form, which revision 4 doesn't take, opens it alone, but
    /// given before the owner's password, the owner's opens it, by its
    /// UTF-8, which fits; given after it, the same. Two that open it in an
    /// encoding that fits, the first given opens it.
    #[test]
    fn several_passwords_are_tried_in_their_encodings_that_fit_first() {
        use pdf_crypt::Encoding;

        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let file = fixture::encrypted(&settings(kind, b"IX"), &to_encrypt(&[]), root);
        let ix = Password("\u{2168}");
        let (ix_upper, owner) = (Password("IX"), Password("owner"));
        let cases = [
            ("Ⅸ", &[ix][..], false, (0, Encoding::Saslprep)),
            ("Ⅸ, owner", &[ix, owner][..], true, (1, Encoding::Utf8)),
            ("owner, Ⅸ", &[owner, ix][..], true, (0, Encoding::Utf8)),
            (
                "IX, owner",
                &[ix_upper, owner][..],
                false,
                (0, Encoding::Utf8),
            ),
            (
                "owner, IX",
                &[owner, ix_upper][..],
                true,
                (0, Encoding::Utf8),
            ),
        ];
        for (given, passwords, owner, by) in cases {
            let doc = document(
                &file,
                &Options {
                    passwords,
                    ..Options::DEFAULT
                },
            );
            let opened = Encryption::opened(owner)
                .by(Some(by))
                .permitting(pdf_crypt::Permissions::ALL);
            assert_eq!(doc.encryption.as_opened(), opened, "{given}");
            let reading = Reading::open(
                &file[..],
                &Options {
                    passwords,
                    ..Options::DEFAULT
                },
            )
            .unwrap();
            assert_eq!(reading.encryption().as_opened(), opened, "{given}");
            // The same order unlocking, given their encodings at once.
            let locked = Reading::open(&file[..], &Options::DEFAULT).unwrap();
            let encodings: Vec<Encoded> = (passwords.iter()).flat_map(|p| p.encodings()).collect();
            let unlocked = locked.unlock(&encodings).map_err(|(_, why)| why).unwrap();
            let Encryption::Opened {
                owner: by_owner,
                by: Some((i, encoding)),
                permissions: pdf_crypt::Permissions::ALL,
                ..
            } = *unlocked.encryption()
            else {
                panic!("{:?}", unlocked.encryption())
            };
            assert_eq!(by_owner, owner, "{given}");
            assert_eq!(encodings[i].encoding(), encoding, "{given}");
            assert_eq!(encoding, by.1, "{given}");
        }
    }

    /// A decoder that mustn't be asked anything.
    struct Unaskable;

    impl Decode for Unaskable {
        fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
            panic!("asked to decode {ids:?}")
        }

        fn plaintext(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Object, String>> {
            panic!("asked for the plaintext of {ids:?}")
        }
    }

    #[test]
    fn a_decoder_isnt_asked_of_a_file_the_reader_opens_but_when_its_made_to() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes256;
        let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root);
        let doc = read_with(&file, &Unaskable);
        assert_eq!(
            doc.encryption.as_opened(),
            Encryption::opened(false)
                .by(None)
                .permitting(pdf_crypt::Permissions::ALL)
        );
        let decoder = Plain(BTreeMap::new(), std::cell::Cell::new(0));
        read_through(&file, &decoder);
        assert_eq!(decoder.1.get(), 1, "asked for the plaintext");
    }

    #[test]
    fn a_password_that_doesnt_open_it_leaves_it_locked_and_its_strings_ciphertext() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let file = fixture::encrypted(&settings(kind, b"user"), &to_encrypt(&[]), root);
        for passwords in [&[][..], &[Password("wrong")][..]] {
            let doc = document(
                &file,
                &Options {
                    passwords,
                    ..Options::DEFAULT
                },
            );
            assert_eq!(doc.encryption, Encryption::Locked);
            let lang = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Lang")
                .unwrap()
                .clone();
            assert!(matches!(lang.value(), Value::String(Str::Encrypted(_), _)));
        }
    }

    /// Another handler's name, as pdf-crypt quotes it in what it says,
    /// is what pdf-objects' `quote` makes of it: pdf-crypt, which takes no
    /// crate of the family, keeps a copy of its own, and this holds the
    /// copy to it. The name holds a control character and a quotation
    /// mark, and is over 40 bytes with a character across the 40th.
    #[test]
    fn another_handlers_name_is_quoted_as_pdf_objects_quotes_it() {
        let name = [
            &b"\x1b[31m\""[..],
            &[b'n'; 33],
            "\u{e9}".as_bytes(),
            b"1234567890",
        ]
        .concat();
        assert_eq!(name.len(), 51);
        let encrypt = dict! {
            "Filter" => Object::name(name.clone()),
            "V" => 2,
            "R" => 3,
            "O" => Object::bytes([0; 32]),
            "U" => Object::bytes([0; 32]),
            "P" => -4,
        };
        let objects = [
            (
                1,
                Body::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Body::from(
                    dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 0 },
                ),
            ),
            (3, Body::from(encrypt)),
        ];
        let id = Object::bytes(*b"0123456789abcdef");
        let trailer = dict! {
            "Root" => Object::reference(1),
            "Encrypt" => Object::reference(3),
            "ID" => vec![id.clone(), id],
        };
        let file = fixture::file("1.7", &objects, trailer, Xref::Table);
        let doc = document(&file, &Options::DEFAULT);
        let Encryption::Unsupported(Unsupported::Refused(refused)) = &doc.encryption else {
            panic!("{:?}", doc.encryption);
        };
        assert!(
            matches!(refused, pdf_crypt::Refused::OtherHandler { name: n, .. } if *n == name),
            "{refused:?}"
        );
        let quoted = pdf_objects::fault::quote(&name).to_string();
        assert_eq!(quoted, format!(r#"\u{{1b}}[31m\"{}…"#, "n".repeat(33)));
        let said = format!("its security handler is /{quoted}, not /Standard");
        assert_eq!(refused.to_string(), said);
        let told = (doc.faults().iter()).find(|(_, fault)| fault.to_string().contains(&said));
        assert!(told.is_some(), "{:?}", doc.faults());
    }

    /// A cross-reference stream's filter, as its fault says it, is quoted
    /// as pdf-objects quotes a name: escaped as `{:?}` escapes it, and cut
    /// at 40 bytes, marked; a list of filters is said as "filters".
    #[test]
    fn a_written_filter_is_quoted_as_pdf_objects_quotes_it() {
        let name = [&b"\x1b[2J\"\r\n"[..], &[b'n'; 40]].concat();
        let filtered = |filter: Object| Object::from(dict! { "Filter" => filter });
        let said = written_filters(&filtered(Object::name(name.clone())));
        assert_eq!(said, Some(format!("/{}", quote(&name))));
        let quoted = format!(r#"/\u{{1b}}[2J\"\r\n{}…"#, "n".repeat(33));
        assert_eq!(said, Some(quoted));
        let flate = written_filters(&filtered(Object::name("FlateDecode")));
        assert_eq!(flate.as_deref(), Some("/FlateDecode"));
        let listed = filtered(Object::from(vec![Object::name(name)]));
        assert_eq!(written_filters(&listed).as_deref(), Some("filters"));
        assert_eq!(written_filters(&Object::from(dict! {})), None);
    }

    #[test]
    fn a_handler_the_reader_cant_open_leaves_its_strings_ciphertext_and_says_why() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root);
        // Another handler's name, of the same length, so nothing moves.
        let at = find(&file, b"/Standard").unwrap();
        let file = [&file[..at], b"/Standarx", &file[at + 9..]].concat();
        let doc = document(&file, &Options::DEFAULT);
        let why = "its security handler is /Standarx, not /Standard";
        let Encryption::Unsupported(said) = &doc.encryption else {
            panic!("{:?}", doc.encryption);
        };
        assert!(matches!(
            said,
            Unsupported::Refused(pdf_crypt::Refused::OtherHandler { .. })
        ));
        assert_eq!(said.to_string(), why);
        let message = format!(
            "its security handler doesn't open: {why}; its strings stay ciphertext, and its object streams aren't read"
        );
        assert!(
            doc.faults().iter().any(|w| w.1.to_string() == message),
            "{:?}",
            doc.faults()
        );
        let lang = doc
            .get(ObjectId::new(1, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Lang")
            .unwrap()
            .clone();
        assert!(matches!(lang.value(), Value::String(Str::Encrypted(_), _)));
    }

    #[test]
    fn a_file_whose_strings_and_streams_arent_encrypted_reads_whole_without_its_password() {
        // Only embedded files are encrypted (/StmF and /StrF /Identity):
        // its object stream and strings are plain, its password no matter.
        let kind = pdf_crypt::writer::Kind::Aes128;
        let values = pdf_crypt::writer::dictionary(&settings(kind, b"user"));
        let hex = |b: &Option<Vec<u8>>| -> String {
            b.as_ref()
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        let encrypt = format!(
            "/Root 1 0 R /Encrypt << /Filter /Standard /V 4 /R 4 /Length 128 /P -4 /O <{}> /U <{}> \
             /CF << /StdCF << /CFM /AESV2 /AuthEvent /EFOpen >> >> /StmF /Identity /StrF /Identity /EFF /StdCF >> \
             /ID [(0123456789abcdef) (0123456789abcdef)]",
            hex(&values.o),
            hex(&values.u)
        );
        let (objects, _) = objects_2_and_3();
        let file = filtered(false, "", &objects);
        let at = find(&file, b"/Root 1 0 R").unwrap();
        let file = [&file[..at], encrypt.as_bytes(), &file[at + 11..]].concat();
        for passwords in [&[][..], &[Password("wrong")][..]] {
            let doc = document(
                &file,
                &Options {
                    passwords,
                    ..Options::DEFAULT
                },
            );
            assert_eq!(doc.encryption, Encryption::Plain);
            assert!(doc.faults().is_empty(), "{:?}", doc.faults());
            assert_eq!(
                doc.get(ObjectId::new(2, 0)).unwrap().at().unwrap().stream(),
                Some(ObjectId::new(4, 0))
            );
            let lang = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Lang");
            assert_eq!(
                *lang.unwrap().value(),
                Value::String(Str::bytes(b"en"), Some(Form::Literal))
            );
        }
        // Its password opens it all the same.
        let doc = document(
            &file,
            &Options {
                passwords: &[Password("user")],
                ..Options::DEFAULT
            },
        );
        assert_eq!(
            doc.encryption.as_opened(),
            Encryption::opened(false)
                .by(Some((0, pdf_crypt::Encoding::Utf8)))
                .permitting(pdf_crypt::Permissions::ALL)
        );
        // But an object stream whose own crypt filter encrypts it doesn't
        // read without it.
        let file = filtered(
            false,
            " /Filter /Crypt /DecodeParms << /Name /StdCF >>",
            &objects,
        );
        let at = find(&file, b"/Root 1 0 R").unwrap();
        let file = [&file[..at], encrypt.as_bytes(), &file[at + 11..]].concat();
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(doc.encryption, Encryption::Plain);
        let why = pdf_objects::chain(&doc.get(ObjectId::new(2, 0)).unwrap_err()).to_string();
        assert!(
            why.contains("its own /Crypt filter, /StdCF, encrypts it"),
            "{why}"
        );
        // A handler the reader can't open, whose crypt filters encrypt
        // neither strings nor streams: the same.
        let other = encrypt.replace("/Filter /Standard", "/Filter /Adobe.PubSec");
        let file = filtered(false, "", &objects);
        let at = find(&file, b"/Root 1 0 R").unwrap();
        let file = [&file[..at], other.as_bytes(), &file[at + 11..]].concat();
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(doc.encryption, Encryption::Plain);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert!(doc.get(ObjectId::new(2, 0)).is_ok());
    }

    /// `file`, written by [`fixture::encrypted`] with its encryption
    /// dictionary 6 0 R, and an update that writes the dictionary again
    /// with `from` in it made `to`, and `extra` objects.
    pub(super) fn encryption_updated(
        file: &[u8],
        from: &str,
        to: &str,
        extra: &[(u32, &str)],
    ) -> Vec<u8> {
        let start = find(file, b"6 0 obj").unwrap();
        let end = start + find(&file[start..], b"endobj").unwrap();
        let own = String::from_utf8_lossy(&file[start + 7..end]).into_owned();
        assert!(own.contains(from), "{own}");
        let own = own.replacen(from, to, 1);
        let prev = startxref(file);
        let mut file = file.to_vec();
        let mut rows = String::from("xref\n");
        let objects = [&[(6, own.as_str())][..], extra].concat();
        for (n, body) in objects {
            rows.push_str(&format!("{n} 1\n{:010} 00000 n \n", file.len()));
            file.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        let xref = file.len();
        file.extend_from_slice(rows.as_bytes());
        file.extend_from_slice(
            format!(
                "trailer\n<< /Size 10 /Root 1 0 R /Encrypt 6 0 R /ID [(0123456789abcdef) (0123456789abcdef)] /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        file
    }

    #[test]
    fn an_encryption_dictionarys_values_by_reference_decrypt_as_written_in_it() {
        let root = || dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root());
        let filter = "<< /CFM /AESV2 /AuthEvent /DocOpen >>";
        let cases = [
            (
                "/StdCF << /CFM /AESV2 /AuthEvent /DocOpen >>",
                "/StdCF 8 0 R",
                vec![(8, filter)],
            ),
            ("/StrF /StdCF", "/StrF 9 0 R", vec![(9, "/StdCF")]),
        ];
        for (from, to, extra) in cases {
            let file = encryption_updated(&file, from, to, &extra);
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{to}"
            );
            assert!(doc.faults().is_empty(), "{to}: {:?}", doc.faults());
            let lang = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Lang");
            assert_eq!(
                *lang.unwrap().value(),
                Value::String(Str::bytes(b"en"), Some(Form::Literal)),
                "{to}"
            );
            // What its values refer to is its own, not encrypted.
            let (n, _) = extra[0];
            assert!(doc.get(ObjectId::new(n, 0)).is_ok(), "{to}");
        }
    }

    #[test]
    fn what_an_encryption_dictionarys_values_refer_to_is_read_as_written() {
        let root = || dict! { "Root" => Object::reference(1) };
        for kind in KINDS {
            let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root());
            // Its /O, a string, written again by reference to 8 0 R, which
            // holds it as written in the dictionary.
            let o = pdf_crypt::writer::dictionary(&settings(kind, b""))
                .o
                .unwrap();
            let mut written = Vec::new();
            fixture::value(&mut written, &Object::bytes(o.clone()));
            let written = String::from_utf8(written).unwrap();
            let from = format!("/O {written}");
            let file = encryption_updated(&file, &from, "/O 8 0 R", &[(8, &written)]);
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            assert_eq!(
                plain(doc.get(ObjectId::new(8, 0)).unwrap()),
                Object::bytes(o),
                "{kind:?}"
            );
            let lang = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Lang");
            assert_eq!(
                *lang.unwrap().value(),
                Value::String(Str::bytes(b"en"), Some(Form::Literal)),
                "{kind:?}"
            );
        }
    }

    /// How each kind the test writer makes opened, `Encryption::Opened`
    /// says whole: who opened it and by which password, what it grants,
    /// its strings', streams' and embedded files' method (`/EFF` absent, so
    /// as streams), its revision, whether its metadata is encrypted (from
    /// `/V` 4, where `/EncryptMetadata` counts) and that its handler found
    /// nothing wrong: read whole and on demand, with faults kept and off, by
    /// the user's password and the owner's, and unlocked after.
    #[test]
    fn opened_says_how_each_kind_is_encrypted() {
        use pdf_crypt::writer::Kind;
        let root = || dict! { "Root" => Object::reference(1) };
        let kinds = [
            (Kind::Rc4By40, Method::Rc4, 2),
            (Kind::Rc4By128, Method::Rc4, 3),
            (Kind::Aes128, Method::Aes128, 4),
            (Kind::Aes256R5, Method::Aes256, 5),
            (Kind::Aes256, Method::Aes256, 6),
        ];
        for (kind, method, r) in kinds {
            for encrypt_metadata in [true, false] {
                let settings = pdf_crypt::writer::Settings {
                    encrypt_metadata,
                    ..settings(kind, b"user")
                };
                let file = fixture::encrypted(&settings, &to_encrypt(&[]), root());
                let what = format!("{kind:?}, metadata {encrypt_metadata}");
                let said = |owner: bool, by| {
                    Encryption::opened(owner)
                        .by(by)
                        .permitting(pdf_crypt::Permissions::ALL)
                        .encrypting_strings(method.clone())
                        .encrypting_streams(method.clone())
                        .encrypting_files(Some(method.clone()))
                        .of_revision(r)
                        .encrypting_metadata(encrypt_metadata || r < 4)
                };
                for faults in [Faults::Kept, Faults::Off] {
                    for (password, owner) in [("user", false), ("owner", true)] {
                        let given = [Password(password)];
                        let options = Options {
                            passwords: &given,
                            faults,
                            ..Options::DEFAULT
                        };
                        let expected = said(owner, Some((0, pdf_crypt::Encoding::Utf8)));
                        let doc = document(&file, &options);
                        assert_eq!(doc.encryption, expected, "{what}, {password}");
                        let reading = Reading::open(&file[..], &options).unwrap();
                        assert_eq!(*reading.encryption(), expected, "{what}, {password}");
                        let locked = Options {
                            faults,
                            ..Options::DEFAULT
                        };
                        let locked = Reading::open(&file[..], &locked).unwrap();
                        assert_eq!(*locked.encryption(), Encryption::Locked, "{what}");
                        let encoded = [pdf_crypt::Encoded::verbatim(password.as_bytes())];
                        let unlocked = locked.unlock(&encoded).unwrap();
                        let verbatim = said(owner, Some((0, pdf_crypt::Encoding::Verbatim)));
                        assert_eq!(*unlocked.encryption(), verbatim, "{what}, {password}");
                    }
                }
            }
        }
    }

    /// What the handler finds wrong with the encryption dictionary as it
    /// opens a file of revision 6 is on `Encryption::Opened` whatever
    /// faults are looked for: `/P` changed after `/Perms` was sealed, which
    /// `/Perms` then doesn't match, and `/Perms` replaced, which then
    /// doesn't confirm the key `/UE` unwraps to. Where faults are kept, the
    /// reading says each once as a dictionary's fault too, on it; where
    /// they're off, it says none. Read whole and on demand, and unlocked.
    #[test]
    fn the_handlers_faults_are_said_where_faults_are_off() {
        let root = || dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes256;
        let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root());
        // /Perms as written, a string of the encryption dictionary.
        let doc = document(&file, &Options::DEFAULT);
        let encrypt = doc.get(ObjectId::new(6, 0)).unwrap().as_dict().unwrap();
        let at = encrypt.get(b"Perms").unwrap().at().unwrap();
        let perms = String::from_utf8_lossy(&file[at.range()]).into_owned();
        let replaced = "<000102030405060708090a0b0c0d0e0f>";
        let cases = [
            (
                encryption_updated(&file, "/P -4", "/P -8", &[]),
                pdf_crypt::Fault::Perms,
            ),
            (
                encryption_updated(&file, &perms, replaced, &[]),
                pdf_crypt::Fault::Unconfirmed,
            ),
        ];
        for (file, fault) in cases {
            let mut kept = None;
            for faults in [Faults::Kept, Faults::Off] {
                let options = Options {
                    faults,
                    ..Options::DEFAULT
                };
                let doc = document(&file, &options);
                let Encryption::Opened { faults: found, .. } = &doc.encryption else {
                    panic!("{fault:?}: {:?}", doc.encryption)
                };
                assert_eq!(found, std::slice::from_ref(&fault), "{fault:?} {faults:?}");
                let told = Fault::Dictionary {
                    fault: fault.clone(),
                };
                let dictionary: Vec<_> = (doc.faults().iter())
                    .filter(|(_, f)| matches!(f, Fault::Dictionary { .. }))
                    .collect();
                match faults {
                    Faults::Kept => {
                        let on = Place::new(Some(ObjectId::new(6, 0)), None);
                        assert_eq!(dictionary, [&(on, told)], "{fault:?}");
                        kept = Some(doc.encryption.clone());
                    }
                    _ => assert!(doc.faults().is_empty(), "{fault:?}: {:?}", doc.faults()),
                }
                // Whole, kept or off, alike.
                assert_eq!(Some(&doc.encryption), kept.as_ref(), "{fault:?} {faults:?}");
                let reading = Reading::open(&file[..], &options).unwrap();
                assert_eq!(
                    *reading.encryption(),
                    doc.encryption,
                    "{fault:?} {faults:?}"
                );
                let locked = Options {
                    passwords: &[Password("wrong")],
                    ..options
                };
                let locked = Reading::open(&file[..], &locked).unwrap();
                assert_eq!(*locked.encryption(), Encryption::Locked, "{fault:?}");
                let unlocked = locked.unlock(&[pdf_crypt::Encoded::verbatim(b"")]).unwrap();
                let Encryption::Opened { faults: found, .. } = unlocked.encryption() else {
                    panic!("{fault:?}: {:?}", unlocked.encryption())
                };
                assert_eq!(
                    found,
                    std::slice::from_ref(&fault),
                    "{fault:?} {faults:?} unlocked"
                );
            }
        }
    }

    /// The protection a reading gives a new encryption, of a file of each
    /// kind the test writer makes, revisions 2 to 6, opened by its user's
    /// password: the file rewritten whole under it, a user's and an owner's
    /// password set, grants what the file did, but bit 10, which revision 6
    /// sets whatever's asked (revision 2's four bits read as a later
    /// revision has them, each covering its own), and encrypts the metadata
    /// as it did. Of a file not opened, there's none.
    #[test]
    fn a_readings_protection_rewrites_it_granting_no_more() {
        use pdf_crypt::{Changes, Permissions, Printing};
        let root = || dict! { "Root" => Object::reference(1) };
        let withheld = [
            Permissions::NONE,
            Permissions::from(Printing::Low) | Permissions::from(Changes::FillForms),
            Permissions::ALL.without(Permissions::COPY),
            Permissions::ALL.without(Permissions::ACCESSIBILITY),
            Permissions::ALL,
        ];
        let user = pdf_crypt::Password("a user").prepared().unwrap();
        let owner = pdf_crypt::Password("an owner").prepared().unwrap();
        for kind in KINDS {
            for (set, encrypt_metadata) in withheld.iter().zip([true, false].iter().cycle()) {
                let settings = pdf_crypt::writer::Settings {
                    p: set.p(),
                    encrypt_metadata: *encrypt_metadata,
                    ..settings(kind, b"user")
                };
                let what = format!("{kind:?}, {set:?}");
                let file = fixture::encrypted(&settings, &to_encrypt(&[]), root());
                let given = [Password("user")];
                let options = Options {
                    passwords: &given,
                    ..Options::DEFAULT
                };
                let reading = Reading::open(&file[..], &options).unwrap();
                let Encryption::Opened {
                    permissions,
                    encrypts_metadata,
                    revision,
                    ..
                } = reading.encryption().clone()
                else {
                    panic!("{what}: {:?}", reading.encryption())
                };
                assert_eq!(
                    permissions,
                    Permissions::from_p(set.p(), revision),
                    "{what}"
                );
                let mut protection = reading.encryption().protection().unwrap();
                assert_eq!(protection.permissions, permissions, "{what}");
                assert_eq!(protection.encrypt_metadata, encrypts_metadata, "{what}");
                assert!(protection.user.is_none() && protection.owner.is_none());
                protection.user = Some(&user);
                protection.owner = Some(&owner);
                let encryptor = crate::write::Encryptor::create(&protection).unwrap();
                let doc = reading.to_document().unwrap();
                let mut out = Vec::new();
                let options = crate::write::Options::DEFAULT;
                crate::write::document(&mut out, &doc, Some(&encryptor), None, &options)
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                for (typed, as_owner) in [("a user", false), ("an owner", true)] {
                    let given = [Password(typed)];
                    let options = Options {
                        passwords: &given,
                        ..Options::DEFAULT
                    };
                    let back = document(&out, &options);
                    let Encryption::Opened {
                        owner,
                        permissions: granted,
                        revision: 6,
                        encrypts_metadata: encrypts,
                        ..
                    } = back.encryption
                    else {
                        panic!("{what}: {:?}", back.encryption)
                    };
                    assert_eq!(owner, as_owner, "{what}");
                    let accessibility = Permissions::ACCESSIBILITY;
                    assert_eq!(granted, permissions | accessibility, "{what}");
                    assert!(
                        permissions.contains(granted.without(accessibility)),
                        "{what}"
                    );
                    assert_eq!(encrypts, encrypts_metadata, "{what}");
                    // Its encryption dictionary in the old one's place.
                    assert_eq!(back.objects().count(), doc.objects().count(), "{what}");
                }
            }
        }
        let file = fixture::encrypted(&settings(KINDS[0], b"user"), &[], root());
        let locked = Reading::open(&file[..], &Options::DEFAULT).unwrap();
        assert!(locked.encryption().protection().is_none());
        assert!(Encryption::None.protection().is_none());
    }

    /// An `/EFF` by reference to an object that isn't a name, the note:
    /// read for its value from `/V` 4, where it counts, but not the
    /// encryption dictionary's own, as the handler doesn't open by it; so,
    /// whatever the `/V`, the note is decrypted as any object is, and the
    /// writer encrypts it as any object, whole under the file's own
    /// encryption: its string isn't in the clear, and reads back decrypted.
    /// From `/V` 4 it says nothing of how embedded files are encrypted.
    #[test]
    fn what_an_eff_refers_to_is_decrypted_as_any_object() {
        let root = || dict! { "Root" => Object::reference(1) };
        for kind in KINDS {
            let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root());
            let file = encryption_updated(&file, "/P -4", "/EFF 4 0 R /P -4", &[]);
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            let v = pdf_crypt::writer::dictionary(&settings(kind, b"")).v;
            let Encryption::Opened { streams, files, .. } = &doc.encryption else {
                panic!("{kind:?}: {:?}", doc.encryption)
            };
            assert_eq!(
                *files,
                (v < 4).then(|| streams.clone()).flatten(),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            let read = Value::String(Str::bytes(b"A note"), Some(Form::Literal));
            let contents = |doc: &Document| {
                let note = doc.get(ObjectId::new(4, 0)).unwrap().as_dict().unwrap();
                note.get(b"Contents").unwrap().value().clone()
            };
            assert_eq!(contents(&doc), read, "{kind:?}");
            let lang = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Lang");
            assert_eq!(
                *lang.unwrap().value(),
                Value::String(Str::bytes(b"en"), Some(Form::Literal)),
                "{kind:?}"
            );
            // Written whole under its own encryption, the note is encrypted.
            let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
            let encryptor = crate::write::Encryptor::of(&reading).unwrap().unwrap();
            let doc = reading.to_document().unwrap();
            let mut out = Vec::new();
            let written = crate::write::document(
                &mut out,
                &doc,
                Some(&encryptor),
                Some(&reading),
                &crate::write::Options::DEFAULT,
            );
            written.unwrap_or_else(|e| panic!("{kind:?}: {e}"));
            assert!(find(&out, b"A note").is_none(), "{kind:?}");
            let back = document(&out, &Options::DEFAULT);
            assert!(back.faults().is_empty(), "{kind:?}: {:?}", back.faults());
            assert_eq!(contents(&back), read, "{kind:?}");
        }
    }

    #[test]
    fn metadata_not_encrypted_is_in_plain_view_whether_the_file_opens_or_not() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let settings = pdf_crypt::writer::Settings {
            encrypt_metadata: false,
            ..settings(kind, b"user")
        };
        let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
        let metadata =
            dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") };
        let objects = [
            (1, dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2), "Metadata" => Object::reference(3) }.into()),
            (2, dict! { "Type" => Object::name("Pages"), "Kids" => vec![], "Count" => 0 }.into()),
            (3, Body::stream(metadata, xmp)),
        ];
        let file = fixture::encrypted(&settings, &objects, root);
        for passwords in [&[][..], &[Password("user")][..]] {
            let doc = document(
                &file,
                &Options {
                    passwords,
                    ..Options::DEFAULT
                },
            );
            assert_eq!(
                doc.metadata.as_deref(),
                Some(&xmp[..]),
                "{:?}",
                doc.encryption
            );
        }
    }

    #[test]
    fn metadata_not_encrypted_has_its_dictionarys_strings_decrypted_all_the_same() {
        let root = || dict! { "Root" => Object::reference(1) };
        let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
        let metadata = dict! {
            "Type" => Object::name("Metadata"),
            "Subtype" => Object::name("XML"),
            "Mine" => Object::text("about"),
        };
        let objects = [
            (1, dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2), "Metadata" => Object::reference(3) }.into()),
            (2, dict! { "Type" => Object::name("Pages"), "Kids" => vec![], "Count" => 0 }.into()),
            (3, Body::stream(metadata, xmp)),
        ];
        // The kinds of /V 4 and 5, from which /EncryptMetadata counts.
        let kinds = [
            pdf_crypt::writer::Kind::Aes128,
            pdf_crypt::writer::Kind::Aes256R5,
            pdf_crypt::writer::Kind::Aes256,
        ];
        for kind in kinds {
            let settings = pdf_crypt::writer::Settings {
                encrypt_metadata: false,
                ..settings(kind, b"")
            };
            let file = fixture::encrypted(&settings, &objects, root());
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            assert_eq!(doc.metadata.as_deref(), Some(&xmp[..]), "{kind:?}");
            let mine = doc
                .get(ObjectId::new(3, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Mine");
            assert_eq!(
                *mine.unwrap().value(),
                Value::String(Str::bytes(b"about"), Some(Form::Literal)),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn an_encrypted_object_stream_is_decrypted_and_decoded_without_the_decoder() {
        let kind = pdf_crypt::writer::Kind::Aes256;
        let values = pdf_crypt::writer::dictionary(&settings(kind, b"user"));
        let handler =
            Handler::open(&values, b"0123456789abcdef", &[Encoded::verbatim(b"user")]).unwrap();
        let (objects, _) = objects_2_and_3();
        let data = fixture::zlib(&objects);
        let data =
            pdf_crypt::writer::encrypt_stream(&handler, (4, 0), &data, None, [4; 16]).unwrap();
        let hex = |b: &Option<Vec<u8>>| -> String {
            b.as_ref()
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        let encrypt = format!(
            "/Root 1 0 R /Encrypt << /Filter /Standard /V 5 /R 6 /Length 256 /P -4 /O <{}> /U <{}> /OE <{}> /UE <{}> /Perms <{}> \
             /CF << /StdCF << /CFM /AESV3 >> >> /StmF /StdCF /StrF /Identity >> \
             /ID [(0123456789abcdef) (0123456789abcdef)]",
            hex(&values.o),
            hex(&values.u),
            hex(&values.oe),
            hex(&values.ue),
            hex(&values.perms)
        );
        let file = filtered(false, " /Filter /FlateDecode", &data);
        let at = find(&file, b"/Root 1 0 R").unwrap();
        let file = [&file[..at], encrypt.as_bytes(), &file[at + 11..]].concat();
        let doc = read_as(
            &file,
            Some(&Unaskable),
            true,
            &Options {
                passwords: &[Password("user")],
                ..Options::DEFAULT
            },
        );
        assert_eq!(
            doc.encryption.as_opened(),
            Encryption::opened(false)
                .by(Some((0, pdf_crypt::Encoding::Utf8)))
                .permitting(pdf_crypt::Permissions::ALL)
        );
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.decoded[&ObjectId::new(4, 0)], objects);
        assert_eq!(
            doc.get(ObjectId::new(2, 0)).unwrap().at().unwrap().stream(),
            Some(ObjectId::new(4, 0))
        );
    }

    #[test]
    fn an_object_streams_own_crypt_filter_says_how_its_data_decrypts() {
        let kind = pdf_crypt::writer::Kind::Aes256;
        let values = pdf_crypt::writer::dictionary(&settings(kind, b"user"));
        let handler =
            Handler::open(&values, b"0123456789abcdef", &[Encoded::verbatim(b"user")]).unwrap();
        let (objects, _) = objects_2_and_3();
        let plain = fixture::zlib(&objects);
        let encrypted =
            pdf_crypt::writer::encrypt_stream(&handler, (4, 0), &plain, None, [4; 16]).unwrap();
        let hex = |b: &Option<Vec<u8>>| -> String {
            b.as_ref()
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        // Its strings and streams both encrypted, by /StdCF.
        let encrypt = format!(
            "/Root 1 0 R /Encrypt << /Filter /Standard /V 5 /R 6 /Length 256 /P -4 /O <{}> /U <{}> /OE <{}> /UE <{}> /Perms <{}> \
             /CF << /StdCF << /CFM /AESV3 >> >> /StmF /StdCF /StrF /StdCF >> \
             /ID [(0123456789abcdef) (0123456789abcdef)]",
            hex(&values.o),
            hex(&values.u),
            hex(&values.oe),
            hex(&values.ue),
            hex(&values.perms)
        );
        let cases = [
            // No crypt filter of its own: as /StmF says.
            (" /Filter /FlateDecode", &encrypted),
            // Its own, by its name.
            (
                " /Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /StdCF >> null]",
                &encrypted,
            ),
            // Its own, /Identity: not encrypted, though the file's streams
            // are.
            (
                " /Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /Identity >> null]",
                &plain,
            ),
            // Its own, naming none: /Identity.
            (" /Filter [/Crypt /FlateDecode]", &plain),
        ];
        for (filter, data) in cases {
            let mut file = filtered(false, filter, data);
            // The catalog's string, written in plain view, blanked out, so
            // that nothing moves.
            let at = find(&file, b"/Lang (en)").unwrap();
            file[at..at + 10].fill(b' ');
            let at = find(&file, b"/Root 1 0 R").unwrap();
            let file = [&file[..at], encrypt.as_bytes(), &file[at + 11..]].concat();
            let doc = document(
                &file,
                &Options {
                    passwords: &[Password("user")],
                    ..Options::DEFAULT
                },
            );
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(Some((0, pdf_crypt::Encoding::Utf8)))
                    .permitting(pdf_crypt::Permissions::ALL),
                "{filter}"
            );
            assert!(doc.faults().is_empty(), "{filter}: {:?}", doc.faults());
            assert_eq!(doc.decoded[&ObjectId::new(4, 0)], objects, "{filter}");
            // Its objects are read from its decrypted data, their strings
            // as they are there, not decrypted again.
            let pages = doc.get(ObjectId::new(2, 0)).unwrap();
            assert_eq!(
                pages.at().unwrap().stream(),
                Some(ObjectId::new(4, 0)),
                "{filter}"
            );
            let mine = pages.as_dict().unwrap().get(b"Mine");
            assert_eq!(
                *mine.unwrap().value(),
                Value::String(Str::bytes(b"plain"), Some(Form::Literal)),
                "{filter}"
            );
        }
    }

    /// `/Encrypt` and `/ID` for `filtered`'s file, of `kind` (AES-128,
    /// AES-256 or RC4 by 128 bits, its user password `user`), its streams
    /// and strings encrypted as `stm_f` and `str_f` say where it has crypt
    /// filters; and its handler, opened by `user`.
    fn encrypt_entries(
        kind: pdf_crypt::writer::Kind,
        user: &'static [u8],
        stm_f: &str,
        str_f: &str,
    ) -> (String, Handler) {
        use pdf_crypt::writer::Kind;
        let values = pdf_crypt::writer::dictionary(&settings(kind, user));
        let handler =
            Handler::open(&values, b"0123456789abcdef", &[Encoded::verbatim(user)]).unwrap();
        let hex = |b: &Option<Vec<u8>>| -> String {
            b.as_ref()
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        };
        let (o, u) = (hex(&values.o), hex(&values.u));
        let filters = format!("/StmF {stm_f} /StrF {str_f}");
        let encrypt = match kind {
            Kind::Aes128 => format!(
                "/V 4 /R 4 /Length 128 /P -4 /O <{o}> /U <{u}> /CF << /StdCF << /CFM /AESV2 >> >> {filters}"
            ),
            Kind::Aes256 => format!(
                "/V 5 /R 6 /Length 256 /P -4 /O <{o}> /U <{u}> /OE <{}> /UE <{}> /Perms <{}> /CF << /StdCF << /CFM /AESV3 >> >> {filters}",
                hex(&values.oe),
                hex(&values.ue),
                hex(&values.perms)
            ),
            _ => format!("/V 2 /R 3 /Length 128 /P -4 /O <{o}> /U <{u}>"),
        };
        let entries = format!(
            "/Root 1 0 R /Encrypt << /Filter /Standard {encrypt} >> /ID [(0123456789abcdef) (0123456789abcdef)]"
        );
        (entries, handler)
    }

    /// [`filtered`]'s file, its object stream's dictionary given `filter`'s
    /// entries and its data `data`, encrypted by `entries`, its catalog's
    /// string, written in plain view, blanked out, so that nothing moves.
    fn encrypted_filtered(entries: &str, filter: &str, data: &[u8]) -> Vec<u8> {
        let mut file = filtered(false, filter, data);
        let at = find(&file, b"/Lang (en)").unwrap();
        file[at..at + 10].fill(b' ');
        let at = find(&file, b"/Root 1 0 R").unwrap();
        [&file[..at], entries.as_bytes(), &file[at + 11..]].concat()
    }

    /// An object stream whose data an encrypted file leaves in the clear,
    /// by `/StmF /Identity` or its own `/Crypt` filter `/Identity`, while
    /// it encrypts its strings, is recorded, as its objects' strings are in
    /// the clear: under AES-128 and AES-256, natively, through a decoder
    /// and on demand alike. Not one whose data is encrypted, nor any in a
    /// file whose strings aren't (both `/Identity`, read as plain), nor
    /// under RC4, which has no crypt filters, so a `/Crypt` filter
    /// `/Identity` is as the streams are. A file no password opens has its
    /// object streams read only through a decoder, which records it by the
    /// encryption dictionary.
    /// A reading answers of an object stream at its number and generation
    /// 0 alone, as an object stream is of generation 0 (ISO 32000-2,
    /// 7.5.8.3) and its document holds it so: at any other, `held` none
    /// and `in_the_clear` false, though at 0 it's held and in the clear.
    #[test]
    fn a_readings_object_stream_is_at_generation_0_alone() {
        use pdf_crypt::writer::Kind;
        let (objects, _) = objects_2_and_3();
        let plain = fixture::zlib(&objects);
        let (entries, _) = encrypt_entries(Kind::Aes128, b"", "/Identity", "/StdCF");
        let file = encrypted_filtered(&entries, " /Filter /FlateDecode", &plain);
        let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
        reading.get(ObjectId::new(3, 0)).unwrap();
        let doc = reading.to_document().unwrap();
        let (stream, other) = (ObjectId::new(4, 0), ObjectId::new(4, 1));
        let sources: [(&str, &dyn Source); 2] = [("reading", &reading), ("document", &doc)];
        for (what, source) in sources {
            assert!(source.held(stream).is_some(), "{what}");
            assert!(source.in_the_clear(stream), "{what}");
            assert_eq!(source.held(other), None, "{what}");
            assert!(!source.in_the_clear(other), "{what}");
        }
    }

    #[test]
    fn an_object_stream_left_in_the_clear_where_strings_arent_is_recorded() {
        use pdf_crypt::writer::Kind;
        let (objects, _) = objects_2_and_3();
        let plain = fixture::zlib(&objects);
        let four = BTreeSet::from([ObjectId::new(4, 0)]);
        let none = BTreeSet::new();
        let own = |name: &str| {
            format!(" /Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /{name} >> null]")
        };
        let decoder = BTreeMap::from([(ObjectId::new(4, 0), objects.clone())]);
        for kind in [Kind::Aes128, Kind::Aes256] {
            // /StmF /Identity, strings encrypted: in the clear.
            let (entries, _) = encrypt_entries(kind, b"", "/Identity", "/StdCF");
            let file = encrypted_filtered(&entries, " /Filter /FlateDecode", &plain);
            let doc = document(&file, &Options::DEFAULT);
            assert!(
                matches!(doc.encryption, Encryption::Opened { .. }),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            let pages = doc.get(ObjectId::new(2, 0)).unwrap().as_dict().unwrap();
            assert_eq!(
                *pages.get(b"Mine").unwrap().value(),
                Value::String(Str::bytes(b"plain"), Some(Form::Literal)),
            );
            assert_eq!(doc.in_the_clear, four, "{kind:?}");
            assert_eq!(read_through(&file, &decoder).in_the_clear, four, "{kind:?}");
            let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
            assert!(reading.get(ObjectId::new(3, 0)).is_ok());
            assert_eq!(
                reading.to_document().unwrap().in_the_clear,
                four,
                "{kind:?}"
            );

            // Its own crypt filter /Identity, the file's streams and strings
            // encrypted: in the clear; its own naming none, /Identity too.
            let (entries, handler) = encrypt_entries(kind, b"", "/StdCF", "/StdCF");
            for filter in [
                own("Identity"),
                " /Filter [/Crypt /FlateDecode]".to_string(),
            ] {
                let file = encrypted_filtered(&entries, &filter, &plain);
                let doc = document(&file, &Options::DEFAULT);
                assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
                assert!(doc.get(ObjectId::new(2, 0)).is_ok());
                assert_eq!(doc.in_the_clear, four, "{kind:?} {filter}");
                assert_eq!(read_through(&file, &decoder).in_the_clear, four);
            }

            // Both encrypted, by /StmF or its own crypt filter: not.
            let encrypted =
                pdf_crypt::writer::encrypt_stream(&handler, (4, 0), &plain, None, [4; 16]).unwrap();
            for filter in [" /Filter /FlateDecode".to_string(), own("StdCF")] {
                let file = encrypted_filtered(&entries, &filter, &encrypted);
                let doc = document(&file, &Options::DEFAULT);
                assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
                assert!(doc.get(ObjectId::new(2, 0)).is_ok());
                assert_eq!(doc.in_the_clear, none, "{kind:?} {filter}");
                assert_eq!(read_through(&file, &decoder).in_the_clear, none);
            }

            // Strings in the clear, its data too: not, opened or plain.
            for user in [&b""[..], b"user"] {
                let (entries, _) = encrypt_entries(kind, user, "/Identity", "/Identity");
                let file = encrypted_filtered(&entries, " /Filter /FlateDecode", &plain);
                let doc = document(&file, &Options::DEFAULT);
                assert!(doc.get(ObjectId::new(2, 0)).is_ok());
                assert_eq!(doc.in_the_clear, none, "{kind:?}");
            }
            let (entries, _) = encrypt_entries(kind, b"user", "/Identity", "/Identity");
            let file = encrypted_filtered(&entries, " /Filter /FlateDecode", &plain);
            assert_eq!(
                document(&file, &Options::DEFAULT).encryption,
                Encryption::Plain
            );

            // No password opens it: natively, its object stream isn't read;
            // through a decoder, it's in the clear by the dictionary.
            let (entries, _) = encrypt_entries(kind, b"user", "/Identity", "/StdCF");
            let file = encrypted_filtered(&entries, " /Filter /FlateDecode", &plain);
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(doc.encryption, Encryption::Locked);
            assert!(doc.get(ObjectId::new(2, 0)).is_err());
            assert_eq!(doc.in_the_clear, none, "{kind:?}");
            let through = read_through(&file, &decoder);
            assert!(through.get(ObjectId::new(2, 0)).is_ok());
            assert_eq!(through.in_the_clear, four, "{kind:?}");
        }

        // RC4: streams and strings both encrypted, and a crypt filter named
        // /Identity is as the streams are, below /V 4.
        let (entries, handler) = encrypt_entries(Kind::Rc4By128, b"", "", "");
        let encrypted =
            pdf_crypt::writer::encrypt_stream(&handler, (4, 0), &plain, None, [4; 16]).unwrap();
        for filter in [" /Filter /FlateDecode".to_string(), own("Identity")] {
            let file = encrypted_filtered(&entries, &filter, &encrypted);
            let doc = document(&file, &Options::DEFAULT);
            assert!(doc.faults().is_empty(), "{filter}: {:?}", doc.faults());
            assert!(doc.get(ObjectId::new(2, 0)).is_ok());
            assert_eq!(doc.in_the_clear, none, "{filter}");
        }
    }

    #[test]
    fn a_trailer_without_an_id_makes_the_key_without_one_and_says_so() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let settings = pdf_crypt::writer::Settings {
            id: b"",
            ..settings(kind, b"")
        };
        let file = fixture::encrypted(&settings, &to_encrypt(&[]), root);
        // Its /ID, of empty strings, blanked out, so that nothing moves.
        let at = find(&file, b"/ID [() ()]").unwrap();
        let mut file = file;
        file[at..at + 11].fill(b' ');
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(
            doc.encryption.as_opened(),
            Encryption::opened(false)
                .by(None)
                .permitting(pdf_crypt::Permissions::ALL)
        );
        let message = "its trailer's /ID has no string first, so its key is made without one";
        let warnings: Vec<_> = doc.faults().iter().map(|w| w.1.to_string()).collect();
        assert_eq!(warnings, [message]);
        let lang = doc
            .get(ObjectId::new(1, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Lang");
        assert_eq!(
            *lang.unwrap().value(),
            Value::String(Str::bytes(b"en"), Some(Form::Literal))
        );
    }

    /// A file without an `/ID` is said to make its key without one only
    /// where the standard security handler takes its dictionary, so a key
    /// is made, or would be by a password: not where it's another
    /// handler's, or of a `/V` and `/R` the standard one isn't, which the
    /// reader can't open, as `unlock` says.
    #[test]
    fn a_trailer_without_an_id_is_said_only_where_a_key_would_be_made() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let settings = pdf_crypt::writer::Settings {
            id: b"",
            ..settings(kind, b"user")
        };
        let mut file = fixture::encrypted(&settings, &to_encrypt(&[]), root);
        let at = find(&file, b"/ID [() ()]").unwrap();
        file[at..at + 11].fill(b' ');
        let message = "its trailer's /ID has no string first, so its key is made without one";
        let said = |file: &[u8]| {
            let doc = document(file, &Options::DEFAULT);
            let warned = doc.faults().iter().any(|w| w.1.to_string() == message);
            (doc.encryption, warned)
        };
        let refused = |file: &[u8]| {
            let locked = Reading::open(file, &Options::DEFAULT).unwrap();
            let Err((_, why)) = locked.unlock(&Password("user's").encodings()) else {
                panic!("unlocked");
            };
            why
        };
        // No password given opens it: a password would make its key.
        assert_eq!(said(&file), (Encryption::Locked, true));
        assert_eq!(refused(&file), pdf_crypt::Refused::Password);

        let spliced = |file: &[u8], from: &[u8], to: &[u8]| {
            let at = find(file, from).unwrap();
            [&file[..at], to, &file[at + from.len()..]].concat()
        };
        let other = spliced(&file, b"/Standard", b"/Standarx");
        let why = "its security handler is /Standarx, not /Standard";
        let refusal = refused(&other);
        let unsupported = Encryption::Unsupported(Unsupported::Refused(refusal.clone()));
        assert_eq!(said(&other), (unsupported, false));
        assert_eq!(refusal.to_string(), why);
        assert!(
            matches!(&refusal, pdf_crypt::Refused::OtherHandler { name, .. } if name == b"Standarx"),
            "{refusal:?}"
        );
        let later = spliced(&spliced(&file, b"/V 4", b"/V 6"), b"/R 4", b"/R 7");
        let why = "it's /V 6 /R 7, which the standard security handler isn't";
        let refusal = refused(&later);
        let unsupported = Encryption::Unsupported(Unsupported::Refused(refusal.clone()));
        assert_eq!(said(&later), (unsupported, false));
        assert_eq!(refusal.to_string(), why);
        assert!(
            matches!(refusal, pdf_crypt::Refused::Version { v: 6, r: 7, .. }),
            "{refusal:?}"
        );
    }

    #[test]
    fn the_trailers_id_is_read_as_written_in_a_file_that_opens() {
        let id = &b"0123456789abcdef"[..];
        let written = Object::from(vec![Object::bytes(id), Object::bytes(id)]);
        let en = Value::String(Str::bytes(b"en"), Some(Form::Literal));
        let lang = |doc: &Document| {
            let catalog = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .clone();
            catalog.get(b"Lang").unwrap().value().clone()
        };
        for kind in KINDS {
            let root = dict! { "Root" => Object::reference(1) };
            let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root);
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            assert_eq!(lang(&doc), en, "{kind:?}");
            let trailer_id = doc.trailer.dict().get(b"ID").unwrap();
            assert_eq!(plain(trailer_id), written, "{kind:?}");
            let at = trailer_id.at().unwrap();
            assert_eq!(
                &file[at.range()],
                b"[(0123456789abcdef) (0123456789abcdef)]",
                "{kind:?}"
            );

            // By reference, which it shouldn't be (ISO 32000-2, Table 15):
            // an update whose trailer names 7 0 R, which holds it as
            // written. The key is made from it, and it's read as written,
            // as what the encryption dictionary's values refer to is.
            let prev = startxref(&file);
            let mut file = file;
            let seven = file.len();
            file.extend_from_slice(b"7 0 obj\n[(0123456789abcdef) (0123456789abcdef)]\nendobj\n");
            let xref = file.len();
            file.extend_from_slice(
                format!(
                    "xref\n7 1\n{seven:010} 00000 n \ntrailer\n<< /Size 8 /Root 1 0 R /Encrypt 6 0 R \
                     /ID 7 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n"
                )
                .as_bytes(),
            );
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            assert_eq!(lang(&doc), en, "{kind:?}");
            assert_eq!(
                plain(doc.get(ObjectId::new(7, 0)).unwrap()),
                written,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_signatures_contents_isnt_decrypted_whatever_its_type() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes256;
        let der = vec![0x30, 0x82, 0x00, 0x01];
        let signature = |typed: Option<&str>| {
            let mut d = dict! {
                "Filter" => Object::name("Adobe.PPKLite"),
                "ByteRange" => vec![Object::from(0), Object::from(1), Object::from(2), Object::from(3)],
                "Contents" => Object::new(Value::String(Str::bytes(der.clone()), None)),
            };
            if let Some(typed) = typed {
                d.set("Type", Object::name(typed));
            }
            d
        };
        let objects = [
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) }.into(),
            ),
            (
                2,
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![], "Count" => 0 }.into(),
            ),
            (3, signature(None).into()),
            (4, signature(Some("DocTimeStamp")).into()),
            // Another type's /Contents is encrypted, and decrypted.
            (5, signature(Some("Annot")).into()),
        ];
        let file = fixture::encrypted(&settings(kind, b""), &objects, root);
        let doc = document(&file, &Options::DEFAULT);
        for n in [3, 4, 5] {
            let contents = doc
                .get(ObjectId::new(n, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Contents");
            assert_eq!(
                *contents.unwrap().value(),
                Value::String(Str::bytes(der.clone()), Some(Form::Literal)),
                "{n}"
            );
        }
    }

    #[test]
    fn an_earlier_updates_encryption_dictionary_isnt_decrypted_either() {
        let root = || dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        let mut file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root());
        // An update that writes the encryption dictionary, 6 0 R, again as
        // 7 0 R, its trailer naming that: the first trailer still names 6.
        let start = find(&file, b"6 0 obj").unwrap();
        let end = start + find(&file[start..], b"endobj").unwrap();
        let own = file[start + 7..end].to_vec();
        let prev = startxref(&file);
        let seven = file.len();
        file.extend_from_slice(&[&b"7 0 obj"[..], &own, b"endobj\n"].concat());
        let xref = file.len();
        file.extend_from_slice(
            format!(
                "xref\n7 1\n{seven:010} 00000 n \ntrailer\n<< /Size 8 /Root 1 0 R /Encrypt 7 0 R \
                 /ID [(0123456789abcdef) (0123456789abcdef)] /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let doc = document(&file, &Options::DEFAULT);
        assert_eq!(
            doc.encryption.as_opened(),
            Encryption::opened(false)
                .by(None)
                .permitting(pdf_crypt::Permissions::ALL)
        );
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        let written = pdf_crypt::writer::dictionary(&settings(kind, b"")).o;
        for n in [6, 7] {
            let dict = doc
                .get(ObjectId::new(n, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .clone();
            let o = dict.get(b"O").unwrap().value();
            assert_eq!(
                o,
                &Value::String(Str::bytes(written.clone().unwrap()), Some(Form::Literal)),
                "{n}"
            );
        }
    }

    #[test]
    fn a_cross_reference_streams_strings_are_read_as_written_in_a_file_that_opens() {
        let id = &b"0123456789abcdef"[..];
        let written = Object::from(vec![Object::bytes(id), Object::bytes(id)]);
        let root = || dict! { "Root" => Object::reference(1) };
        for kind in KINDS {
            let file = fixture::encrypted(&settings(kind, b""), &to_encrypt(&[]), root());
            // Its table and trailer written again as a cross-reference
            // stream, 7 0 R: the table's rows, then its own, each a type,
            // an offset and a generation, of 1, 4 and 2 bytes; and the
            // trailer's entries, its /ID among them, in plain view.
            let xref = startxref(&file);
            let table = String::from_utf8(file[xref..].to_vec()).unwrap();
            let mut rows = Vec::new();
            let mut row = |kind: u8, offset: u32, generation: u16| {
                rows.push(kind);
                rows.extend_from_slice(&offset.to_be_bytes());
                rows.extend_from_slice(&generation.to_be_bytes());
            };
            for line in table.lines().skip(2).take_while(|line| *line != "trailer") {
                let in_use = u8::from(line.ends_with("n "));
                row(
                    in_use,
                    line[..10].parse().unwrap(),
                    line[11..16].parse().unwrap(),
                );
            }
            row(1, u32::try_from(xref).unwrap(), 0);
            let size = rows.len() / 7;
            assert_eq!(size, 8, "{kind:?}");
            let mut file = file[..xref].to_vec();
            file.extend_from_slice(
                format!(
                    "7 0 obj\n<< /Type /XRef /Size {size} /W [1 4 2] /Root 1 0 R /Encrypt 6 0 R \
                     /ID [(0123456789abcdef) (0123456789abcdef)] /Length {} >>\nstream\n",
                    rows.len()
                )
                .as_bytes(),
            );
            file.extend_from_slice(&rows);
            file.extend_from_slice(
                format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
            );
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            assert_eq!(doc.trailer.stream, Some(ObjectId::new(7, 0)), "{kind:?}");
            // The file's strings are decrypted, but the cross-reference
            // stream's are read as written, as the trailer and as an
            // object.
            let lang = doc
                .get(ObjectId::new(1, 0))
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Lang");
            assert_eq!(
                *lang.unwrap().value(),
                Value::String(Str::bytes(b"en"), Some(Form::Literal)),
                "{kind:?}"
            );
            let id = |o: &Object| o.as_dict().unwrap().get(b"ID").unwrap().clone();
            assert_eq!(plain(&id(&doc.trailer.object)), written, "{kind:?}");
            let object = id(doc.get(ObjectId::new(7, 0)).unwrap());
            assert_eq!(plain(&object), written, "{kind:?}");
            let at = object.at().unwrap();
            assert_eq!(
                &file[at.range()],
                b"[(0123456789abcdef) (0123456789abcdef)]",
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_streams_dictionary_strings_decrypt_but_its_data_is_left_as_written() {
        let root = || dict! { "Root" => Object::reference(1) };
        let drawn: &[u8] = b"0 0 m 9 9 l S";
        let form = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(9), Object::from(9)],
            "Mine" => Object::text("on the form"),
        };
        let resources = dict! { "XObject" => dict! { "Fm" => Object::reference(4) } };
        let objects = [
            (1, dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) }.into()),
            (2, dict! { "Type" => Object::name("Pages"), "Kids" => vec![Object::reference(3)], "Count" => 1 }.into()),
            (3, dict! { "Type" => Object::name("Page"), "Parent" => Object::reference(2), "Resources" => resources }.into()),
            (4, Body::stream(form, drawn)),
        ];
        for kind in KINDS {
            let file = fixture::encrypted(&settings(kind, b""), &objects, root());
            let doc = document(&file, &Options::DEFAULT);
            assert_eq!(
                doc.encryption.as_opened(),
                Encryption::opened(false)
                    .by(None)
                    .permitting(pdf_crypt::Permissions::ALL),
                "{kind:?}"
            );
            assert!(doc.faults().is_empty(), "{kind:?}: {:?}", doc.faults());
            let Value::Stream(stream) = doc.get(ObjectId::new(4, 0)).unwrap().value() else {
                panic!("{kind:?}: not a stream");
            };
            assert_eq!(
                *stream.dict.get(b"Mine").unwrap().value(),
                Value::String(Str::bytes(b"on the form"), Some(Form::Literal)),
                "{kind:?}"
            );
            // Its data isn't read: it's where it was written, encrypted.
            assert!(
                matches!(stream.data, pdf_objects::object::Data::At(_)),
                "{kind:?}"
            );
            let at = stream.data.at().unwrap();
            assert_eq!(at.stream(), None, "{kind:?}");
            let data = &file[at.range()];
            assert!(!data.windows(drawn.len()).any(|w| w == drawn), "{kind:?}");
            assert!(doc.decoded.is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn strings_that_dont_decrypt_cleanly_are_said_once_an_object_and_a_fault() {
        let root = dict! { "Root" => Object::reference(1) };
        let kind = pdf_crypt::writer::Kind::Aes128;
        // Two strings too short for AES, as written, of five bytes and
        // seven: the same fault, said once.
        let file = fixture::encrypted(
            &settings(kind, b""),
            &to_encrypt(&[b"short", b"longer!"]),
            root,
        );
        let doc = document(&file, &Options::DEFAULT);
        let messages: Vec<_> = doc
            .faults()
            .iter()
            .map(|w| (w.0.object, w.1.to_string()))
            .collect();
        assert_eq!(
            messages,
            [(
                Some(ObjectId::new(4, 0)),
                "2 of its strings don't decrypt cleanly: its AES ciphertext has no whole block past its IV".to_string()
            )]
        );
        let note = doc
            .get(ObjectId::new(4, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        assert_eq!(
            *note.get(b"Contents").unwrap().value(),
            Value::String(Str::bytes(b"A note"), Some(Form::Literal))
        );
        let raw = note.get(b"Raw").unwrap();
        assert!(
            matches!(raw.value(), Value::Array(a) if matches!(a[0].value(), Value::String(Str::Encrypted(_), _)))
        );
    }

    #[test]
    fn objects_in_an_object_stream_read_from_its_decoded_data() {
        let (file, _) = compressed(false);
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.trailer.unwritten, None);
        assert_eq!(doc.trailer.stream, Some(ObjectId::new(5, 0)));
        let pages = doc.get(ObjectId::new(2, 0)).unwrap();
        let at = pages.at().unwrap();
        assert_eq!(at.stream(), Some(ObjectId::new(4, 0)));
        let written = &doc.decoded[&ObjectId::new(4, 0)][at.range()];
        assert_eq!(
            written,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Mine (plain) >>"
        );
        let kids = pages.as_dict().unwrap().entry(b"Kids").unwrap();
        assert_eq!(
            kids.key_at().unwrap().stream(),
            Some(ObjectId::new(4, 0)),
            "its keys too"
        );
        let page = doc.get(ObjectId::new(3, 0)).unwrap();
        assert_eq!(
            *page.as_dict().unwrap().get(b"Parent").unwrap().value(),
            Value::Ref(ObjectId::new(2, 0))
        );
    }

    #[test]
    fn a_stream_that_doesnt_decode_says_why() {
        // A filter the reader doesn't decode, on the object stream, and on
        // the cross-reference stream, whose rows don't read, so the file
        // is scanned, and the compressed objects are found in the object
        // stream the scan found.
        let (file, _) = compressed(false);
        let image = |file: &[u8], from: usize| {
            let at = from + find(&file[from..], b"/FlateDecode").unwrap();
            [&file[..at], b"/JBIG2Decode", &file[at + 12..]].concat()
        };
        let doc = document(
            &image(&file, find(&file, b"4 0 obj").unwrap()),
            &Options::DEFAULT,
        );
        let why = pdf_objects::chain(&doc.get(ObjectId::new(2, 0)).unwrap_err()).to_string();
        assert!(
            why.contains("its object stream 4 0 R doesn't decode: its filter /JBIG2Decode isn't one the reader decodes"),
            "{why}"
        );
        assert!(doc.get(ObjectId::new(1, 0)).is_ok());
        let doc = document(
            &image(&file, find(&file, b"5 0 obj").unwrap()),
            &Options::DEFAULT,
        );
        let why = doc.trailer.unwritten.as_ref().unwrap().to_string();
        assert!(
            why.contains("its cross-reference stream doesn't decode: its filter /JBIG2Decode"),
            "{why}"
        );
        let record = doc.record(ObjectId::new(2, 0)).unwrap();
        assert!(matches!(record.origin, Origin::Stream { stream: 4, .. }));
        let members = (doc.faults().iter()).filter(|(_, f)| matches!(f, Fault::Members { .. }));
        assert_eq!(members.count(), 1);
        // An encrypted file's object streams, without a decoder.
        let (file, _) = compressed(true);
        let why = document(&file, &Options::DEFAULT)
            .get(ObjectId::new(2, 0))
            .unwrap_err()
            .to_string();
        assert!(why.contains("nothing decodes that"), "{why}");
        // Asked of a decoder: the rows but not the object stream's data.
        let (file, mut decoded) = junk(false);
        decoded.remove(&ObjectId::new(4, 0));
        let doc = read_through(&file, &decoded);
        let why = pdf_objects::chain(&doc.get(ObjectId::new(2, 0)).unwrap_err()).to_string();
        assert!(
            why.contains("its object stream 4 0 R doesn't decode: no data for 4 0 R"),
            "{why}"
        );
        assert!(doc.get(ObjectId::new(1, 0)).is_ok());
        // A header that names another object.
        let (file, mut decoded) = junk(false);
        let objects = decoded.get_mut(&ObjectId::new(4, 0)).unwrap();
        objects[0] = b'7';
        let doc = read_through(&file, &decoded);
        let why = pdf_objects::chain(&doc.get(ObjectId::new(2, 0)).unwrap_err()).to_string();
        assert!(
            why.contains("object 0 of object stream 4 0 R is 7, not 2"),
            "{why}"
        );
    }

    /// [`compressed`]'s file as a hybrid: a table lists objects 1 and 4,
    /// leaves 2 and 3 free, and gives an uncompressed `/XRefStm` that lists
    /// them in object stream 4, and lists 1 wrongly, which the table's row
    /// overrides.
    #[test]
    fn a_hybrid_files_stream_lists_what_its_table_leaves_free() {
        let (file, _) = compressed(false);
        let mut file = file[..find(&file, b"5 0 obj").unwrap()].to_vec();
        let one = find(&file, b"1 0 obj").unwrap();
        let four = find(&file, b"4 0 obj").unwrap();
        let row = |kind: u8, field: usize, index: u8| {
            let [high, low] = (field as u16).to_be_bytes();
            [kind, high, low, index]
        };
        let rows = [row(0, 0, 255), row(1, 9999, 0), row(2, 4, 0), row(2, 4, 1)].concat();
        let five = file.len();
        file.extend_from_slice(
            b"5 0 obj\n<< /Type /XRef /Size 4 /W [1 2 1] /Length 16 >>\nstream\n",
        );
        file.extend_from_slice(&rows);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let xref = file.len();
        file.extend_from_slice(
            format!(
                "xref\n0 6\n0000000000 65535 f \n{one:010} 00000 n \n0000000000 00000 f \n\
                 0000000000 00000 f \n{four:010} 00000 n \n{five:010} 00000 n \n\
                 trailer\n<< /Size 6 /Root 1 0 R /XRefStm {five} >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let doc = document(&file, &Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.trailer.stream, None, "the table's trailer");
        assert!(
            doc.get(ObjectId::new(1, 0)).is_ok(),
            "the table's row, not the stream's"
        );
        assert_eq!(
            doc.get(ObjectId::new(2, 0)).unwrap().at().unwrap().stream(),
            Some(ObjectId::new(4, 0))
        );
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
    }

    /// A decoder that counts the calls made of it.
    struct Counted(BTreeMap<ObjectId, Vec<u8>>, std::cell::Cell<usize>);

    impl Decode for Counted {
        fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
            self.1.set(self.1.get() + 1);
            self.0.decode(ids)
        }
    }

    #[test]
    fn a_decoder_is_asked_only_for_an_encrypted_files_object_streams() {
        // Not in a file that doesn't encrypt.
        let (file, decoded) = compressed(false);
        let counted = Counted(decoded, std::cell::Cell::new(0));
        let doc = read_with(&file, &counted);
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        assert_eq!(counted.1.get(), 0);
        // In one that does, once, for the object streams.
        let (file, decoded) = compressed(true);
        let counted = Counted(decoded, std::cell::Cell::new(0));
        let doc = read_with(&file, &counted);
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        assert_eq!(counted.1.get(), 1);
        // Asked for every stream, twice: the cross-reference streams, then
        // the object streams.
        let (file, decoded) = junk(false);
        let counted = Counted(decoded, std::cell::Cell::new(0));
        let doc = read_through(&file, &counted);
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        assert_eq!(counted.1.get(), 2);
        // A file with nothing compressed asks nothing.
        let plain = fixture::file("1.7", &clean(), root(), Xref::Table);
        let counted = Counted(BTreeMap::new(), std::cell::Cell::new(0));
        read_with(&plain, &counted);
        assert_eq!(counted.1.get(), 0);
    }

    #[test]
    fn an_encrypted_files_object_streams_hold_plain_strings() {
        let (file, decoded) = compressed(true);
        let doc = read_with(&file, &decoded);
        let string = |n: u32, key: &[u8]| match doc
            .get(ObjectId::new(n, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(key)
            .unwrap()
            .value()
        {
            Value::String(s, _) => s.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(string(1, b"Lang"), Str::encrypted(b"en"), "in plain view");
        assert_eq!(
            string(2, b"Mine"),
            Str::bytes(b"plain"),
            "in an object stream"
        );
    }

    /// A decoder that finds another object by the cross-reference stream's
    /// number, 5 0 R, and decodes it from its bytes, as `compressed` writes
    /// them, to its second field.
    struct Renumbered(BTreeMap<ObjectId, Vec<u8>>, Vec<u8>);

    impl Decode for Renumbered {
        fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
            let mut decoded = self.0.decode(ids);
            // Longer than the stream's rows, which read as rows would be
            // wrong.
            if let Some(data) = decoded.get_mut(&ObjectId::new(5, 0)) {
                *data = Ok(vec![0x01; 32]);
            }
            decoded
        }

        fn decode_written(&self, stream: Written) -> Result<Vec<u8>, String> {
            assert_eq!(stream.filter, b"/FlateDecode");
            assert_eq!(stream.parms, None);
            assert_eq!(stream.data, b"JUNK");
            Ok(self.1.clone())
        }
    }

    #[test]
    fn a_cross_reference_stream_whose_number_finds_another_is_decoded_from_its_bytes() {
        // As the reader asks a decoder for every stream when it's made to.
        let (file, decoded) = junk(false);
        let rows = decoded[&ObjectId::new(5, 0)].clone();
        let doc = read_through(&file, &Renumbered(decoded.clone(), rows.clone()));
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.trailer.unwritten, None);
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        // What it decodes from the bytes may run on past the rows, but not
        // end before them; then the reader says why it decoded it so.
        let longer = [&rows[..], b"more"].concat();
        let doc = read_through(&file, &Renumbered(decoded.clone(), longer));
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert!(doc.get(ObjectId::new(3, 0)).is_ok());
        let short = read_through(&file, &Renumbered(decoded.clone(), rows[..20].to_vec()));
        let why = short.trailer.unwritten.unwrap().to_string();
        assert!(why.contains("32 bytes, not the 24"), "{why}");

        // A decoder that can't decode from bytes leaves it unread, and
        // says why.
        struct ByNumber(Renumbered);
        impl Decode for ByNumber {
            fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
                self.0.decode(ids)
            }
        }
        let doc = read_through(&file, &ByNumber(Renumbered(decoded, rows)));
        let why = doc.trailer.unwritten.unwrap().to_string();
        assert!(
            why.contains("32 bytes, not the 24") && why.contains("another object 5 0 R"),
            "{why}"
        );
    }

    /// A decoder that can't read the file, as qpdf can't one whose page
    /// tree has no `/Kids`, but decodes streams from their bytes, as
    /// `compressed` writes them.
    struct Refused(BTreeMap<ObjectId, Vec<u8>>);

    impl Decode for Refused {
        fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
            let refused = || Err("qpdf refuses the file".to_string());
            ids.iter().map(|&id| (id, refused())).collect()
        }

        fn decode_written(&self, stream: Written) -> Result<Vec<u8>, String> {
            match stream.data {
                b"JUNK" => Ok(self.0[&ObjectId::new(5, 0)].clone()),
                b"OBJS" => Ok(self.0[&ObjectId::new(4, 0)].clone()),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn streams_a_decoder_cant_decode_by_number_are_decoded_from_their_bytes_unless_encrypted() {
        // As the reader asks a decoder for every stream when it's made to.
        let (file, decoded) = junk(false);
        let doc = read_through(&file, &Refused(decoded));
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.trailer.unwritten, None);
        assert!(doc.get(ObjectId::new(2, 0)).is_ok() && doc.get(ObjectId::new(3, 0)).is_ok());

        // An encrypted file's object streams are encrypted: its
        // cross-reference stream, never.
        let (file, decoded) = junk(true);
        let doc = read_through(&file, &Refused(decoded));
        assert_eq!(doc.trailer.unwritten, None, "the rows, from their bytes");
        let why = pdf_objects::chain(&doc.get(ObjectId::new(3, 0)).unwrap_err()).to_string();
        assert!(
            why.contains("doesn't decode: qpdf refuses the file"),
            "{why}"
        );
    }

    /// A decoder that gives these objects as plaintext, and counts the
    /// calls made of it.
    struct Plain(
        BTreeMap<ObjectId, Result<Object, String>>,
        std::cell::Cell<usize>,
    );

    impl Decode for Plain {
        fn decode(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Vec<u8>, String>> {
            BTreeMap::new().decode(ids)
        }

        fn plaintext(&self, ids: &[ObjectId]) -> BTreeMap<ObjectId, Result<Object, String>> {
            self.1.set(self.1.get() + 1);
            (ids.iter())
                .filter_map(|id| Some((*id, self.0.get(id)?.clone())))
                .collect()
        }
    }

    #[test]
    fn an_encrypted_files_strings_in_plain_view_take_the_decoders_plaintext() {
        let catalog =
            b"<< /Type /Catalog /Lang (xx) /Dup (aa) /Dup (bb) /Kids [(k1) (k2)] /Short [(s1)] >>";
        let file = fixture::assembled(
            "1.7",
            &[
                (1, catalog),
                (2, b"<< /Filter /Standard /V 2 /O (owner) >>"),
                (3, b"<< /T (tt) >>"),
                (4, b"<< /N 4 >>"),
            ],
            "<< /Size 5 /Root 1 0 R /Encrypt 2 0 R /ID [<01> <02>] >>",
        );
        let s = |text: &str| Object::bytes(text.as_bytes().to_vec());
        let plaintext = dict! {
            "Type" => Object::name("Catalog"),
            "Lang" => s("en"),
            "Dup" => s("BB"),
            "Kids" => vec![s("K1"), s("K2")],
            "Short" => vec![s("S1"), s("S2")],
        };
        let decoder = Plain(
            BTreeMap::from([
                (ObjectId::new(1, 0), Ok(plaintext.into())),
                (ObjectId::new(3, 0), Err("a wrong password".to_string())),
            ]),
            std::cell::Cell::new(0),
        );
        let doc = read_with(&file, &decoder);
        assert_eq!(
            decoder.1.get(),
            1,
            "asked once, for the objects with ciphertext"
        );
        let catalog = doc.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        let lang = catalog.get(b"Lang").unwrap();
        assert_eq!(
            *lang.value(),
            Value::String(Str::bytes(b"en"), Some(Form::Literal))
        );
        let at = lang.at().unwrap();
        assert_eq!(&file[at.range()], b"(xx)", "placed where it's written");
        let dup: Vec<_> = (catalog.entries().iter())
            .filter(|e| e.key() == b"Dup")
            .map(|e| e.value().value().clone())
            .collect();
        assert_eq!(
            dup,
            [
                Value::String(Str::encrypted(b"aa"), Some(Form::Literal)),
                Value::String(Str::bytes(b"BB"), Some(Form::Literal))
            ],
            "only the last entry has a place in the plaintext"
        );
        let kids = plain(catalog.get(b"Kids").unwrap());
        assert_eq!(kids, Object::from(vec![s("K1"), s("K2")]));
        let short = plain(catalog.get(b"Short").unwrap());
        assert_eq!(
            short,
            Object::from(vec![Object::new(Value::String(
                Str::encrypted(b"s1"),
                None
            ))]),
            "an array of another length has no places"
        );
        let t = doc
            .get(ObjectId::new(3, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"T");
        assert_eq!(
            *t.unwrap().value(),
            Value::String(Str::encrypted(b"tt"), Some(Form::Literal))
        );
        let warnings: Vec<_> = doc.faults().iter().map(|w| w.1.to_string()).collect();
        assert_eq!(
            warnings,
            [
                // Its dictionary, which has no /R, isn't the standard
                // handler's, so the decoder is asked, as before.
                "its security handler doesn't open: it's /V 2 /R 0, which the standard security handler isn't; its strings stay ciphertext, and its object streams aren't read",
                "2 of 1 0 R's strings stay ciphertext: the decoder reads the object otherwise",
                "one object's strings stay ciphertext: a wrong password",
            ]
        );

        // A decoder that doesn't decrypt leaves them, without a word of its
        // own: only the handler's.
        let doc = read_with(&file, &BTreeMap::new());
        let catalog = doc.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        assert_eq!(
            *catalog.get(b"Lang").unwrap().value(),
            Value::String(Str::encrypted(b"xx"), Some(Form::Literal))
        );
        let warnings: Vec<_> = doc.faults().iter().map(|w| w.1.to_string()).collect();
        assert!(
            matches!(&warnings[..], [w] if w.starts_with("its security handler doesn't open")),
            "{warnings:?}"
        );
        // Nor is a file that isn't encrypted asked about.
        let decoder = Plain(BTreeMap::new(), std::cell::Cell::new(0));
        read_with(
            &fixture::assembled(
                "1.7",
                &[(1, &b"<< /Type /Catalog /Lang (en) >>"[..])],
                "<< /Size 2 /Root 1 0 R >>",
            ),
            &decoder,
        );
        assert_eq!(decoder.1.get(), 0);
    }

    /// Never a panic, whatever the bytes: every prefix of a file, every
    /// byte of one changed, and random soups of PDF's words. Whatever reads
    /// says where it was written, inside the file.
    #[test]
    fn any_bytes_read_without_a_panic() {
        let inside = |file: &[u8], doc: &Document| {
            for (_, object) in doc.objects() {
                let at = object.at().unwrap();
                assert!(at.start() <= at.end() && at.end() <= file.len());
            }
        };
        let file = fixture::file("1.7", &clean(), root(), Xref::Table);
        for end in 0..=file.len() {
            inside(&file[..end], &document(&file[..end], &Options::DEFAULT));
        }
        for at in 0..file.len() {
            for b in [b'(', b'<', b'[', b'/', b'0', b' ', b'\\', 0xFF] {
                let mut changed = file.clone();
                changed[at] = b;
                inside(&changed, &document(&changed, &Options::DEFAULT));
            }
        }
        const WORDS: &[&[u8]] = &[
            b"1",
            b"0",
            b"7",
            b" ",
            b"\n",
            b"\r",
            b"obj",
            b"endobj",
            b"stream\n",
            b"endstream",
            b"xref\n0 2\n",
            b"0000000000 65535 f \n",
            b"0000000009 00000 n \n",
            b"trailer",
            b"startxref\n",
            b"9",
            b"%%EOF",
            b"<<",
            b">>",
            b"[",
            b"]",
            b"(",
            b")",
            b"<",
            b">",
            b"/Length",
            b"/Root",
            b"/Prev",
            b"/Type",
            b"/XRef",
            b"/W",
            b"R",
            b"%PDF-1.7\n",
        ];
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        for _ in 0..5_000 {
            let mut soup = Vec::new();
            for _ in 0..random(60) {
                soup.extend_from_slice(WORDS[random(WORDS.len())]);
            }
            inside(&soup, &document(&soup, &Options::DEFAULT));
        }
    }

    /// Two decode errors whose data is a byte apart, which pdf-filters'
    /// `Debug` writes alike, by its length, are told apart as the tests
    /// show them, the data written byte by byte as the derived `Debug`
    /// wrote it, and two decrypt errors so, which pdf-crypt's `Debug`
    /// writes alike; any other error is its `Debug`, and data that decoded
    /// is itself.
    #[test]
    fn tests_show_a_decode_error_with_what_decoded() {
        let decode = |data: &[u8]| {
            Err(Error::Decode(pdf_filters::Error {
                data: data.to_vec(),
                faults: vec![(0, pdf_filters::Fault::Checksum)],
            }))
        };
        assert_eq!(
            format!("{:?}", decode(b"ab")),
            format!("{:?}", decode(b"ac"))
        );
        assert_ne!(shown(decode(b"ab")), shown(decode(b"ac")));
        let said = "Decode(Error { data: [97, 98], faults: [(0, Checksum)] })";
        assert_eq!(shown(decode(b"ab")), Err(said.to_string()));
        let decrypt = |data: &[u8]| {
            Err(Error::Decrypt(pdf_crypt::Error {
                data: Some(data.to_vec()),
                fault: pdf_crypt::Fault::Padding,
            }))
        };
        assert_eq!(
            format!("{:?}", decrypt(b"ab")),
            format!("{:?}", decrypt(b"ac"))
        );
        assert_ne!(shown(decrypt(b"ab")), shown(decrypt(b"ac")));
        let said = "Decrypt(Error { data: Some([97, 98]), fault: Padding })";
        assert_eq!(shown(decrypt(b"ab")), Err(said.to_string()));
        let none = Err(Error::Decrypt(pdf_crypt::Error {
            data: None,
            fault: pdf_crypt::Fault::Short { len: 3 },
        }));
        let said = "Decrypt(Error { data: None, fault: Short { len: 3 } })";
        assert_eq!(shown(none), Err(said.to_string()));
        let other = Error::NotAStream {
            id: ObjectId::new(1, 0),
        };
        let said = format!("{other:?}");
        assert_eq!(shown(Err(other)), Err(said));
        assert_eq!(shown(Ok(b"ab".to_vec())), Ok(b"ab".to_vec()));
    }
}
