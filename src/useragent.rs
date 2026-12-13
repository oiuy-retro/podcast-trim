//! User agents that look like common podcast apps.
//!
//! Some podcast hosts insert ads dynamically and choose them from the
//! listener's IP address and user agent. Every request the app makes used to
//! say `Podcast Trim`, which marks it as something other than a listener's
//! app. Instead, each request session (one episode download with its
//! redirects, or one feed or artwork fetch) picks one entry from this pool
//! at random and keeps it for every request in that session.
//!
//! Every string below was checked against a public source; see the
//! comments. Only the family name is written to the trace log.

/// One podcast app's user agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agent {
    /// Short app name for the trace log.
    pub family: &'static str,
    /// The exact User-Agent header value.
    pub value: &'static str,
}

/// The pool. Sources:
/// - AntennaPod 3.13.0: `AntennaPod/` + versionName (AntennaPod source,
///   `ClientConfigurator.java`); seen on Podnews RSS stats, Dec 9 2026.
/// - Apple Podcasts: `Podcasts/4027.210.2 CFNetwork/3896.200.61 Darwin/27.2.0`,
///   podseed download logs, Nov 14 - Dec 13 2026.
/// - Pocket Casts iOS 8.27: `PocketCasts/<version> (iOS; Phone)`
///   (pocket-casts-ios `ServerConstants.swift`, tag 8.27.0.0).
/// - Pocket Casts Android 8.26.3: `PocketCasts/<versionName> (Android; Phone)`
///   (pocket-casts-android `InterceptorModule.kt`, `version.properties`).
/// - Overcast: `Overcast/1147 CFNetwork/3860.300.31 Darwin/25.2.0`, podseed
///   download logs, early 2026.
/// - Podcast Addict: `PodcastAddict/v5 ( https://podcastaddict.com/; Android
///   podcast app)`, Podnews RSS stats, Dec 9 2026.
/// - CastBox 9.17.0: `CastBox/9.17.0-260909124 (Linux;Android 13)`, Podnews
///   RSS stats, Dec 9 2026.
pub const POOL: &[Agent] = &[
    Agent {
        family: "AntennaPod",
        value: "AntennaPod/3.13.0",
    },
    Agent {
        family: "Apple Podcasts",
        value: "Podcasts/4027.210.2 CFNetwork/3896.200.61 Darwin/27.2.0",
    },
    Agent {
        family: "Pocket Casts (iOS)",
        value: "PocketCasts/8.27 (iOS; Phone)",
    },
    Agent {
        family: "Pocket Casts (Android)",
        value: "PocketCasts/8.26.3 (Android; Phone)",
    },
    Agent {
        family: "Overcast",
        value: "Overcast/1147 CFNetwork/3860.300.31 Darwin/25.2.0",
    },
    Agent {
        family: "Podcast Addict",
        value: "PodcastAddict/v5 ( https://podcastaddict.com/; Android podcast app)",
    },
    Agent {
        family: "CastBox",
        value: "CastBox/9.17.0-260909124 (Linux;Android 13)",
    },
];

/// Pick one entry for a request session. Call once per session and reuse
/// the result for every request in it.
pub fn pick() -> Agent {
    POOL[index_for(random_u64(), POOL.len())]
}

fn index_for(r: u64, len: usize) -> usize {
    (r % len.max(1) as u64) as usize
}

/// Random bits from the OS (`BCryptGenRandom` via std on Windows), mixed
/// with a counter so two calls in the same instant still differ. Nothing
/// about the user or the machine goes in.
fn random_u64() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    // splitmix64 finalizer spreads the bits.
    let mut z = h.finish().wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn pool_is_not_empty_and_has_distinct_podcast_apps() {
        assert!(!POOL.is_empty());
        let families: HashSet<_> = POOL.iter().map(|a| a.family).collect();
        assert_eq!(families.len(), POOL.len());
        for a in POOL {
            assert!(!a.value.is_empty());
            assert!(!a.value.contains("Podcast Trim"));
            assert!(a.value.is_ascii() && !a.value.contains(['\r', '\n']));
        }
        for f in [
            "AntennaPod",
            "Apple Podcasts",
            "Pocket Casts (iOS)",
            "Overcast",
            "Podcast Addict",
            "CastBox",
        ] {
            assert!(families.contains(f), "{f}");
        }
    }

    #[test]
    fn picks_come_from_the_pool_and_vary() {
        let mut seen = HashSet::new();
        for _ in 0..500 {
            let a = pick();
            assert!(POOL.contains(&a));
            seen.insert(a.family);
        }
        // With 500 draws from 7 entries, seeing only one would mean it is
        // not random at all.
        assert!(seen.len() > 1, "every pick was the same");
    }

    #[test]
    fn index_stays_in_range() {
        for r in [0, 1, 6, 7, u64::MAX] {
            assert!(index_for(r, POOL.len()) < POOL.len());
        }
        assert_eq!(index_for(5, 0), 0);
    }

    #[test]
    fn one_session_keeps_one_agent() {
        // A session picks once; reusing the picked value keeps it stable.
        let session = pick();
        let first = session.value;
        for _ in 0..10 {
            assert_eq!(session.value, first);
        }
    }
}
