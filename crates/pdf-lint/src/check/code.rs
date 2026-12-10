//! A finding's code ([`Code`]): a name for the kind of thing it says, which
//! stays as it is where its value's words may change, for a reader that
//! groups findings or acts on one kind of them. Each crate whose reading
//! tells a check faults names their kinds (its `FaultKind`, pdf-linearize's
//! `FindingKind`, and the two lists that are fieldless already,
//! pdf-content-streams' `ErrorKind` and pdf-structure's `KeptOut`); a check
//! places each kind ([`Kinded`], and each module's `placement`): what its
//! findings are found at, what it counts as not checked, and what it
//! leaves to the walk or the reader. A kind no placement names is
//! `Unplaced`, which a test fails on, so that a kind a crate adds is placed
//! before a check meets it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::hash::Hash;
use std::sync::OnceLock;

use super::Rule;

/// What kind of thing a [`Finding`](super::Finding) says, as a name that
/// stays as it is: its rule's name ([`Rule::name`]), and, for a finding in
/// the words of the crate whose reading told it, a `/` and the kind's name
/// after it.
///
/// - **The rule's name alone,** as `missing` or `operands`: a finding by
///   the model's rules, one the checker words itself, and one that says
///   why an object doesn't read, or an XMP packet isn't XML, in the
///   reader's words.
/// - **`{rule}/{kind}`,** as `font/widths-length`: a kind of fault a read
///   of a font (`font`), a color space (`color-space`), the page tree
///   (`page-tree`), a name or number tree (`tree`), an XMP packet (`xmp`),
///   content (`content`) or the file itself (`reader`) tells, of
///   pdf-linearize's check's findings (`linearization`), or of what ISO
///   32000-2 keeps out of an object stream (`packed`). The kind's name is
///   its variant's in the crate that tells it, in kebab case: pdf-fonts'
///   `Fault::WidthsLength` is `widths-length`.
/// - **`content/stop/{kind}`,** as `content/stop/hex-string`: what stops
///   content being read, pdf-content-streams' `ErrorKind`, apart from the
///   places ISO 32000-2 reads it otherwise, its `Fault`, as a name may be
///   in both (`content/hex-string` is a hex string with a byte that's no
///   hex digit).
///
/// No two kinds of finding have one code. A code doesn't say everything a
/// value does: two findings of one code may differ in their words, as a
/// fault that holds another crate's fault says that one's (`reader/parse`
/// is every fault the parser tells of an object).
///
/// [`Code::all`] lists them, as this version of the crate has them. From
/// one version to the next a code stays as it is: one renamed, or no
/// longer given, is a breaking change of this crate's, made only in a
/// release that may break and named in its changelog, whichever crate
/// renamed the kind; a code that comes, with a rule or a kind, is not.
///
/// Made only by a check. It prints as its text ([`Code::as_str`]), and
/// orders as its text does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code(Cow<'static, str>);

impl Code {
    /// Its text, as a report writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Every code a finding of a file can have, in their order, each once:
    /// each rule's name, but of a rule whose every finding has a kind's (a
    /// color space's, a font's, the page tree's, the reader's and a
    /// linearization's), and the code of each kind of fault a check finds.
    /// Made once, when first asked for.
    ///
    /// ```
    /// use pdf_lint::Code;
    ///
    /// let codes: Vec<&str> = Code::all().iter().map(Code::as_str).collect();
    /// assert!(codes.is_sorted());
    /// for code in ["missing", "font/widths-length", "content/stop/string"] {
    ///     assert!(codes.contains(&code));
    /// }
    /// // Every finding in a font's reader's words has its kind's code.
    /// assert!(!codes.contains(&"font"));
    /// ```
    #[must_use]
    pub fn all() -> &'static [Code] {
        static ALL: OnceLock<Vec<Code>> = OnceLock::new();
        ALL.get_or_init(|| {
            let codes: BTreeSet<Code> = every().into_iter().collect();
            codes.into_iter().collect()
        })
    }

    /// `rule`'s name alone: of a finding by the model's rules, in the
    /// checker's own words, or in the words of an error that has no kind.
    pub(crate) const fn of(rule: Rule) -> Code {
        Code(Cow::Borrowed(rule.name()))
    }

    /// `rule`'s name, `/`, and `kind`, the name of a kind of fault of the
    /// crate whose reading told the finding.
    pub(crate) fn kind(rule: Rule, kind: &str) -> Code {
        Code(Cow::Owned(format!("{}/{kind}", rule.name())))
    }

    /// `rule`'s name, `/stop/`, and `kind`, the name of a kind of what
    /// stops a read, apart from the kinds of fault it goes on past
    /// ([`Code::kind`]), where a name may be in both.
    pub(crate) fn stop(rule: Rule, kind: &str) -> Code {
        Code(Cow::Owned(format!("{}/stop/{kind}", rule.name())))
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A fault of a crate whose reading a check keeps what's told by
/// ([`Kept`](super::kept::Kept)), which says its kind: its variant,
/// whatever the variant holds, by which each object's is kept and found
/// once.
pub(crate) trait Kinded {
    /// Its crate's kind of it.
    type Kind: Copy + Eq + Hash;

    /// Which kind it is.
    fn kind(&self) -> Self::Kind;
}

impl Kinded for pdf_color::Fault {
    type Kind = pdf_color::FaultKind;

    fn kind(&self) -> Self::Kind {
        pdf_color::Fault::kind(self)
    }
}

impl Kinded for pdf_fonts::Fault {
    type Kind = pdf_fonts::FaultKind;

    fn kind(&self) -> Self::Kind {
        pdf_fonts::Fault::kind(self)
    }
}

impl Kinded for pdf_semantics::Fault {
    type Kind = pdf_semantics::FaultKind;

    fn kind(&self) -> Self::Kind {
        pdf_semantics::Fault::kind(self)
    }
}

impl Kinded for pdf_linearize::check::Finding {
    type Kind = pdf_linearize::check::FindingKind;

    fn kind(&self) -> Self::Kind {
        pdf_linearize::check::Finding::kind(self)
    }
}

/// Whether every finding of `rule` is in the words of a crate's fault, so
/// that each has a kind's code and none the rule's name alone: a color
/// space's, a font's, the page tree's, the reader's and a linearization's.
fn of_kinds_alone(rule: Rule) -> bool {
    matches!(
        rule,
        Rule::ColorSpace | Rule::Font | Rule::PageTree | Rule::Reader | Rule::Linearization
    )
}

/// Every code a finding of a file can have, in no order ([`Code::all`]
/// sorts them): each rule's name, but of a rule whose every finding has a
/// kind's ([`of_kinds_alone`]), and the code of each kind a placement says
/// is found. Not held to one each: a test fails on a code given twice.
fn every() -> Vec<Code> {
    use super::{color, content, fonts, linearization, structure};

    let rules = Rule::ALL.iter().filter(|&&rule| !of_kinds_alone(rule));
    let mut codes: Vec<Code> = rules.map(|&rule| Code::of(rule)).collect();
    let color = pdf_color::FaultKind::ALL.iter();
    codes.extend(color.filter_map(|&kind| color::found(kind)));
    let fonts = pdf_fonts::FaultKind::ALL.iter();
    codes.extend(fonts.filter_map(|&kind| fonts::found(kind)));
    let structures = pdf_semantics::FaultKind::ALL.iter();
    codes.extend(structures.filter_map(|&kind| structure::found(kind)));
    let faults = pdf_content_streams::fault::FaultKind::ALL.iter();
    codes.extend(faults.filter_map(|&kind| content::found(kind)));
    let stops = pdf_content_streams::ErrorKind::ALL.iter();
    codes.extend(stops.filter_map(|&kind| content::found_stop(kind)));
    let linearization = pdf_linearize::check::FindingKind::ALL.iter();
    codes.extend(linearization.filter_map(|&kind| linearization::found(kind)));
    let reader = crate::bytes::FaultKind::ALL.iter();
    codes.extend(reader.filter_map(|&kind| super::found_read(kind)));
    let packed = pdf_structure::write::KeptOut::ALL.iter();
    codes.extend(packed.filter_map(|&kind| super::found_packed(kind)));
    codes
}

/// Holds each of `findings` to its code: its rule's name, or that, `/` and
/// more, and one of [`Code::all`]'s, or, of a document a decoder read for
/// the reader, as only the crate's tests check one, one of the reader's
/// kinds that only such a document has
/// ([`decoded_alone`](super::decoded_alone)). A check's tests and the fuzz
/// target hold every report a check makes to it.
#[cfg(any(test, fuzzing))]
pub(crate) fn held(findings: &[super::Finding]) {
    let listed = Code::all();
    for finding in findings {
        let (code, rule) = (finding.code.as_str(), finding.rule.name());
        let more = code.strip_prefix(rule);
        assert!(
            more.is_some_and(|more| more.is_empty() || more.starts_with('/')),
            "{finding}: its code, {code}, isn't its rule's"
        );
        assert!(
            listed.binary_search(&finding.code).is_ok()
                || super::decoded_alone().any(|decoded| decoded == finding.code),
            "{finding}: its code, {code}, isn't one a finding can have"
        );
    }
}

#[cfg(test)]
mod tests {
    //! Every kind of every crate's faults is placed, and the codes a
    //! finding can have are the list the crate keeps beside its sources.

    use std::fmt::Debug;
    use std::path::Path;

    use super::super::{
        PackedPlacement, ReadPlacement, color, content, fonts, linearization, packed_placement,
        read_placement, structure,
    };
    use super::*;

    /// Of `all`, a crate's list of its kinds, those `unplaced` says no arm
    /// of its placement names, each as `crate`'s.
    fn left<K: Copy + Debug>(of: &str, all: &[K], unplaced: impl Fn(K) -> bool) -> Vec<String> {
        (all.iter().filter(|&&kind| unplaced(kind)))
            .map(|kind| format!("{of}::{kind:?}"))
            .collect()
    }

    /// Each kind a crate lists has an arm of its placement here that names
    /// it: one a crate adds is `Unplaced` until it's given one, which fails
    /// here, naming it, so that what a check does with it is chosen, not a
    /// wildcard's.
    #[test]
    fn every_kind_of_every_crates_faults_is_placed() {
        let mut unplaced = Vec::new();
        unplaced.extend(left(
            "pdf_color::FaultKind",
            pdf_color::FaultKind::ALL,
            |kind| color::placement(kind) == color::Placement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_fonts::FaultKind",
            pdf_fonts::FaultKind::ALL,
            |kind| fonts::placement(kind) == fonts::Placement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_semantics::FaultKind",
            pdf_semantics::FaultKind::ALL,
            |kind| structure::placement(kind) == structure::Placement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_content_streams::fault::FaultKind",
            pdf_content_streams::fault::FaultKind::ALL,
            |kind| content::placement(kind) == content::Placement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_content_streams::ErrorKind",
            pdf_content_streams::ErrorKind::ALL,
            |kind| content::stop_placement(kind) == content::Placement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_linearize::check::FindingKind",
            pdf_linearize::check::FindingKind::ALL,
            |kind| linearization::placement(kind) == linearization::Placement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_structure::read::FaultKind",
            crate::bytes::FaultKind::ALL,
            |kind| read_placement(kind) == ReadPlacement::Unplaced,
        ));
        unplaced.extend(left(
            "pdf_structure::write::KeptOut",
            pdf_structure::write::KeptOut::ALL,
            |kind| packed_placement(kind) == PackedPlacement::Unplaced,
        ));
        assert!(
            unplaced.is_empty(),
            "kinds no placement names: {unplaced:?}"
        );
    }

    /// The codes a finding can have, sorted, a line each.
    fn listed() -> String {
        let codes = Code::all().iter();
        codes.map(|code| format!("{code}\n")).collect()
    }

    /// No two kinds of finding have one code: content's faults and what
    /// stops its read both feed `content`, and a name both have
    /// (`HexString`) is two codes, the stop's under `stop/`.
    #[test]
    fn no_code_is_given_twice() {
        let mut seen = BTreeSet::new();
        let twice: Vec<String> = (every().iter())
            .filter(|code| !seen.insert(code.as_str().to_string()))
            .map(Code::to_string)
            .collect();
        assert!(twice.is_empty(), "codes given twice: {twice:?}");
        let fault = content::found(pdf_content_streams::fault::FaultKind::HexString);
        let stop = content::found_stop(pdf_content_streams::ErrorKind::HexString);
        let text = |code: &Option<Code>| code.as_ref().map(|code| code.as_str().to_string());
        assert_eq!(text(&fault).as_deref(), Some("content/hex-string"));
        assert_eq!(text(&stop).as_deref(), Some("content/stop/hex-string"));
    }

    /// The codes ([`Code::all`]) are those `codes.txt`, beside the crate's
    /// manifest, lists, sorted, a line each: a kind renamed, added or
    /// placed otherwise changes the list, and is seen here. Where they
    /// differ, the list as it is now is printed, to put in the file once
    /// the change is meant. Read when the test runs, as the file isn't
    /// among the crate's sources. The list is each code once, in order,
    /// and has none of the reader's kinds that only a document a decoder
    /// read for it has, which no check of a file gives.
    #[test]
    fn the_codes_are_those_listed() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("codes.txt");
        let kept = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        // As checked out, whatever its line endings.
        let kept = kept.replace("\r\n", "\n");
        let now = listed();
        let all = Code::all();
        assert!(all.windows(2).all(|pair| pair[0] < pair[1]), "{all:?}");
        let decoded: Vec<Code> = super::super::decoded_alone().collect();
        let texts: Vec<&str> = decoded.iter().map(Code::as_str).collect();
        assert_eq!(texts, ["reader/ciphertext", "reader/undecrypted"]);
        for code in &decoded {
            assert!(!all.contains(code), "{code}");
        }
        assert!(
            kept == now,
            "{path:?} isn't the codes a finding can have, which are:\n{now}"
        );
    }

    /// A code is its rule's name, a kind's after `/`, and a stop's after
    /// `/stop/`; it prints as its text, and two of one text are equal.
    #[test]
    fn a_code_is_its_rules_name_and_its_kinds() {
        let rule = Code::of(Rule::PageTree);
        assert_eq!(
            (rule.as_str(), rule.to_string().as_str()),
            ("page-tree", "page-tree")
        );
        let kind = Code::kind(Rule::Font, pdf_fonts::FaultKind::WidthsLength.name());
        assert_eq!(kind.as_str(), "font/widths-length");
        let stop = Code::stop(Rule::Content, pdf_content_streams::ErrorKind::Dict.name());
        assert_eq!(stop.as_str(), "content/stop/dict");
        assert_eq!(kind, Code::kind(Rule::Font, "widths-length"));
        assert_ne!(kind, Code::of(Rule::Font));
        assert_eq!(format!("{kind:?}"), "Code(\"font/widths-length\")");
        // Each rule's own name is a code, but where every finding of the
        // rule has a kind's, and each code begins with a rule's name.
        let codes = every();
        for &rule in Rule::ALL {
            let alone = codes.contains(&Code::of(rule));
            assert_eq!(alone, !of_kinds_alone(rule), "{rule}");
            let kinds = format!("{}/", rule.name());
            let has_kinds = codes.iter().any(|code| code.as_str().starts_with(&kinds));
            assert!(alone || has_kinds, "{rule}");
        }
        for code in &codes {
            let of = |rule: &&Rule| {
                let rest = code.as_str().strip_prefix(rule.name());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            };
            assert!(Rule::ALL.iter().any(|rule| of(&rule)), "{code}");
        }
    }
}
