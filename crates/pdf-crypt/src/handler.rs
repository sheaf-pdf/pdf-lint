//! The standard security handler (ISO 32000-2, 7.6.4): a file's key from
//! its encryption dictionary and a password, and its strings and streams
//! decrypted with it; or a new file's key and dictionary, of revision 6.
//! Revision 5, which ISO 32000-2 leaves out, is read as Adobe's Extension
//! Level 3 has it, as qpdf reads it.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use zeroize::Zeroizing;

use crate::aes::Aes;
use crate::hmac::HmacSha256;
use crate::md5::md5;
use crate::password::is_prepared;
use crate::rc4::rc4;
use crate::sha2::{sha256, sha384, sha512};
use crate::{
    Capped, CryptFilter, Dictionary, Encoded, Encoding, Error, Fault, Ivs, Permissions, Random,
    Refused, Unusable,
};

/// The padding a password of revisions 2 to 4 is filled out with
/// (Algorithm 2, step a).
pub(crate) const PADDING: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08,
    0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

/// How a string or a stream is encrypted.
///
/// `#[non_exhaustive]`, as a method may join it in a minor release:
/// ISO/TS 32003's AES-GCM, say (`/CFM /AESV4`, of a dictionary of `/V 6
/// /R 7`), which the handler doesn't read yet: such a dictionary is
/// refused ([`Refused::Version`]), and a crypt
/// filter's `/AESV4` in a file it opens is read as a method that isn't
/// one ([`Method::Unknown`]).
///
/// Its `Debug` is a derived one's, but for an unknown method's name, which
/// prints as a [`Dictionary`](crate::Dictionary)'s names do.
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Method {
    /// Not at all: `/Identity`, or a crypt filter without `/CFM`.
    Identity,
    /// `/CFM /None`: by something not the standard security handler,
    /// which leaves it as it is. A method, named as the file names it, not
    /// [`Option::None`]: a stream's `crypt` of `Some(&Method::None)` leaves
    /// its data as it is, where `None` takes the method streams are
    /// encrypted by ([`Handler::decrypt_stream`]).
    None,
    /// RC4 (`/CFM /V2`, and everything in a file of `/V` 1 or 2).
    ///
    /// It takes no IV: every string and stream of an object is encrypted
    /// with one keystream, made from the file's key and the object's number
    /// and generation (Algorithm 1), from its start each time. So two
    /// plaintexts under one keystream leave their XOR in their two
    /// ciphertexts, which gives each away where the other is known: an
    /// object written again at its number and generation with a string or
    /// a stream changed, as an incremental update writes a changed object,
    /// beside the version before it, which the update's file holds; and an
    /// object put at a number and generation another object had, as a
    /// writer that renumbers its objects does, or one laying a file out
    /// for reading over a network (ISO 32000-2, Annex F), whose objects
    /// move onto numbers that run from 1 without a gap, beside that one,
    /// in the same file or in the earlier file a whole save under the same
    /// key and `/ID` leaves wherever it's kept. A writer that leaks
    /// nothing puts no new plaintext under a keystream the file it writes
    /// over, or from, shows used: it writes each object anew at a number
    /// and generation no cross-reference section of that file lists in
    /// use, nor below a free entry's generation, or writes the file whole
    /// under a new AES-256 encryption ([`Handler::create`]), whose key is
    /// new and whose IVs are random ([`Ivs`]). What no file shows: two
    /// files written from one, each putting what it writes anew at the
    /// same fresh number and generation, leave the XOR of what each wrote
    /// there to whoever keeps both.
    Rc4,
    /// AES-128, the key each object's (`/CFM /AESV2`).
    Aes128,
    /// AES-256, the file's key (`/CFM /AESV3`).
    Aes256,
    /// A crypt filter's method that isn't one, or a crypt filter the
    /// dictionary doesn't have, by this name.
    Unknown(Vec<u8>),
}

impl fmt::Debug for Method {
    /// Bounded: as derived, but for the name, its first 64 bytes escaped,
    /// then its length.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Method::Identity => f.write_str("Identity"),
            Method::None => f.write_str("None"),
            Method::Rc4 => f.write_str("Rc4"),
            Method::Aes128 => f.write_str("Aes128"),
            Method::Aes256 => f.write_str("Aes256"),
            Method::Unknown(name) => f.debug_tuple("Unknown").field(&Capped(name)).finish(),
        }
    }
}

/// A file's security handler, opened, or created for a new file: its key,
/// and how its strings and streams are encrypted. The key stays in it:
/// nothing gives it out, its `Debug` neither, and it's wiped when the
/// handler is dropped, as each object's key is when it's been used.
#[derive(Clone)]
pub struct Handler {
    key: Zeroizing<Vec<u8>>,
    /// From `/V` 5, AES keyed by the file's key, once, as every AES string
    /// and stream is (Algorithm 1.A).
    aes: Option<Aes>,
    v: i64,
    r: i64,
    owner: bool,
    strings: Method,
    streams: Method,
    filters: BTreeMap<Vec<u8>, Method>,
    encrypt_metadata: bool,
    /// What `/P` grants, by the revision's meaning of its bits.
    permissions: Permissions,
    faults: Vec<Fault>,
    /// Which of the passwords given opened it, and in which encoding.
    by: Option<(usize, Encoding)>,
}

impl fmt::Debug for Handler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handler")
            .field("v", &self.v)
            .field("r", &self.r)
            .field("owner", &self.owner)
            .field("strings", &self.strings)
            .field("streams", &self.streams)
            .field("filters", &Filters(&self.filters))
            .field("encrypt_metadata", &self.encrypt_metadata)
            .field("permissions", &self.permissions)
            .field("faults", &self.faults)
            .field("opened_by", &self.by)
            .finish_non_exhaustive()
    }
}

/// A handler's crypt filters, each by its name, as [`Capped`] writes it,
/// and its method.
struct Filters<'a>(&'a BTreeMap<Vec<u8>, Method>);

impl fmt::Debug for Filters<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let named = self.0.iter().map(|(name, method)| (Capped(name), method));
        f.debug_map().entries(named).finish()
    }
}

/// What a handler's key is told apart by ([`Handler::key_check`]):
/// HMAC-SHA256 under the file's key of a label of pdf-crypt's own, so it
/// says nothing of the key but whether another handler's is the same
/// ([`Handler::has_key`]). Two compare in constant time, as hmac's own
/// output does; its `Debug` gives none of its bytes, and it has no `Hash`,
/// which would compare it otherwise. It's wiped when it's dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyCheck(::hmac::digest::CtOutput<::hmac::Hmac<::sha2::Sha256>>);

impl KeyCheck {
    /// Its bytes, for the tests alone: never public, as it's compared, not
    /// read.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

/// The message a [`KeyCheck`] is the MAC of: a label of pdf-crypt's own,
/// so that no other use of the key gives the same.
const KEY_CHECK: &[u8] = b"pdf-crypt: the file key's check";

/// How a new file is protected ([`Handler::create`]): the user's password,
/// which opens it under its permissions, and the owner's, which opens it
/// with every one (ISO 32000-2, 7.6.4.1); the permissions; and whether the
/// document's metadata is encrypted. A security dialog's open password is
/// the user's, and its permissions password the owner's. Outside the crate,
/// one is made by [`Protection::new`], for one password, or from
/// [`Protection::DEFAULT`], its fields set after, so that a field it gains
/// breaks no caller:
///
/// ```
/// use pdf_crypt::{Changes, Password, Permissions, Printing, Protection};
///
/// let user = Password("open").prepared().unwrap();
/// let owner = Password("permissions").prepared().unwrap();
/// let mut protection = Protection::new(&user);
/// protection.owner = Some(&owner);
/// protection.permissions = Permissions::from(Printing::Low) | Permissions::from(Changes::FillForms);
/// ```
///
/// - **Both passwords:** each opens the file, the user's under the
///   permissions, the owner's with every one.
/// - **The user's alone** (`owner` none): the owner's is the user's, so the
///   one password opens the file as its owner's. The permissions are then
///   every one, or it's refused ([`Unusable::Shared`]), as they'd bind no
///   one who can open it.
/// - **The owner's alone** (`user` none): the user's is the empty
///   password, so anyone opens the file, under the permissions, and the
///   owner's password lifts them: a file that restricts what's done with
///   it, not who reads it. [`Handler::open`] opens it given no password,
///   or the empty one; given others alone, none of them the owner's, it
///   refuses it, as it tries only what it's given (a reader tries the
///   empty password first, ISO 32000-2, 7.6.4.1, before it asks for one).
///   With every permission, the owner's password lifts nothing, and
///   anyone opens the file with every one; that's taken all the same, as a
///   password was given.
/// - **Neither:** refused ([`Unusable::NoPassword`]): no password was
///   given, as in [`Protection::DEFAULT`] before one is set, a protection
///   left unset, whose file anyone would open as its owner.
///
/// The permissions are said, not enforced: honouring them is a reader's,
/// and one who can open the file, by the user's password or by none where
/// that's empty, can decrypt all of it, whatever they withhold. Revision 6
/// has bit 10 ([`Permissions::ACCESSIBILITY`]) set whatever's asked, so a
/// set without it has it put back, and it doesn't count as withheld.
///
/// Its `Debug` gives each password's encoding, not its bytes, as
/// [`Encoded`]'s does; it has no `PartialEq` or `Hash`, as it holds
/// passwords.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Protection<'a> {
    /// The user's password, [prepared](crate::Password::prepared); none
    /// for the empty one, which only an owner's password beside it makes a
    /// file of.
    pub user: Option<&'a Encoded>,
    /// The owner's password, prepared; none for the user's.
    pub owner: Option<&'a Encoded>,
    /// What one who opens the file with the user's password may do.
    pub permissions: Permissions,
    /// Whether the document's metadata stream is encrypted
    /// (`/EncryptMetadata`).
    pub encrypt_metadata: bool,
}

impl Protection<'static> {
    /// No password, every permission, and the metadata encrypted: what a
    /// protection's fields are set from. As it is, it's refused
    /// ([`Unusable::NoPassword`]), having no password.
    pub const DEFAULT: Protection<'static> = Protection {
        user: None,
        owner: None,
        permissions: Permissions::ALL,
        encrypt_metadata: true,
    };
}

impl Default for Protection<'_> {
    fn default() -> Self {
        Protection::DEFAULT
    }
}

impl<'a> Protection<'a> {
    /// `password` alone, the user's and so the owner's, every permission
    /// granted and the metadata encrypted: a file the one password opens,
    /// as its owner's.
    #[must_use]
    pub const fn new(password: &'a Encoded) -> Protection<'a> {
        Protection {
            user: Some(password),
            ..Protection::DEFAULT
        }
    }
}

impl Handler {
    /// The handler `dictionary` describes, for the file whose first `/ID`
    /// element is `id`, opened by the first of `passwords` that opens it,
    /// each tried as the owner's and then the user's: first those whose
    /// encoding fits the dictionary's revision ([`Encoding::fits`]), then
    /// the rest, each in the order given, but one whose bytes the revision
    /// takes as it took one tried before (padded or cut to 32 bytes for 2
    /// to 4, cut to 127 for 5 and 6), which gives the same key. With none,
    /// the empty password. Of revision 5 or 6, the first whose key `/Perms`
    /// confirms, else the first whose key it doesn't
    /// ([`Fault::Unconfirmed`]).
    ///
    /// # Errors
    ///
    /// [`Refused`], for the first reason the dictionary has: no `/Filter`
    /// ([`Refused::Malformed`]); another security handler's
    /// ([`Refused::OtherHandler`]); a `/V` and `/R` the standard handler
    /// isn't ([`Refused::Version`]); a value it can't take
    /// ([`Refused::Malformed`]); then none of the passwords, or the empty
    /// one where none is given, opening it ([`Refused::Password`]).
    pub fn open(
        dictionary: &Dictionary,
        id: &[u8],
        passwords: &[Encoded],
    ) -> Result<Handler, Refused> {
        let file = File::of(dictionary, id)?;
        let empty = [Encoded::verbatim(b"")];
        let given = !passwords.is_empty();
        let passwords = match given {
            true => passwords,
            false => &empty[..],
        };
        let fits = |i: &usize| passwords[*i].encoding().fits(file.r);
        let order = (0..passwords.len())
            .filter(fits)
            .chain((0..passwords.len()).filter(|i| !fits(i)));
        let mut tried: Vec<Zeroizing<Vec<u8>>> = Vec::with_capacity(passwords.len());
        let mut unconfirmed = None;
        let mut opened = None;
        'passwords: for i in order {
            let password = passwords[i].as_bytes();
            let taken = file.taken(password);
            if tried.contains(&taken) {
                continue;
            }
            tried.push(taken);
            for owner in [true, false] {
                let key = match owner {
                    true => file.owner(password),
                    false => file.user(password),
                };
                match key {
                    Some((key, Some(Fault::Unconfirmed))) => {
                        unconfirmed.get_or_insert((key, owner, i, Some(Fault::Unconfirmed)));
                    }
                    Some((key, fault)) => {
                        opened = Some((key, owner, i, fault));
                        break 'passwords;
                    }
                    None => {}
                }
            }
        }
        let Some((key, owner, i, fault)) = opened.or(unconfirmed) else {
            return Err(Refused::Password);
        };
        let (strings, streams, filters) = methods(dictionary, file.v);
        Ok(Handler {
            aes: (file.v >= 5).then(|| Aes::new(&key)).flatten(),
            key,
            v: file.v,
            r: file.r,
            owner,
            strings,
            streams,
            filters,
            encrypt_metadata: file.encrypt_metadata,
            permissions: Permissions::from_p(i64::from(file.p), file.r),
            faults: fault.into_iter().collect(),
            by: given.then(|| (i, passwords[i].encoding())),
        })
    }

    /// A new file's handler and encryption dictionary, of revision 6 (ISO
    /// 32000-2, 7.6.4), protected as `protection` says: `/V 5 /R 6`,
    /// strings and streams encrypted by AES-256 (the crypt filter `/StdCF`,
    /// `/CFM /AESV3`), the document's metadata as its `encrypt_metadata` says,
    /// `/P` the permissions as [`Permissions::p`] writes them, bit 10
    /// ([`Permissions::ACCESSIBILITY`]) set whatever's asked, as PDF 2.0
    /// has a writer set it (Table 22); every permission is `/P -4`. `/U`
    /// and `/UE` are made from the user's password, the empty one where
    /// there's none, and `/O` and `/OE` from the owner's, the user's where
    /// there's none (Algorithms 8 and 9), and `/Perms` from `/P` and
    /// `/EncryptMetadata` (Algorithm 10), from what's drawn from the
    /// operating system's random number generator (getrandom's) in this
    /// order: the file's key (32 bytes), the user's validation and key
    /// salts, the owner's (8 bytes each), and `/Perms`' 4 random bytes, the
    /// same draws whichever passwords are given. The dictionary is whole as
    /// it's given: its crypt filter's
    /// `/AuthEvent` and `/Length`, which [`CryptFilter`] has no fields for,
    /// can be left out (`/AuthEvent`'s default is `/DocOpen`, ISO 32000-2,
    /// Table 25, and AES-256's key is 256 bits whatever `/Length` says), as
    /// qpdf, pdf.js and PDFium read it, or written as `/AuthEvent
    /// /DocOpen` and `/Length 32`, as qpdf writes them.
    ///
    /// The handler is the owner's, as one opened by the owner's password
    /// is, but [`Handler::opened_by`] is none: no password opened it. Its
    /// [`Handler::permissions`] are those `/P` grants, bit 10 among them.
    ///
    /// # Errors
    ///
    /// [`Unusable`], nothing drawn, for the first of these: the user's
    /// password, then the owner's, where given, not tagged
    /// [`Encoding::Saslprep`] ([`Unusable::Unprepared`]); or so tagged and
    /// empty ([`Unusable::Empty`]) or over 127 bytes
    /// ([`Unusable::TooLong`]), which a reader would cut, or not its own
    /// prepared form ([`Unusable::Unprepared`]), as SASLprep's form
    /// [`Password::encodings`](crate::Password::encodings) tries can be:
    /// by Unicode 3.2, of a password whose form by a later Unicode is
    /// another. Then neither password given ([`Unusable::NoPassword`]). Then
    /// permissions withheld, of those `/P` would grant, with no owner's
    /// password apart from the user's, none given or the same bytes
    /// ([`Unusable::Shared`]): the one password would open the file as its
    /// owner's, whom they don't bind. Then, nothing made, the operating
    /// system's generator failing ([`Unusable::Random`]). A protection
    /// refused draws nothing.
    pub fn create(protection: &Protection) -> Result<(Handler, Dictionary), Unusable> {
        Handler::create_from(protection, &mut |buf| crate::random::fill(buf))
    }

    /// [`Handler::create`], what it draws drawn by `fill`, in its order: the
    /// operating system's, or the test writer's generator.
    pub(crate) fn create_from(
        protection: &Protection,
        fill: &mut dyn FnMut(&mut [u8]) -> Result<(), Random>,
    ) -> Result<(Handler, Dictionary), Unusable> {
        let user = protection.user.map(prepared).transpose()?;
        let owner = protection.owner.map(prepared).transpose()?;
        let (user, owner) = match (user, owner) {
            (None, None) => return Err(Unusable::NoPassword),
            (Some(user), None) => (user, user),
            (user, Some(owner)) => (user.unwrap_or_default(), owner),
        };
        let permissions = protection.permissions | Permissions::ACCESSIBILITY;
        // Compared as they are, not in constant time: both are the
        // caller's, and compared once.
        if user == owner && permissions != Permissions::ALL {
            return Err(Unusable::Shared);
        }
        let encrypt_metadata = protection.encrypt_metadata;
        let mut key = Zeroizing::new(vec![0; 32]);
        fill(&mut key).map_err(Unusable::Random)?;
        let mut salts = [[0; 8]; 4];
        for salt in &mut salts {
            fill(salt).map_err(Unusable::Random)?;
        }
        let mut rand = [0; 4];
        fill(&mut rand).map_err(Unusable::Random)?;
        let mut dictionary = Dictionary {
            filter: b"Standard".to_vec(),
            v: 5,
            r: 6,
            length: Some(256),
            p: Some(permissions.p()),
            encrypt_metadata: Some(encrypt_metadata),
            crypt_filters: vec![CryptFilter {
                name: b"StdCF".to_vec(),
                method: Some(b"AESV3".to_vec()),
            }],
            stm_f: Some(b"StdCF".to_vec()),
            str_f: Some(b"StdCF".to_vec()),
            ..Dictionary::default()
        };
        seal(&mut dictionary, &key, (user, owner), &salts, rand);
        let (strings, streams, filters) = methods(&dictionary, dictionary.v);
        let handler = Handler {
            aes: Aes::new(&key),
            key,
            v: dictionary.v,
            r: dictionary.r,
            owner: true,
            strings,
            streams,
            filters,
            encrypt_metadata,
            permissions,
            faults: Vec::new(),
            by: None,
        };
        Ok((handler, dictionary))
    }

    /// Which of the passwords [`Handler::open`] was given opened it: its
    /// index among them, and its encoding. None when it was given none, and
    /// opened by the empty password; and for a handler
    /// [created](Handler::create), which no password opened.
    #[must_use]
    pub const fn opened_by(&self) -> Option<(usize, Encoding)> {
        self.by
    }

    /// Whether it was opened by the owner's password, not the user's.
    #[must_use]
    pub const fn owner(&self) -> bool {
        self.owner
    }

    /// Its key's check: what tells whether another handler has the same
    /// key, the file's ([`Handler::has_key`]), and gives nothing of it. A
    /// file's handler opened by the user's password and one opened by the
    /// owner's have the same key, and so the same check, but where the
    /// file's dictionary is made to wrap other keys for the two (`/OE` and
    /// `/UE` of revision 6), which [`Fault::Unconfirmed`] says.
    #[must_use]
    pub fn key_check(&self) -> KeyCheck {
        KeyCheck(HmacSha256::new(&self.key).tag(&[KEY_CHECK]))
    }

    /// Whether its key is the one `check` was made of
    /// ([`Handler::key_check`]), compared in constant time.
    #[must_use]
    pub fn has_key(&self, check: &KeyCheck) -> bool {
        self.key_check() == *check
    }

    /// The file's key, for the tests and the test writer's derived IVs:
    /// never public, as each object's key follows from it.
    #[cfg(any(test, feature = "insecure-test-writer"))]
    pub(crate) fn key(&self) -> &[u8] {
        &self.key
    }

    /// The revision of the standard security handler it opened by, its
    /// dictionary's `/R`: 2 to 4 (RC4, and AES-128 from 4), 5 or 6
    /// (AES-256); 6 for a handler [created](Handler::create). ISO 32000-2
    /// deprecates every revision below 6 (7.6.4.2, Table 21).
    #[must_use]
    pub const fn revision(&self) -> i64 {
        self.r
    }

    /// How strings are encrypted (`/StrF`).
    #[must_use]
    pub const fn strings(&self) -> &Method {
        &self.strings
    }

    /// How streams are encrypted (`/StmF`).
    #[must_use]
    pub const fn streams(&self) -> &Method {
        &self.streams
    }

    /// Whether the document's metadata stream is encrypted
    /// (`/EncryptMetadata`, of a dictionary of `/V` 4 or later).
    #[must_use]
    pub const fn encrypts_metadata(&self) -> bool {
        self.encrypt_metadata
    }

    /// The permissions the file grants one who opens it with the user's
    /// password: its `/P`, by the revision's meaning of the bits
    /// ([`Permissions::from_p`]); or a new file's, as
    /// [`Handler::create`] wrote them. `/P`'s, not `/Perms`' copy, where
    /// the two disagree, as qpdf reads them: [`Fault::Perms`] says they do.
    /// A handler opened by the owner's password says them too, though the
    /// owner isn't held to them ([`Handler::owner`]); a reader honours them
    /// or not, as pdf-crypt decrypts all of a file it opens whatever they
    /// withhold.
    #[must_use]
    pub const fn permissions(&self) -> Permissions {
        self.permissions
    }

    /// What was wrong with the dictionary though it opened: `/Perms` that
    /// doesn't match or doesn't confirm the key, as a file of revision 5 or
    /// 6 can have.
    #[must_use]
    pub fn faults(&self) -> &[Fault] {
        &self.faults
    }

    /// How a stream whose own `/Crypt` filter is named `name` is
    /// encrypted: `/Identity` by name, else the dictionary's crypt filter
    /// of that name. Below `/V` 4, which has no crypt filters, as streams
    /// are, whatever the name.
    #[must_use]
    pub fn named(&self, name: &[u8]) -> Method {
        match name {
            _ if self.v < 4 => self.streams.clone(),
            b"Identity" => Method::Identity,
            _ => (self.filters.get(name))
                .map_or_else(|| Method::Unknown(name.to_vec()), Method::clone),
        }
    }

    /// The string `data` of object `id`, decrypted.
    ///
    /// # Errors
    ///
    /// An [`Error`] where it doesn't decrypt cleanly: what decrypted, if
    /// anything, and its [`Fault`]. AES ciphertext with no whole block past
    /// its IV ([`Fault::Short`]), a part block past its whole ones
    /// ([`Fault::PartBlock`]), or plaintext that isn't padded
    /// ([`Fault::Padding`]); nothing decrypted where the method isn't one
    /// ([`Fault::Method`]), or is AES that the file's key isn't for
    /// ([`Fault::Key`]).
    pub fn decrypt_string(&self, id: (u32, u16), data: &[u8]) -> Result<Vec<u8>, Error> {
        self.decrypt(&self.strings, id, data, false)
    }

    /// The data of stream `id`, decrypted: by its own `/Crypt` filter's
    /// method when it has one (`crypt`, see [`Handler::named`]), else as
    /// streams are.
    ///
    /// # Errors
    ///
    /// An [`Error`], as [`Handler::decrypt_string`] gives one, by the
    /// stream's method; white-space past a stream's whole blocks, as one
    /// whose `/Length` was recovered has, is left off, not a part block.
    pub fn decrypt_stream(
        &self,
        id: (u32, u16),
        data: &[u8],
        crypt: Option<&Method>,
    ) -> Result<Vec<u8>, Error> {
        self.decrypt(crypt.unwrap_or(&self.streams), id, data, true)
    }

    /// The string `data` of object `id`, encrypted as strings are.
    ///
    /// AES's IV is the next of `ivs`, the write's: 16 bytes from the
    /// operating system, so the same string encrypts apart each time and no
    /// IV serves two plaintexts. RC4 takes no IV, and `/Identity` and
    /// `/None` leave `data` as it is.
    ///
    /// # Errors
    ///
    /// [`Fault::Method`] when strings are encrypted by a method that isn't
    /// one, and [`Fault::Key`] when by AES that the file's key isn't for,
    /// neither drawing an IV; [`Fault::Random`] when the operating system's
    /// generator fails as AES's IV is drawn. Nothing is encrypted, and
    /// nothing is given as plaintext.
    pub fn encrypt_string(&self, id: (u32, u16), data: &[u8], ivs: &Ivs) -> Result<Vec<u8>, Fault> {
        self.encrypt(&self.strings, id, data, || ivs.next(self, id, data))
    }

    /// The data of stream `id`, encrypted: by its own `/Crypt` filter's
    /// method when it has one (`crypt`, see [`Handler::named`]), else as
    /// streams are; AES's IV the next of `ivs`, as
    /// [`Handler::encrypt_string`]'s is.
    ///
    /// # Errors
    ///
    /// [`Fault::Method`], [`Fault::Key`] and [`Fault::Random`], as
    /// [`Handler::encrypt_string`] gives them, by the stream's method.
    pub fn encrypt_stream(
        &self,
        id: (u32, u16),
        data: &[u8],
        crypt: Option<&Method>,
        ivs: &Ivs,
    ) -> Result<Vec<u8>, Fault> {
        let method = crypt.unwrap_or(&self.streams);
        self.encrypt(method, id, data, || ivs.next(self, id, data))
    }

    /// `data` of object `id` encrypted by `method`, AES's from the IV `iv`
    /// gives, which nothing else asks for, and only once AES's key is had;
    /// or [`Fault::Method`], when it's a method that isn't one,
    /// [`Fault::Key`], when it's AES that the file's key isn't for, and
    /// `iv`'s fault where it gives none.
    pub(crate) fn encrypt(
        &self,
        method: &Method,
        id: (u32, u16),
        data: &[u8],
        iv: impl FnOnce() -> Result<[u8; 16], Fault>,
    ) -> Result<Vec<u8>, Fault> {
        let aes = || {
            let cipher = self.cipher(method, id)?;
            let iv = iv()?;
            let pad = 16 - data.len() % 16;
            let mut out = Vec::with_capacity(16 + data.len() + pad);
            out.extend_from_slice(&iv);
            out.extend_from_slice(data);
            out.resize(out.len() + pad, pad as u8);
            cipher.encrypt_cbc(iv, &mut out[16..]);
            Ok(out)
        };
        match method {
            Method::Identity | Method::None => Ok(data.to_vec()),
            Method::Unknown(name) => Err(Fault::Method { name: name.clone() }),
            Method::Rc4 => Ok(rc4(&self.object_key(id, false), data)),
            Method::Aes128 | Method::Aes256 => aes(),
        }
    }

    /// `data` of object `id` decrypted by `method`, a stream's when
    /// `stream`.
    fn decrypt(
        &self,
        method: &Method,
        id: (u32, u16),
        data: &[u8],
        stream: bool,
    ) -> Result<Vec<u8>, Error> {
        match method {
            Method::Identity | Method::None => Ok(data.to_vec()),
            Method::Unknown(name) => Err(Error {
                data: None,
                fault: Fault::Method { name: name.clone() },
            }),
            Method::Rc4 => Ok(rc4(&self.object_key(id, false), data)),
            Method::Aes128 | Method::Aes256 => aes(|| self.cipher(method, id), data, stream),
        }
    }

    /// AES by `method`'s key for object `id`: AES-128's the object's (the
    /// file's from revision 5), AES-256's the file's, of `/V` 5 only, keyed
    /// once; or [`Fault::Key`], when that isn't a key of AES's length.
    fn cipher(&self, method: &Method, id: (u32, u16)) -> Result<Cow<'_, Aes>, Fault> {
        let cipher = match (method, &self.aes) {
            (Method::Aes256, _) if self.v < 5 => None,
            (_, Some(aes)) => Some(Cow::Borrowed(aes)),
            _ => Aes::new(&self.object_key(id, true)).map(Cow::Owned),
        };
        cipher.ok_or(Fault::Key {
            len: self.key.len(),
        })
    }

    /// Object `id`'s key (Algorithm 1): the file's key, its number and
    /// generation, and for AES `sAlT`, through MD5, the first n + 5 bytes
    /// up to 16. Revision 5 and later use the file's key (Algorithm 1.A).
    fn object_key(&self, (n, g): (u32, u16), aes: bool) -> Zeroizing<Vec<u8>> {
        if self.v >= 5 {
            return self.key.clone();
        }
        let mut input = Zeroizing::new(Vec::with_capacity(self.key.len() + 9));
        input.extend_from_slice(&self.key);
        input.extend_from_slice(&n.to_le_bytes()[..3]);
        input.extend_from_slice(&g.to_le_bytes());
        if aes {
            input.extend_from_slice(b"sAlT");
        }
        let digest = Zeroizing::new(md5(&input));
        Zeroizing::new(digest[..(self.key.len() + 5).min(16)].to_vec())
    }
}

/// `password`'s bytes, where they're a new file's password as
/// [`Password::prepared`](crate::Password::prepared) gives it: tagged
/// [`Encoding::Saslprep`], 1 to 127 bytes, and its own prepared form; else
/// why not.
fn prepared(password: &Encoded) -> Result<&[u8], Unusable> {
    match (password.encoding(), password.as_bytes()) {
        (Encoding::Saslprep, []) => Err(Unusable::Empty),
        (Encoding::Saslprep, bytes) if bytes.len() > 127 => {
            Err(Unusable::TooLong { len: bytes.len() })
        }
        (Encoding::Saslprep, bytes) if is_prepared(bytes) => Ok(bytes),
        (encoding, _) => Err(Unusable::Unprepared(encoding)),
    }
}

/// AES-CBC ciphertext `data` decrypted by `cipher`: its first 16 bytes
/// the IV, its padding taken off. Empty, it's empty. A stream's trailing
/// white-space, as one whose `/Length` was recovered has, is left off as
/// far as its whole blocks need (all of it, when that's all there is).
/// Shorter than an IV, it stays ciphertext; just an IV, it's empty; said.
/// A part block past the whole ones is left off, and the padding kept,
/// said; padding that isn't, kept, said.
fn aes<'a>(
    cipher: impl FnOnce() -> Result<Cow<'a, Aes>, Fault>,
    data: &[u8],
    stream: bool,
) -> Result<Vec<u8>, Error> {
    let len = data.len();
    let mut data = data;
    if stream {
        let content = (data.iter())
            .rposition(|b| !b" \t\r\n\x0c\0".contains(b))
            .map_or(0, |at| at + 1);
        let whole = content.div_ceil(16) * 16;
        data = &data[..if whole <= len { whole } else { content }];
    }
    if data.is_empty() {
        return Ok(Vec::new());
    }
    if data.len() < 16 {
        return Err(Error {
            data: None,
            fault: Fault::Short { len },
        });
    }
    let cipher = cipher().map_err(|fault| Error { data: None, fault })?;
    let extra = data.len() % 16;
    let whole = &data[..data.len() - extra];
    let iv: [u8; 16] = whole[..16].try_into().expect("a block");
    let mut plain = cipher.decrypt_cbc(iv, &whole[16..]);
    let fault = match (extra, plain.last()) {
        (0, None) => Some(Fault::Short { len }),
        (0, Some(&pad)) => {
            let pad = usize::from(pad);
            let padded = (1..=16).contains(&pad)
                && plain[plain.len() - pad..]
                    .iter()
                    .all(|&b| usize::from(b) == pad);
            match padded {
                true => {
                    plain.truncate(plain.len() - pad);
                    None
                }
                false => Some(Fault::Padding),
            }
        }
        (extra, _) => Some(Fault::PartBlock { extra }),
    };
    match fault {
        None => Ok(plain),
        Some(fault) => Err(Error {
            data: Some(plain),
            fault,
        }),
    }
}

/// What opening a file's handler takes: its dictionary's values, checked
/// and filled out.
pub(crate) struct File<'a> {
    v: i64,
    r: i64,
    /// The key's length in bytes.
    n: usize,
    o: Vec<u8>,
    u: Vec<u8>,
    oe: Vec<u8>,
    ue: Vec<u8>,
    perms: Vec<u8>,
    p: u32,
    id: &'a [u8],
    encrypt_metadata: bool,
}

impl<'a> File<'a> {
    /// `dictionary`'s values, unless they're not ones the standard
    /// security handler takes, refused for the first of these: no
    /// `/Filter` ([`Refused::Malformed`]); another handler's
    /// ([`Refused::OtherHandler`]); a `/V` and `/R` it isn't
    /// ([`Refused::Version`]); values it can't take
    /// ([`Refused::Malformed`]): `/O`, `/U` and `/P` it must have, and of
    /// `/V` 5 `/OE`, `/UE` and `/Perms`, of their types, as qpdf must, and
    /// `/O` and `/U` of 32 bytes at most below `/V` 5. Short ones are
    /// filled out with zeros, as qpdf does, and `/V` 5's long ones cut
    /// short.
    pub(crate) fn of(dictionary: &Dictionary, id: &'a [u8]) -> Result<File<'a>, Refused> {
        let refuse = |why: &str| Err(Refused::Malformed(why.to_string()));
        if dictionary.filter.is_empty() {
            // None, or not a name, where the caller leaves it empty: a
            // dictionary that's wrong (Table 20), not another handler's.
            return refuse("its security handler is /, not /Standard");
        }
        if dictionary.filter != b"Standard" {
            let name = dictionary.filter.clone();
            return Err(Refused::OtherHandler { name });
        }
        let (v, r) = (dictionary.v, dictionary.r);
        match (v, r) {
            (1 | 2 | 4, 2..=4) | (5, 5 | 6) => {}
            _ => return Err(Refused::Version { v, r }),
        }
        let mut values = vec![
            ("/O isn't a string", dictionary.o.is_some()),
            ("/U isn't a string", dictionary.u.is_some()),
            ("/P isn't an integer", dictionary.p.is_some()),
        ];
        if v == 5 {
            values.push(("/OE isn't a string", dictionary.oe.is_some()));
            values.push(("/UE isn't a string", dictionary.ue.is_some()));
            values.push(("/Perms isn't a string", dictionary.perms.is_some()));
        }
        let wrong: Vec<&str> = (values.into_iter())
            .filter_map(|(wrong, has)| (!has).then_some(wrong))
            .collect();
        if !wrong.is_empty() {
            return Err(Refused::Malformed(format!("its {}", wrong.join(", "))));
        }
        let fill = |value: &Option<Vec<u8>>, len: usize| {
            let value = value.as_deref().unwrap_or_default();
            let mut value = value[..value.len().min(len)].to_vec();
            value.resize(len, 0);
            value
        };
        let too_long = |value: &Option<Vec<u8>>| value.as_ref().is_some_and(|v| v.len() > 32);
        let (o, u) = match v {
            5 => (fill(&dictionary.o, 48), fill(&dictionary.u, 48)),
            _ if too_long(&dictionary.o) || too_long(&dictionary.u) => {
                return refuse("its /O or /U is over 32 bytes");
            }
            _ => (fill(&dictionary.o, 32), fill(&dictionary.u, 32)),
        };
        let n = match (v, r) {
            (1, _) | (_, 2) => 5,
            (2, _) => match dictionary.length {
                Some(bits @ 40..=128) if bits % 8 == 0 => (bits / 8) as usize,
                _ => 16,
            },
            (4, _) => 16,
            _ => 32,
        };
        Ok(File {
            v,
            r,
            n,
            o,
            u,
            oe: fill(&dictionary.oe, 32),
            ue: fill(&dictionary.ue, 32),
            perms: fill(&dictionary.perms, 16),
            p: dictionary.p.unwrap_or_default() as u32,
            id,
            encrypt_metadata: v < 4 || dictionary.encrypt_metadata.unwrap_or(true),
        })
    }

    /// The file's key, when `password` is the user's, and what's wrong
    /// with `/Perms` by it.
    fn user(&self, password: &[u8]) -> Option<(Zeroizing<Vec<u8>>, Option<Fault>)> {
        match self.r {
            2..=4 => {
                let key = self.key(password);
                (self.u_value(&key)[..self.compared()] == self.u[..self.compared()])
                    .then_some((key, None))
            }
            _ => {
                let password = &password[..password.len().min(127)];
                if self.hash(password, &self.u[32..40], b"")[..] != self.u[..32] {
                    return None;
                }
                let intermediate = self.hash(password, &self.u[40..48], b"");
                Some(self.unwrapped(&intermediate, &self.ue))
            }
        }
    }

    /// The file's key, when `password` is the owner's, and what's wrong
    /// with `/Perms` by it.
    fn owner(&self, password: &[u8]) -> Option<(Zeroizing<Vec<u8>>, Option<Fault>)> {
        match self.r {
            // Algorithm 7: the owner's key decrypts /O to the user's
            // password, padded, which opens the file as the user's does.
            2..=4 => {
                let key = self.owner_key(password);
                let mut round = Zeroizing::new(vec![0; key.len()]);
                let mut user = Zeroizing::new(self.o.clone());
                for i in (0..self.rounds()).rev() {
                    xored(&key, i as u8, &mut round);
                    user = Zeroizing::new(rc4(&round, &user));
                }
                let key = self.key(&user);
                (self.u_value(&key)[..self.compared()] == self.u[..self.compared()])
                    .then_some((key, None))
            }
            _ => {
                let password = &password[..password.len().min(127)];
                if self.hash(password, &self.o[32..40], &self.u[..48])[..] != self.o[..32] {
                    return None;
                }
                let intermediate = self.hash(password, &self.o[40..48], &self.u[..48]);
                Some(self.unwrapped(&intermediate, &self.oe))
            }
        }
    }

    /// How many bytes of /U a password's own is compared with: 16 from
    /// revision 3 (Algorithm 7), else all 32 (Algorithm 6).
    fn compared(&self) -> usize {
        match self.r {
            2 => 32,
            _ => 16,
        }
    }

    /// RC4's rounds over /O and /U: 20 from revision 3, else 1.
    pub(crate) fn rounds(&self) -> usize {
        match self.r {
            2 => 1,
            _ => 20,
        }
    }

    /// `password` as the revision takes it: padded or cut to 32 bytes from
    /// 2 to 4 (Algorithm 2, step a), cut to 127 for 5 and 6 (7.6.4.3.3).
    /// Two passwords it takes alike open it alike.
    fn taken(&self, password: &[u8]) -> Zeroizing<Vec<u8>> {
        match self.r {
            2..=4 => Zeroizing::new(File::padded(password).to_vec()),
            _ => Zeroizing::new(password[..password.len().min(127)].to_vec()),
        }
    }

    /// `password` padded or cut to 32 bytes (Algorithm 2, step a).
    pub(crate) fn padded(password: &[u8]) -> Zeroizing<[u8; 32]> {
        let len = password.len().min(32);
        let mut padded = Zeroizing::new(PADDING);
        padded[..len].copy_from_slice(&password[..len]);
        padded[len..].copy_from_slice(&PADDING[..32 - len]);
        padded
    }

    /// MD5 repeated 50 times over its first n bytes from revision 3,
    /// those n bytes.
    fn iterated(&self, digest: [u8; 16]) -> Zeroizing<Vec<u8>> {
        let mut digest = Zeroizing::new(digest);
        if self.r >= 3 {
            for _ in 0..50 {
                *digest = md5(&digest[..self.n.min(16)]);
            }
        }
        Zeroizing::new(digest[..self.n.min(16)].to_vec())
    }

    /// The file's key from the user's `password` (Algorithm 2).
    pub(crate) fn key(&self, password: &[u8]) -> Zeroizing<Vec<u8>> {
        let len = 32 + self.o.len() + 4 + self.id.len() + 4;
        let mut input = Zeroizing::new(Vec::with_capacity(len));
        input.extend_from_slice(&File::padded(password)[..]);
        input.extend_from_slice(&self.o);
        input.extend_from_slice(&self.p.to_le_bytes());
        input.extend_from_slice(self.id);
        if self.r >= 4 && !self.encrypt_metadata {
            input.extend_from_slice(&[0xff; 4]);
        }
        self.iterated(md5(&input))
    }

    /// The RC4 key /O is encrypted by, from the owner's `password`
    /// (Algorithm 3, steps a to d).
    pub(crate) fn owner_key(&self, password: &[u8]) -> Zeroizing<Vec<u8>> {
        self.iterated(md5(&File::padded(password)[..]))
    }

    /// What /U is for the file's `key` (Algorithms 4 and 5): its first 16
    /// bytes from revision 3, as only they're compared.
    pub(crate) fn u_value(&self, key: &[u8]) -> Zeroizing<Vec<u8>> {
        match self.r {
            2 => Zeroizing::new(rc4(key, &PADDING)),
            _ => {
                let mut value = Zeroizing::new(md5(&[&PADDING[..], self.id].concat()).to_vec());
                let mut round = Zeroizing::new(vec![0; key.len()]);
                for i in 0..20u8 {
                    xored(key, i, &mut round);
                    value = Zeroizing::new(rc4(&round, &value));
                }
                value
            }
        }
    }

    /// Revision 5's and 6's hash of `password`, `salt` and `udata`
    /// (Algorithm 2.B; revision 5's, SHA-256 alone).
    fn hash(&self, password: &[u8], salt: &[u8], udata: &[u8]) -> Zeroizing<Vec<u8>> {
        hash(self.r, password, salt, udata)
    }

    /// The file's key, `wrapped` (/OE or /UE) by AES-256 in CBC from a zero
    /// IV, with no padding, under `intermediate`; and /Perms checked
    /// against it: [`Fault::Unconfirmed`] without `adb`, else
    /// [`Fault::Perms`] when its /P or /EncryptMetadata isn't the
    /// dictionary's.
    fn unwrapped(
        &self,
        intermediate: &[u8],
        wrapped: &[u8],
    ) -> (Zeroizing<Vec<u8>>, Option<Fault>) {
        let cipher = Aes::new(&intermediate[..32]).expect("32 bytes");
        let key = Zeroizing::new(cipher.decrypt_cbc([0; 16], wrapped));
        let mut perms: [u8; 16] = self.perms.clone().try_into().expect("16 bytes");
        Aes::new(&key).expect("32 bytes").decrypt(&mut perms);
        let metadata = if self.encrypt_metadata { b'T' } else { b'F' };
        let expected = [&self.p.to_le_bytes()[..], &[0xff; 4], &[metadata]].concat();
        let fault = match (&perms[9..12], &perms[..9]) {
            (b"adb", values) if values == expected => None,
            (b"adb", _) => Some(Fault::Perms),
            _ => Some(Fault::Unconfirmed),
        };
        (key, fault)
    }
}

/// `dictionary`'s `/U` and `/UE`, `/O` and `/OE` for the file's `key` and
/// the user's password and the owner's, each cut to 127 bytes, by its
/// revision's hash, 5's or 6's (Algorithms 8 and 9, as revision 5 has them
/// too); `salts` the user's validation and key salts, then the owner's.
/// And `/Perms` (Algorithm 10): the dictionary's `/P` and
/// `/EncryptMetadata`, `adb` and `rand`, encrypted by the key.
pub(crate) fn seal(
    dictionary: &mut Dictionary,
    key: &[u8],
    (user, owner): (&[u8], &[u8]),
    salts: &[[u8; 8]; 4],
    rand: [u8; 4],
) {
    let r = dictionary.r;
    let [uv, uk, ov, ok] = salts;
    // The key, encrypted where it is, so that it holds the key only until
    // then: AES-256 in CBC from a zero IV, without padding, under the hash.
    let wrap = |intermediate: &[u8]| {
        let mut wrapped = key.to_vec();
        Aes::new(&intermediate[..32])
            .expect("32 bytes")
            .encrypt_cbc([0; 16], &mut wrapped);
        wrapped
    };
    let user = &user[..user.len().min(127)];
    let owner = &owner[..owner.len().min(127)];
    let u = [&hash(r, user, uv, b"")[..], uv, uk].concat();
    dictionary.ue = Some(wrap(&hash(r, user, uk, b"")));
    dictionary.o = Some([&hash(r, owner, ov, &u)[..], ov, ok].concat());
    dictionary.oe = Some(wrap(&hash(r, owner, ok, &u)));
    dictionary.u = Some(u);
    let p = dictionary.p.unwrap_or_default() as u32;
    let metadata = match dictionary.encrypt_metadata.unwrap_or(true) {
        true => b'T',
        false => b'F',
    };
    let mut perms: [u8; 16] = [&p.to_le_bytes()[..], &[0xff; 4], &[metadata], b"adb", &rand]
        .concat()
        .try_into()
        .expect("16 bytes");
    Aes::new(key).expect("32 bytes").encrypt(&mut perms);
    dictionary.perms = Some(perms.to_vec());
}

/// Revision 5's and 6's hash (Algorithm 2.B): SHA-256 of `password`,
/// `salt` and `udata`; and from revision 6, rounds of AES-128 and SHA-2
/// over it until at least 64, and the last byte of the round's AES no more
/// than its number less 32, the starting hash round 0.
pub(crate) fn hash(r: i64, password: &[u8], salt: &[u8], udata: &[u8]) -> Zeroizing<Vec<u8>> {
    #[cfg(test)]
    HASHED.with(|hashed| hashed.set(hashed.get() + 1));
    let input = Zeroizing::new([password, salt, udata].concat());
    let mut k = Zeroizing::new(sha256(&input).to_vec());
    if r < 6 {
        return k;
    }
    let mut round = 0u32;
    loop {
        round += 1;
        let block = Zeroizing::new([password, &k, udata].concat());
        // K1, 64 times the block, AES-encrypted where it is: E.
        let mut e = Zeroizing::new(block.repeat(64));
        let cipher = Aes::new(&k[..16]).expect("16 bytes");
        let iv = Zeroizing::new(<[u8; 16]>::try_from(&k[16..32]).expect("16 bytes"));
        cipher.encrypt_cbc(*iv, &mut e);
        let which = e[..16].iter().map(|&b| u32::from(b)).sum::<u32>() % 3;
        k = Zeroizing::new(match which {
            0 => sha256(&e).to_vec(),
            1 => sha384(&e).to_vec(),
            _ => sha512(&e).to_vec(),
        });
        if round >= 64 && u32::from(*e.last().expect("a block")) <= round - 32 {
            break;
        }
    }
    k.truncate(32);
    k
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has hashed by revision 5's or 6's hash:
    /// the tests' count of what opening costs, a thread's own, as the tests
    /// run on threads that each hash.
    pub(crate) static HASHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `key` with each byte XORed by `by`, into `round`, its length: an RC4
/// round's key over /O and /U (Algorithms 3, 5 and 7).
pub(crate) fn xored(key: &[u8], by: u8, round: &mut [u8]) {
    for (r, k) in round.iter_mut().zip(key) {
        *r = k ^ by;
    }
}

/// How strings and streams are encrypted, and the crypt filters by name
/// (the first of a name), for a dictionary of version `v`.
fn methods(dictionary: &Dictionary, v: i64) -> (Method, Method, BTreeMap<Vec<u8>, Method>) {
    if v < 4 {
        return (Method::Rc4, Method::Rc4, BTreeMap::new());
    }
    let mut filters = BTreeMap::new();
    for CryptFilter { name, method } in &dictionary.crypt_filters {
        let method = match method.as_deref() {
            None => Method::Identity,
            Some(b"None") => Method::None,
            Some(b"V2") => Method::Rc4,
            Some(b"AESV2") => Method::Aes128,
            Some(b"AESV3") => Method::Aes256,
            Some(other) => Method::Unknown(other.to_vec()),
        };
        filters.entry(name.clone()).or_insert(method);
    }
    let by = |name: &Option<Vec<u8>>| match name.as_deref() {
        None | Some(b"Identity") => Method::Identity,
        Some(name) => {
            (filters.get(name)).map_or_else(|| Method::Unknown(name.to_vec()), Method::clone)
        }
    };
    (by(&dictionary.str_f), by(&dictionary.stm_f), filters)
}
