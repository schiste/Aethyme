//! Deduplicating `Arc<str>` factory plus an `InternedStr` newtype wrapper.
//!
//! Used by Phase 2 of the build-memory work: entity types (Symbol,
//! FunctionNode, Edge, …) hold `InternedStr` for their string fields so that
//! cloning becomes a refcount increment instead of a heap allocation.
//! `ArcInterner::intern` ensures that the same logical string lives in
//! exactly one heap allocation, no matter how many times it appears.
//!
//! Not thread-safe by itself — the build pipeline owns one per `&mut`
//! context. Wrap with a Mutex/sharded structure if you need concurrent
//! interning across rayon threads.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::ops::Deref;
use std::sync::Arc;

mod borrowed;
mod equality;
mod equality_reverse;
mod from_shared;
mod from_strings;
mod interned;
mod interner;
mod interner_size;

/// Deduplicates `&str` inputs into shared `Arc<str>` outputs. Within one
/// interner, the same logical string is always backed by the same heap
/// allocation.
#[derive(Debug, Default)]
pub struct ArcInterner {
    table: HashSet<Arc<str>>,
}

pub mod arc_str;

// ─────────────────────────────────────────────────────────────────────────
// InternedStr — newtype wrapper over Arc<str> with the PartialEq impls,
// Display, Hash, Borrow<str>, and From conversions that make it a true
// drop-in replacement for `String` in entity types. Cloning is an atomic
// refcount increment.
//
// Defined here (not a separate module) because every consumer that uses
// `ArcInterner` will also want `InternedStr`.
// ─────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct InternedStr(Arc<str>);

pub mod arc_str_opt;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intern_returns_same_arc_for_same_string() {
        let mut interner = ArcInterner::new();
        let a = interner.intern("hello");
        let b = interner.intern("hello");
        // Both Arcs point to the same heap allocation.
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(&*a, "hello");
        assert_eq!(interner.len(), 1);
    }

    #[test]
    fn intern_returns_different_arc_for_different_strings() {
        let mut interner = ArcInterner::new();
        let a = interner.intern("foo");
        let b = interner.intern("bar");
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(interner.len(), 2);
    }

    #[test]
    fn intern_opt_handles_none() {
        let mut interner = ArcInterner::new();
        assert!(interner.intern_opt(None).is_none());
        assert_eq!(interner.len(), 0);
        let some = interner.intern_opt(Some("x"));
        assert_eq!(some.as_deref(), Some("x"));
        assert_eq!(interner.len(), 1);
    }

    #[test]
    fn many_clones_share_one_heap_allocation() {
        let mut interner = ArcInterner::new();
        let original = interner.intern("shared");
        let clones: Vec<_> = (0..1000).map(|_| Arc::clone(&original)).collect();
        // 1001 references (original + 1000 clones), but only one heap buffer.
        assert_eq!(Arc::strong_count(&original), 1001 + 1); // +1 for the interner's own copy
        for clone in &clones {
            assert!(Arc::ptr_eq(&original, clone));
        }
        assert_eq!(interner.len(), 1);
    }

    #[test]
    fn serde_roundtrip_arc_str() {
        use serde::{Deserialize, Serialize};

        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Wrap(#[serde(with = "super::arc_str")] Arc<str>);

        let original = Wrap(Arc::from("payload"));
        let json = serde_json::to_string(&original).unwrap();
        assert_eq!(json, "\"payload\"");
        let back: Wrap = serde_json::from_str(&json).unwrap();
        assert_eq!(back, original);
    }

    #[test]
    fn interned_str_partial_eq_against_all_str_shapes() {
        let s = InternedStr::from("hello");
        // &str
        assert_eq!(s, "hello");
        // String
        assert_eq!(s, String::from("hello"));
        // Reverse direction (matters for `find(|x| "literal" == x.id)`)
        assert_eq!("hello", s);
        assert_eq!(String::from("hello"), s);
        // Inequality
        assert_ne!(s, "world");
    }

    #[test]
    fn interned_str_clone_shares_heap_buffer() {
        let a = InternedStr::from("share me");
        let b = a.clone();
        assert!(Arc::ptr_eq(a.as_arc(), b.as_arc()));
    }

    #[test]
    fn interned_str_display_and_deref() {
        let s = InternedStr::from("payload");
        assert_eq!(format!("{}", s), "payload");
        assert_eq!(&*s, "payload");
        assert_eq!(s.len(), 7); // via Deref<Target=str>
    }

    #[test]
    fn interned_str_serde_roundtrip() {
        use serde::{Deserialize, Serialize};

        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Wrap {
            name: InternedStr,
        }

        let original = Wrap {
            name: InternedStr::from("payload"),
        };
        let json = serde_json::to_string(&original).unwrap();
        assert_eq!(json, r#"{"name":"payload"}"#);
        let back: Wrap = serde_json::from_str(&json).unwrap();
        assert_eq!(back, original);
    }

    #[test]
    fn arc_interner_intern_to_returns_interned_str() {
        let mut interner = ArcInterner::new();
        let a = interner.intern_to("dup");
        let b = interner.intern_to("dup");
        // Same heap buffer, even though they're separate InternedStr values.
        assert!(Arc::ptr_eq(a.as_arc(), b.as_arc()));
    }

    #[test]
    fn serde_roundtrip_arc_str_opt() {
        use serde::{Deserialize, Serialize};

        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Wrap(#[serde(with = "super::arc_str_opt")] Option<Arc<str>>);

        let some = Wrap(Some(Arc::from("hi")));
        let some_json = serde_json::to_string(&some).unwrap();
        assert_eq!(some_json, "\"hi\"");
        let some_back: Wrap = serde_json::from_str(&some_json).unwrap();
        assert_eq!(some_back, some);

        let none = Wrap(None);
        let none_json = serde_json::to_string(&none).unwrap();
        assert_eq!(none_json, "null");
        let none_back: Wrap = serde_json::from_str(&none_json).unwrap();
        assert_eq!(none_back, none);
    }

    #[test]
    fn conversions_keep_the_text_and_share_the_buffer_where_they_can() {
        let shared: Arc<str> = Arc::from("path");
        let from_arc = InternedStr::from(&shared);
        assert!(Arc::ptr_eq(from_arc.as_arc(), &shared));
        let copy = InternedStr::from(&from_arc);
        assert!(Arc::ptr_eq(copy.as_arc(), &shared));
        assert_eq!(String::from(copy), "path");

        let value = InternedStr::new("path");
        assert_eq!(AsRef::<str>::as_ref(&value), "path");
        let set: HashSet<InternedStr> = [value.clone()].into();
        assert!(set.contains("path"), "looked up through Borrow<str>");
        assert!(value == *"path");
        assert!(*"path" == value);
        assert!(ArcInterner::new().is_empty());
    }
}
