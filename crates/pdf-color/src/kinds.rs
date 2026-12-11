//! A fault's kinds: beside an enum of faults, whose variants hold what each
//! says, a fieldless enum of the variants alone, with a list of them all and
//! a name for each, made from one list of the variants and their names
//! ([`kinds`]).

/// Makes a fault enum's kind from one list of its variants, each with its
/// name: a fieldless enum with a variant for each, its `ALL` and each one's
/// `name`, and the fault's `kind`, a match that names every variant, so
/// that a variant the list lacks fails to build, and neither `ALL` nor a
/// name can miss one. An attribute before a variant in the list is its
/// kind's too, so that the kind of a variant hidden from the docs is
/// hidden with it. Its second form gives an enum that's fieldless already
/// its `ALL` and `name` alone, held to every variant by `name`'s match.
macro_rules! kinds {
    (
        $(#[$doc:meta])*
        $fault:ident $(<$life:lifetime>)? => $kind:ident {
            $($(#[$attr:meta])* $variant:ident => $name:literal,)*
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $kind {
            $(
                $(#[$attr])*
                #[doc = concat!("[`", stringify!($fault), "::", stringify!($variant), "`]'s.")]
                $variant,
            )*
        }

        impl $fault $(<$life>)? {
            /// Which of its variants it is, whatever the variant holds:
            /// two of one variant are of one kind. Computed when asked.
            #[must_use]
            pub const fn kind(&self) -> $kind {
                match self {
                    $(Self::$variant { .. } => $kind::$variant,)*
                }
            }
        }

        $crate::kinds::kinds! { $kind { $($variant => $name,)* } }
    };
    ($kind:ident { $($variant:ident => $name:literal,)* }) => {
        impl $kind {
            /// Every one, in the order declared: a slice, not an array of a
            /// fixed length, so one can come without a breaking release.
            pub const ALL: &'static [$kind] = &[$($kind::$variant,)*];

            /// Its name: its variant's in kebab case, as `not-a-number` is
            /// `NotANumber`'s, so no two are alike. A name stays as it is
            /// while its variant does.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $($kind::$variant => $name,)*
                }
            }
        }
    };
}
pub(crate) use kinds;

/// Holds `all`, a kind's `ALL`, and `name`, its `name`, to the variants:
/// each name its variant's, as `Debug` writes it, in kebab case, a hyphen
/// before each capital but the first; no kind listed twice, and no name
/// given twice.
#[cfg(test)]
pub(crate) fn assert_named<K: Copy + std::fmt::Debug>(all: &[K], name: fn(K) -> &'static str) {
    let mut seen = std::collections::BTreeSet::new();
    for &kind in all {
        let variant = format!("{kind:?}");
        let mut kebab = String::new();
        for (i, c) in variant.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                kebab.push('-');
            }
            kebab.push(c.to_ascii_lowercase());
        }
        assert_eq!(name(kind), kebab, "{variant}'s name");
        assert!(seen.insert(kebab), "{variant} is listed, or named, twice");
    }
    assert!(!all.is_empty(), "no kind listed");
}
