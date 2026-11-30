//! Which `meninx-server` build is newer (`docs/remote-install.md`). `meninx-server --version`
//! prints `meninx-server <version> (<commit> <commit time>)`; builds before the stamp print
//! `meninx-server <version>` and order as the oldest of their version. The stamp comes from the
//! binaries' `build.rs` (`build/stamp.rs`).

use std::cmp::Ordering;

/// A server build: its version and the commit it was built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildId {
    /// `0.1.0`.
    pub version: String,
    /// Short commit id (`b71466e`), `unknown` without git, empty for an old `--version`.
    pub commit: String,
    /// The commit's time (unix seconds; 0 = unknown).
    pub time: u64,
}

impl BuildId {
    /// From `version` and a `MENINX_BUILD` stamp (`<commit> <time>`).
    pub fn new(version: &str, stamp: &str) -> Self {
        let mut it = stamp.split_whitespace();
        BuildId {
            version: version.to_owned(),
            commit: it.next().unwrap_or_default().to_owned(),
            time: it.next().and_then(|t| t.parse().ok()).unwrap_or(0),
        }
    }

    /// A `meninx-server --version` line.
    pub fn parse(line: &str) -> Option<Self> {
        let rest = line.trim().strip_prefix("meninx-server ")?.trim();
        let (version, stamp) = match rest.split_once(' ') {
            Some((v, s)) => (v, s.trim().trim_start_matches('(').trim_end_matches(')')),
            None => (rest, ""),
        };
        (!version.is_empty()).then(|| BuildId::new(version, stamp))
    }

    /// The `--version` line.
    pub fn line(&self) -> String {
        format!("meninx-server {} ({} {})", self.version, self.commit, self.time)
    }

    /// For people: `0.1.0 (b71466e)`.
    pub fn short(&self) -> String {
        if self.commit.is_empty() {
            self.version.clone()
        } else {
            format!("{} ({})", self.version, self.commit)
        }
    }

    /// Version first (numbers, `0.10` > `0.9`), then the commit time. Builds of one commit are
    /// equal (`Ordering::Equal` with different files: neither replaces the other).
    pub fn order(&self, other: &Self) -> Ordering {
        let nums = |v: &str| -> Vec<u64> {
            v.split(['.', '-', '+'])
                .map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0))
                .collect()
        };
        let (a, b) = (nums(&self.version), nums(&other.version));
        let len = a.len().max(b.len());
        let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
        (0..len)
            .map(|i| at(&a, i).cmp(&at(&b, i)))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
            .then(self.time.cmp(&other.time))
    }

    pub fn newer_than(&self, other: &Self) -> bool {
        self.order(other) == Ordering::Greater
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_order() {
        let new = BuildId::parse("meninx-server 0.1.0 (b71466e 1764400000)").unwrap();
        assert_eq!((new.version.as_str(), new.commit.as_str(), new.time), ("0.1.0", "b71466e", 1_764_400_000));
        assert_eq!(BuildId::parse(&new.line()), Some(new.clone()));
        assert_eq!(new.short(), "0.1.0 (b71466e)");
        let old = BuildId::parse("meninx-server 0.1.0\r\n").unwrap();
        assert_eq!((old.commit.as_str(), old.time, old.short()), ("", 0, "0.1.0".to_owned()));
        assert!(new.newer_than(&old) && !old.newer_than(&new));
        let later = BuildId::new("0.1.0", "c3d9aa0 1764500000");
        assert!(later.newer_than(&new));
        // The version wins over the commit time.
        assert!(BuildId::new("0.10.0", "a 1").newer_than(&BuildId::new("0.9.5", "b 9")));
        assert!(BuildId::new("0.1.0", "x 5").order(&BuildId::new("0.1.0", "y 5")).is_eq());
        assert_eq!(BuildId::parse("something else"), None);
    }
}
