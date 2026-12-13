//! Where a color space departs from ISO 32000-2. A space's reading goes on past
//! each [`Fault`], told to a sink, pdf-objects'
//! [`Sink<Fault>`](pdf_objects::fault::Sink), with where it is, a
//! [`Place`](pdf_objects::fault::Place): the numbered object it's in, none
//! where a reading began in a value written in place and hasn't reached one
//! yet, and where it was written. Nothing told changes what's read: the space
//! given is the same whatever the sink, an `Err` included, and a sink that
//! doesn't want faults, `()`, has none looked for; a `Vec` keeps each with its
//! place.

use pdf_objects::ObjectId;

/// A place where a color space isn't what ISO 32000-2 says it is. Each names
/// its clause, but for the caps, which are ours. What a space holds where it's
/// at fault is on its field: none, unless it says otherwise.
///
/// `#[non_exhaustive]`, as faults are found in files rather than designed,
/// so one can join it in a minor release, a match on it needing a wildcard.
/// Its variants aren't, each field the whole of what it says (a position, an
/// object), so one is built by a literal, as a test compares with it, and a
/// fault that says more joins as a variant of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// A value that's neither a name nor an array that begins with one
    /// (8.6.3), or a reference to nothing where a space was asked for. No
    /// space is given.
    #[error("not a color space")]
    NotASpace,
    /// A name that no family has (8.6.3, Table 61). No space is given: where a
    /// resources dictionary names a space, the name is looked up there
    /// ([`Spaces`](crate::Spaces)) before it's a family at all.
    #[error("a color space of no family")]
    UnknownFamily,
    /// `G`, `RGB`, `CMYK` or `I` for a family's name, which only an inline
    /// image may write (8.9.7, Table 92). It's read as the family, and the
    /// reader of an inline image ignores this.
    #[error("a family's name abbreviated outside an inline image")]
    Abbreviated,
    /// An array with more elements than its family has (8.6.3, and each
    /// family's clause). The rest aren't read.
    #[error("a color space has elements past its family's")]
    ExtraElements,
    /// An array too short for what its family has: the element at this
    /// position isn't there (8.6.3, and each family's clause).
    #[error("a color space has no element {element}")]
    Missing {
        /// Its position in the array, the family's name being at 0.
        element: usize,
    },
    /// A CalGray, CalRGB or Lab dictionary's `/WhitePoint` that isn't three
    /// numbers with the first and last above 0 and the second 1 (8.6.5.2,
    /// Table 62; 8.6.5.3, Table 63; 8.6.5.4, Table 64). Three numbers are held
    /// whatever they are. So is told, past ISO 32000-2, a first or last above 0
    /// that PDFium's 32-bit reading makes 0, as `[99999999999 1 1]`: PDFium loads no
    /// such space, and a space with no fault told counts as it counts
    /// ([`Space`](crate::Space)).
    #[error("a /WhitePoint isn't three numbers, the first and last above 0, the second 1")]
    WhitePoint,
    /// A `/BlackPoint` that isn't three numbers of at least 0 (Tables 62 to
    /// 64). Told only to a sink that wants faults.
    #[error("a /BlackPoint isn't three numbers of at least 0")]
    BlackPoint,
    /// A `/Gamma` that isn't what its family has: a number above 0 for CalGray
    /// (Table 62), three numbers for CalRGB (Table 63). Told only to a sink
    /// that wants faults.
    #[error("a /Gamma isn't what its family has")]
    Gamma,
    /// A CalRGB `/Matrix` that isn't nine numbers (Table 63). Told only to a
    /// sink that wants faults.
    #[error("a /Matrix isn't nine numbers")]
    Matrix,
    /// A Lab `/Range` that isn't four numbers, each pair's first at most its
    /// second (Table 64). Told only to a sink that wants faults.
    #[error("a Lab /Range isn't two pairs of numbers, each in order")]
    LabRange,
    /// An ICCBased space whose second element isn't a stream (8.6.5.5).
    #[error("an ICCBased space's profile isn't a stream")]
    IccNotStream,
    /// A profile stream's `/N` that isn't the integer 1, 3 or 4 (Table 65).
    #[error("a profile stream's /N isn't 1, 3 or 4")]
    IccComponents,
    /// A profile stream's `/Alternate` that's a Pattern space or doesn't have
    /// `/N` components (Table 65). It's held all the same.
    #[error("a profile stream's /Alternate isn't a space it can have")]
    IccAlternate,
    /// A profile stream's `/Range` that isn't two numbers for each of `/N`
    /// components (Table 65). Told only to a sink that wants faults.
    #[error("a profile stream's /Range isn't two numbers for each component")]
    IccRange,
    /// An Indexed space's base that's an Indexed or a Pattern space (8.6.6.3).
    /// It's held all the same.
    #[error("an Indexed space's base is an Indexed or a Pattern space")]
    BaseSpecial,
    /// An Indexed space's high value that isn't an integer from 0 to 255
    /// (8.6.6.3).
    #[error("an Indexed space's high value isn't an integer from 0 to 255")]
    Hival,
    /// An Indexed space's table that's neither a string nor a stream (8.6.6.3).
    #[error("an Indexed space's table is neither a string nor a stream")]
    LookupKind,
    /// An Indexed space's table, a string, that isn't one byte for each
    /// component of the base for each index up to the high value (8.6.6.3). A
    /// stream's data isn't read, and a string a reader couldn't decrypt can't
    /// be told. Told only to a sink that wants faults.
    #[error("an Indexed space's table isn't as long as its base and high value say")]
    LookupLength,
    /// A Separation space's colorant, or an element of a DeviceN space's names,
    /// that isn't a name (8.6.6.4, 8.6.6.5). An element of a DeviceN space's
    /// is counted all the same, among
    /// [`DeviceN::components`](crate::DeviceN::components).
    #[error("a colorant isn't a name")]
    ColorantName,
    /// A Separation or DeviceN space's alternate that's a special space
    /// (8.6.6.4, 8.6.6.5). It's held all the same.
    #[error("an alternate space is a special space")]
    AlternateSpecial,
    /// A tint transform that's neither a dictionary nor a stream (8.6.6.4,
    /// 8.6.6.5; 7.10). Told only to a sink that wants faults.
    #[error("a tint transform isn't a function")]
    TintNotFunction,
    /// A tint transform that doesn't load, by its dictionary alone, or doesn't
    /// take one input for each component and give one output for each of its
    /// alternate's (8.6.6.4, 8.6.6.5). Told only to a sink that wants faults.
    #[error("a tint transform's inputs and outputs aren't its space's")]
    TintShape,
    /// A DeviceN space's names that aren't an array (8.6.6.5).
    #[error("a DeviceN space's names aren't an array")]
    NamesNotArray,
    /// A DeviceN space's names, none of them (8.6.6.5).
    #[error("a DeviceN space has no names")]
    NamesEmpty,
    /// A colorant among a DeviceN space's names a second time, which only
    /// `None` may be (8.6.6.5). Told only to a sink that wants faults.
    #[error("a DeviceN space names a colorant twice")]
    ColorantRepeated,
    /// `All` among a DeviceN space's names (8.6.6.5). Told only to a sink that
    /// wants faults.
    #[error("a DeviceN space names All")]
    AllInDeviceN,
    /// `None` among an NChannel space's names (8.6.6.5, with its erratum 309).
    /// Told only to a sink that wants faults.
    #[error("an NChannel space names None")]
    NoneInNChannel,
    /// An attributes dictionary's `/Subtype` that's neither `DeviceN` nor
    /// `NChannel` (Table 70).
    #[error("an attributes dictionary's /Subtype is neither DeviceN nor NChannel")]
    AttributesSubtype,
    /// An entry of a `/Colorants` dictionary that isn't a Separation space of
    /// the colorant its key names (Table 70). Told only to a sink that wants
    /// faults, or by [`Attributes::separations`](crate::Attributes::separations).
    #[error("an entry of /Colorants isn't a Separation space of its key")]
    ColorantNotSeparation,
    /// A spot colorant of an NChannel space that `/Colorants` has no entry for
    /// (8.6.6.5, Table 70): a name its process dictionary doesn't list, and not
    /// `Cyan`, `Magenta`, `Yellow` or `Black`. Told only to a sink that wants
    /// faults.
    #[error("an NChannel space's spot colorant has no entry in /Colorants")]
    ColorantUndefined,
    /// A process dictionary's `/ColorSpace` that's missing, a special space or
    /// Lab (Table 71). A space that's written is held all the same.
    #[error("a process dictionary's /ColorSpace isn't a space it can have")]
    ProcessSpace,
    /// A process dictionary's `/Components` that's missing or isn't a name for
    /// each of its space's components (Table 71).
    #[error("a process dictionary's /Components isn't a name for each component")]
    ProcessComponents,
    /// A Pattern space whose underlying space is a Pattern space (8.7.3.3). It's
    /// held all the same.
    #[error("a Pattern space's underlying space is a Pattern space")]
    UnderlyingPattern,
    /// A parameter that's no dictionary where its family has one: a CIE-based
    /// space's (8.6.5.1), and a DeviceN space's attributes, `/Colorants`,
    /// `/Process` or `/MixingHints` (Table 70). A stream's dictionary is held
    /// as the parameter of a CIE-based space, as PDFium reads it.
    #[error("a color space's parameter isn't a dictionary")]
    NotADictionary,
    /// A reference to an object that's a reference, where a function is read
    /// by PDFium's rules, which stop at one: no clause forbids it (7.3.10), and
    /// ISO 32000-2's rules read through it, telling nothing.
    #[error("a reference to an object that's a reference")]
    Chained,
    /// A reference to what's already on the way down to it, a space held in
    /// itself. No clause sets this, as no clause has a space hold a space
    /// that's itself: what's there isn't read.
    #[error("a color space reaches itself")]
    Loop,
    /// Nested deeper than a space is read ([`SPACE_DEPTH`](crate::SPACE_DEPTH)):
    /// what's there isn't read. ISO 32000-2 sets no such cap.
    #[error("a color space nests deeper than it's read")]
    TooDeep,
    /// More looked up than is left of the call's work
    /// ([`Bounds::work`](pdf_objects::limits::Bounds::work)): what's left isn't
    /// read. Told once of what a space holds, once of what its checks read,
    /// which have an allowance of their own as large. ISO 32000-2 sets no such
    /// cap.
    #[error("a color space takes more looked up than it's read with")]
    TooManyVisits,
    /// A reference to an object the file lists but whose bytes aren't that
    /// object, or that doesn't lead to it: read as no object, as 7.3.10 has a
    /// reference to nothing, though the file meant one.
    #[error("{id} R doesn't read")]
    Damaged {
        /// The object.
        id: ObjectId,
    },
    /// A value read as a function that's neither a dictionary nor a stream
    /// (7.10.1), or a reference to nothing.
    #[error("not a function")]
    NotAFunction,
    /// A function's `/FunctionType` that's missing or not 0, 2, 3 or 4
    /// (7.10.1, Table 38).
    #[error("a function's /FunctionType isn't 0, 2, 3 or 4")]
    FunctionType,
    /// A Type 0 or Type 4 function that's a dictionary rather than a stream
    /// (7.10.2, 7.10.5).
    #[error("a Type 0 or Type 4 function isn't a stream")]
    FunctionNotStream,
    /// A Type 2 or Type 3 function that's a stream rather than a dictionary
    /// (7.10.1, Table 38). Its dictionary is read all the same.
    #[error("a Type 2 or Type 3 function is a stream")]
    FunctionStream,
    /// A function's `/Domain` that's missing, empty, odd-length, not numbers,
    /// or has a pair out of order (`Domain[2i] > Domain[2i + 1]`; Table 38).
    #[error("a function's /Domain isn't ordered pairs of numbers")]
    FunctionDomain,
    /// A function's `/Range` that's missing where required (Type 0 and Type 4),
    /// empty, odd-length, not numbers, or has a pair out of order (Table 38).
    #[error("a function's /Range isn't ordered pairs of numbers")]
    FunctionRange,
    /// A Type 0 sampled function's `/Size` that's missing, not one positive
    /// integer per input, or empty (7.10.2, Table 39).
    #[error("a sampled function's /Size isn't a positive integer per input")]
    SampleSize,
    /// A Type 0 sampled function's `/BitsPerSample` that's missing or not
    /// 1, 2, 4, 8, 12, 16, 24 or 32 (Table 39).
    #[error("a sampled function's /BitsPerSample isn't 1, 2, 4, 8, 12, 16, 24 or 32")]
    BitsPerSample,
    /// A Type 0 sampled function's `/Order` that's neither 1 nor 3 (Table 39).
    #[error("a sampled function's /Order is neither 1 nor 3")]
    SampleOrder,
    /// A Type 0 or Type 3 function's `/Encode` that isn't two numbers per input
    /// or subfunction (Table 39, Table 41).
    #[error("a function's /Encode isn't two numbers per input or subfunction")]
    FunctionEncode,
    /// A Type 0 sampled function's `/Decode` that isn't two numbers per output
    /// (Table 39).
    #[error("a sampled function's /Decode isn't two numbers per output")]
    SampleDecode,
    /// A Type 0 sampled function stream whose decoded bytes hold fewer bits
    /// than `/Size`, `/BitsPerSample` and `/Range` require (7.10.2).
    #[error("a sampled function's stream is shorter than its sample table")]
    SampleDataLength,
    /// A Type 0 sampled function whose sample values would take more than is
    /// left of the call's memory
    /// ([`Bounds::memory`](pdf_objects::limits::Bounds::memory)), 4 bytes each,
    /// or whose stream decodes to more than one may come to.
    #[error("a sampled function exceeds the sample cap")]
    TooManySamples,
    /// A Type 2 exponential function's `/N` that's missing, not a number, or
    /// undefined on its `/Domain` (negative domain with non-integer `/N`, or
    /// domain containing 0 with `/N < 0`; 7.10.3, Table 40).
    #[error("an exponential function's /N isn't valid for its /Domain")]
    Exponent,
    /// A Type 2 exponential function's `/C0` or `/C1` that isn't an array of
    /// numbers matching the function's output count (Table 40).
    #[error("an exponential function's /C0 or /C1 isn't a matching number array")]
    ExponentialEndpoints,
    /// A Type 3 stitching function's `/Functions` that's missing, empty, or
    /// holds subfunctions that fail to load or disagree on input/output counts
    /// (7.10.4, Table 41).
    #[error("a stitching function's /Functions don't form a valid 1-input family")]
    StitchFunctions,
    /// A Type 3 stitching function's `/Bounds` that's missing, wrong length,
    /// not numbers, or out of order within `/Domain` (Table 41).
    #[error("a stitching function's /Bounds aren't ordered numbers within /Domain")]
    StitchBounds,
    /// A Type 4 PostScript calculator stream that doesn't parse as `{ ... }` in
    /// the ISO 32000-2 §7.10.5 Table 42 subset.
    #[error("a PostScript calculator stream isn't valid Table 42 syntax")]
    PostScriptSyntax,
    /// A Type 4 PostScript calculator stream that holds more than
    /// [`POSTSCRIPT_OPS`](crate::POSTSCRIPT_OPS) tokens, or decodes to more
    /// than one stream may come to.
    #[error("a PostScript calculator stream exceeds the operation cap")]
    TooManyOps,
    /// An ICCBased stream whose ICC profile is unreadable, malformed, or
    /// disagrees with `/N` (8.6.5.5). Evaluation falls back to `/Alternate` or
    /// the device space for `/N`.
    #[error("an ICCBased stream's ICC profile is invalid or mismatches /N")]
    IccProfile,
    /// A function that keeps more than is left of the call's memory
    /// ([`Bounds::memory`](pdf_objects::limits::Bounds::memory)): each one
    /// read is charged what it keeps of its own, itself and its arrays (its
    /// subfunctions each as they're read, and a sampled function's values as
    /// [`TooManySamples`](Fault::TooManySamples) has them), so one that names
    /// the same subfunction many times, kept once for each, is bounded by
    /// what it keeps as well as by what it looks up. What's left isn't read.
    /// Told once of a function read. ISO 32000-2 sets no such cap.
    #[error("a function keeps more than the memory it's read with")]
    TooMuchKept,
}

crate::kinds::kinds! {
    /// Which of [`Fault`]'s variants a fault is, without what the variant
    /// holds ([`Fault::kind`]): what a caller that tells each kind once, or
    /// names it, keys on, where a match on [`Fault`] would name each field.
    /// Each has a [`name`](FaultKind::name), and [`ALL`](FaultKind::ALL)
    /// lists them.
    ///
    /// `#[non_exhaustive]`, as [`Fault`] is: a kind joins it with its fault.
    Fault => FaultKind {
        NotASpace => "not-a-space",
        UnknownFamily => "unknown-family",
        Abbreviated => "abbreviated",
        ExtraElements => "extra-elements",
        Missing => "missing",
        WhitePoint => "white-point",
        BlackPoint => "black-point",
        Gamma => "gamma",
        Matrix => "matrix",
        LabRange => "lab-range",
        IccNotStream => "icc-not-stream",
        IccComponents => "icc-components",
        IccAlternate => "icc-alternate",
        IccRange => "icc-range",
        BaseSpecial => "base-special",
        Hival => "hival",
        LookupKind => "lookup-kind",
        LookupLength => "lookup-length",
        ColorantName => "colorant-name",
        AlternateSpecial => "alternate-special",
        TintNotFunction => "tint-not-function",
        TintShape => "tint-shape",
        NamesNotArray => "names-not-array",
        NamesEmpty => "names-empty",
        ColorantRepeated => "colorant-repeated",
        AllInDeviceN => "all-in-device-n",
        NoneInNChannel => "none-in-n-channel",
        AttributesSubtype => "attributes-subtype",
        ColorantNotSeparation => "colorant-not-separation",
        ColorantUndefined => "colorant-undefined",
        ProcessSpace => "process-space",
        ProcessComponents => "process-components",
        UnderlyingPattern => "underlying-pattern",
        NotADictionary => "not-a-dictionary",
        Chained => "chained",
        Loop => "loop",
        TooDeep => "too-deep",
        TooManyVisits => "too-many-visits",
        Damaged => "damaged",
        NotAFunction => "not-a-function",
        FunctionType => "function-type",
        FunctionNotStream => "function-not-stream",
        FunctionStream => "function-stream",
        FunctionDomain => "function-domain",
        FunctionRange => "function-range",
        SampleSize => "sample-size",
        BitsPerSample => "bits-per-sample",
        SampleOrder => "sample-order",
        FunctionEncode => "function-encode",
        SampleDecode => "sample-decode",
        SampleDataLength => "sample-data-length",
        TooManySamples => "too-many-samples",
        Exponent => "exponent",
        ExponentialEndpoints => "exponential-endpoints",
        StitchFunctions => "stitch-functions",
        StitchBounds => "stitch-bounds",
        PostScriptSyntax => "post-script-syntax",
        TooManyOps => "too-many-ops",
        IccProfile => "icc-profile",
        TooMuchKept => "too-much-kept",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind's name is its variant's in kebab case, and no two are
    /// alike; a fault's kind is its variant, whatever it holds.
    #[test]
    fn each_kind_is_named_as_its_variant() {
        crate::kinds::assert_named(FaultKind::ALL, FaultKind::name);
        assert_eq!(FaultKind::ALL.len(), 60);
        assert_eq!(Fault::IccRange.kind(), FaultKind::IccRange);
        assert_eq!(Fault::IccRange.kind().name(), "icc-range");
        let missing = [Fault::Missing { element: 1 }, Fault::Missing { element: 2 }];
        assert_eq!(missing[0].kind(), missing[1].kind());
        assert_eq!(missing[0].kind(), FaultKind::Missing);
        assert_ne!(missing[0].kind(), Fault::Matrix.kind());
    }
}
