//! The outlines drawn of fonts' glyphs, kept to be drawn again, within a bound of bytes.

use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::font::{OutlineOutcome, OutlineVerb};
use crate::limits::{OUTLINE_CACHE, OUTLINE_COMMANDS};

/// The bytes an outline's place is counted: twice its own, for a map that may be half
/// empty.
const PLACE: usize = 2 * size_of::<(Key, Outline)>();

// The longest outline a CFF glyph may have is kept.
const _: () = assert!(OUTLINE_COMMANDS * size_of::<OutlineVerb>() + PLACE <= OUTLINE_CACHE);

/// The outlines drawn of the glyphs of one face, or of every face that shares it: of all
/// the fonts a [`Fonts`](crate::Fonts) keeps, so what it holds is bounded however many
/// they are. It holds at most [`OUTLINE_CACHE`] bytes: an outline past what's left of
/// them has all it holds let go first, and one past all of them isn't kept. Either way
/// what's drawn is the same.
pub(crate) struct OutlineCache {
    most: usize,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    outlines: HashMap<Key, Outline>,
    /// What `outlines` holds ([`Outline::bytes`]).
    bytes: usize,
}

/// Which outline: a face's ([`face_number`]) glyph, at the size it's hinted for, in
/// quarters of a pixel an em, 0 where it isn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) face: u64,
    pub(super) gid: u32,
    pub(super) ppem: u16,
}

/// A glyph's outline as it was drawn: what came of it, its verbs, and its advance where
/// its charstring gives one.
#[derive(Debug, Clone)]
pub(super) struct Outline {
    pub(super) outcome: OutlineOutcome,
    pub(super) verbs: Arc<[OutlineVerb]>,
    pub(super) advance: Option<f32>,
}

impl Outline {
    /// The bytes keeping it holds: its verbs', and its place's.
    fn bytes(&self) -> usize {
        let verbs = self.verbs.len().saturating_mul(size_of::<OutlineVerb>());
        verbs.saturating_add(PLACE)
    }
}

/// A number no other face has had, to keep its outlines by in a cache faces share.
pub(super) fn face_number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl OutlineCache {
    /// One that holds at most `most` bytes.
    pub(crate) fn within(most: usize) -> OutlineCache {
        OutlineCache {
            most,
            held: Mutex::default(),
        }
    }

    pub(super) fn get(&self, key: Key) -> Option<Outline> {
        self.lock().outlines.get(&key).cloned()
    }

    pub(super) fn keep(&self, key: Key, outline: Outline) {
        let bytes = outline.bytes();
        if bytes > self.most {
            return;
        }
        let mut held = self.lock();
        // Drawn by two threads at once, it's kept once.
        if held.outlines.contains_key(&key) {
            return;
        }
        if held.bytes + bytes > self.most {
            *held = Held::default();
        }
        held.bytes += bytes;
        held.outlines.insert(key, outline);
    }

    /// How many outlines it holds, and their bytes.
    pub(crate) fn held(&self) -> (usize, usize) {
        let held = self.lock();
        (held.outlines.len(), held.bytes)
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for OutlineCache {
    fn default() -> OutlineCache {
        OutlineCache::within(OUTLINE_CACHE)
    }
}

/// Says how much it holds, not what.
impl fmt::Debug for OutlineCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (outlines, bytes) = self.held();
        f.debug_struct("OutlineCache")
            .field("outlines", &outlines)
            .field("bytes", &bytes)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(verbs: usize) -> Outline {
        Outline {
            outcome: OutlineOutcome::Drawn,
            verbs: vec![OutlineVerb::Close; verbs].into(),
            advance: None,
        }
    }

    fn key(face: u64, gid: u32) -> Key {
        Key { face, gid, ppem: 0 }
    }

    /// Whatever's kept, it never holds more than its bound; what doesn't fit beside the
    /// rest has the rest let go, and what never could is let go itself.
    #[test]
    fn it_holds_no_more_than_its_bound() {
        let ten = outline(10).bytes();
        let cache = OutlineCache::within(3 * ten);
        for gid in 0..3 {
            cache.keep(key(gid.into(), gid), outline(10));
        }
        assert_eq!(cache.held(), (3, 3 * ten), "as many as fit");
        // Kept already: once.
        cache.keep(key(0, 0), outline(10));
        assert_eq!(cache.held(), (3, 3 * ten));
        // Past the bound alone: not kept, and nothing's let go for it.
        cache.keep(key(9, 9), outline(1000));
        assert!(cache.get(key(9, 9)).is_none());
        assert_eq!(cache.held(), (3, 3 * ten));
        // One more: the others go, and it's kept.
        cache.keep(key(3, 3), outline(10));
        assert_eq!(cache.held(), (1, ten));
        assert_eq!(cache.get(key(3, 3)).unwrap().verbs.len(), 10);
        assert!(cache.get(key(0, 0)).is_none());
        // An outline of no verb takes room too.
        let none = outline(0).bytes();
        for gid in 0..1000 {
            cache.keep(key(7, gid), outline(0));
            assert!(cache.held().1 <= 3 * ten);
        }
        assert!(none > 0);
    }

    #[test]
    fn debug_says_how_much_it_holds() {
        let cache = OutlineCache::within(1 << 20);
        cache.keep(key(0, 0), outline(1));
        let bytes = outline(1).bytes();
        let said = format!("OutlineCache {{ outlines: 1, bytes: {bytes} }}");
        assert_eq!(format!("{cache:?}"), said);
    }
}
