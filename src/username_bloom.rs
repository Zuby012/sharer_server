//! A 16 MB bloom filter of taken usernames, used by the check-username
//! endpoint as a fast-path negative.
//!
//! Purpose: answer `available: true` without a DB round-trip when the
//! filter can prove the username is NOT in the set. A bloom filter has
//! false positives ("maybe taken" for a name that isn't) but never false
//! negatives ("not taken" for a name that is).

use bloom::{ASMS, BloomFilter};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// NOTE: `bloom::BloomFilter::with_size` takes the size in **bits**.
/// If you swap to another crate that takes bytes, drop this to 1_048_576.
const BLOOM_BITS: usize = 134_217_728;
const BLOOM_HASHES: u32 = 7;

pub struct UsernameBloom {
    inner: Mutex<BloomFilter>,
    /// Set to `true` after the initial population from the DB completes.
    /// Until then `might_contain` returns `true` for everything, forcing
    /// the DB check — an unpopulated filter would otherwise say "not in
    /// set" for every username and report `available: true` for taken
    /// names.
    populated: AtomicBool,
}

impl UsernameBloom {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(BloomFilter::with_size(BLOOM_BITS, BLOOM_HASHES)),
            populated: AtomicBool::new(false),
        }
    }

    /// Adds a username to the filter. Callers must already have
    /// lowercased it — registration and check-username both do.
    pub fn insert(&self, username: &str) {
        self.inner.lock().unwrap().insert(&username);
    }

    /// Marks the filter as fully populated. After this, a `false` from
    /// `might_contain` is a definitive "not in the set".
    pub fn mark_populated(&self) {
        self.populated.store(true, Ordering::SeqCst);
    }

    /// Returns `true` when the username might be in the set (verify with
    /// the DB) or when the filter isn't populated yet (fall back to DB).
    /// Returns `false` only when the filter is confident the username is
    /// not in the set.
    pub fn might_contain(&self, username: &str) -> bool {
        if !self.populated.load(Ordering::SeqCst) {
            return true;
        }
        self.inner.lock().unwrap().contains(&username)
    }
}
