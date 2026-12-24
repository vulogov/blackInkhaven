//! 3.26 LANG-PROSE (LP-E) — dated language history.
//!
//! Dates are written in the project's Timeline calendar (decision D2): a year
//! (`1200`, `-40`), a range (`1200..1350`, `1200-1350`), or a **named era** that
//! the language's `Meta/overview` block maps to a year range:
//!
//! ```hjson
//! eras: {
//!   first_age:  { from: 1,    to: 3000 }
//!   third_age:  { from: 3001, to: 3441 }
//! }
//! ```
//!
//! so the free-form `era: third_age` already on dictionary entries means
//! something without being rewritten. A diachronic rule and a variety carry
//! `since`; an entry carries `attested` (and `until`).

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};

/// One era's year range; either end may be open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct EraSpan {
    #[serde(default, alias = "start")]
    pub from: Option<i64>,
    #[serde(default, alias = "end")]
    pub to: Option<i64>,
}

/// A resolved date: an inclusive year range (`from == to` for one year).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YearRange {
    pub from: i64,
    pub to: i64,
}

/// The named eras of one language (keys lowercased, `-` and space as `_`).
#[derive(Debug, Clone, Default)]
pub struct Eras {
    map: BTreeMap<String, EraSpan>,
}

fn era_key(s: &str) -> String {
    s.trim().to_lowercase().replace(['-', ' '], "_")
}

impl Eras {
    pub fn new(map: &BTreeMap<String, EraSpan>) -> Self {
        Self { map: map.iter().map(|(k, v)| (era_key(k), *v)).collect() }
    }

    /// Resolve a written date: a year, a range, or an era name. An era with an
    /// open end is open on that side (`i64::MIN` / `i64::MAX`).
    pub fn resolve(&self, written: &str) -> Option<YearRange> {
        let s = written.trim();
        if s.is_empty() {
            return None;
        }
        if let Ok(y) = s.parse::<i64>() {
            return Some(YearRange { from: y, to: y });
        }
        for sep in ["..", "–", "—"] {
            if let Some((a, b)) = s.split_once(sep)
                && let (Ok(a), Ok(b)) = (a.trim().parse::<i64>(), b.trim().parse::<i64>())
            {
                return Some(YearRange { from: a.min(b), to: a.max(b) });
            }
        }
        // `1200-1350`: a `-` between two numbers (a leading `-` is a sign).
        if let Some((i, _)) = s.char_indices().skip(1).find(|(_, c)| *c == '-')
            && let (Ok(a), Ok(b)) = (s[..i].trim().parse::<i64>(), s[i + 1..].trim().parse::<i64>())
        {
            return Some(YearRange { from: a.min(b), to: a.max(b) });
        }
        let e = self.map.get(&era_key(s))?;
        if e.from.is_none() && e.to.is_none() {
            return None;
        }
        Some(YearRange { from: e.from.unwrap_or(i64::MIN), to: e.to.unwrap_or(i64::MAX) })
    }

    /// The first year of a written date (what `since` and `attested` mean).
    pub fn start_of(&self, written: &str) -> Option<i64> {
        self.resolve(written).map(|r| r.from).filter(|y| *y != i64::MIN)
    }

    /// The last year of a written date (what `until` means).
    pub fn end_of(&self, written: &str) -> Option<i64> {
        self.resolve(written).map(|r| r.to).filter(|y| *y != i64::MAX)
    }
}

/// `since: 1200` or `since: "third_age"` — a number or a string, kept as the
/// written string.
pub fn de_opt_when<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum When {
        I(i64),
        F(f64),
        S(String),
    }
    Ok(match Option::<When>::deserialize(d)? {
        None => None,
        Some(When::I(i)) => Some(i.to_string()),
        Some(When::F(f)) => Some((f as i64).to_string()),
        Some(When::S(s)) if s.trim().is_empty() => None,
        Some(When::S(s)) => Some(s.trim().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eras() -> Eras {
        let mut m = BTreeMap::new();
        m.insert("Third Age".to_string(), EraSpan { from: Some(3001), to: Some(3441) });
        m.insert("dawn".to_string(), EraSpan { from: None, to: Some(10) });
        Eras::new(&m)
    }

    #[test]
    fn years_ranges_and_eras_resolve() {
        let e = eras();
        assert_eq!(e.resolve("1200"), Some(YearRange { from: 1200, to: 1200 }));
        assert_eq!(e.resolve("-40"), Some(YearRange { from: -40, to: -40 }));
        assert_eq!(e.resolve("1200..1350"), Some(YearRange { from: 1200, to: 1350 }));
        assert_eq!(e.resolve("1350-1200"), Some(YearRange { from: 1200, to: 1350 }));
        assert_eq!(e.resolve("third_age"), Some(YearRange { from: 3001, to: 3441 }));
        assert_eq!(e.resolve("THIRD-AGE"), Some(YearRange { from: 3001, to: 3441 }));
        assert_eq!(e.start_of("dawn"), None, "an open start is no start");
        assert_eq!(e.end_of("dawn"), Some(10));
        assert_eq!(e.resolve("second_age"), None);
    }

    #[test]
    fn since_takes_a_number_or_a_string() {
        #[derive(Deserialize)]
        struct R {
            #[serde(default, deserialize_with = "de_opt_when")]
            since: Option<String>,
        }
        let a: R = crate::hjson_guard::from_str("{ since: 1200 }").unwrap();
        let b: R = crate::hjson_guard::from_str("{ since: \"third_age\" }").unwrap();
        let c: R = crate::hjson_guard::from_str("{ }").unwrap();
        assert_eq!((a.since.as_deref(), b.since.as_deref(), c.since), (Some("1200"), Some("third_age"), None));
    }
}
