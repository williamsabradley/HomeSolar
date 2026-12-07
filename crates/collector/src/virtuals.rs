//! Unit 11 (virtual/derived tags). Evaluates each virtual tag's `expression` against the
//! current poll's values (referenced by tag key) and returns (tag_id, value) pairs that are
//! stored as ordinary samples. Foundation stub: returns nothing.
use common::registers::Tag;

pub fn evaluate(_virtual_tags: &[Tag], _tags: &[Tag], _values: &[(i32, f64)]) -> Vec<(i32, f64)> {
    Vec::new()
}
