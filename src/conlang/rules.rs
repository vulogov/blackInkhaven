//! LANG-PROSE LP-A — how a rule chain's rules interact over the lexicon.
//!
//! Run an ordered chain (allophony, a diachronic chain, a variety's sound
//! changes) over every word and report, per rule, how many words it touched,
//! and per pair of rules the classic orderings:
//!
//! - **feeds** — an earlier rule creates the input of a later one (without
//!   it, the later rule would not fire on that word);
//! - **bleeds** — an earlier rule destroys the input of a later one (without
//!   it, the later rule would fire);
//! - **counter-feeds** — a later rule creates the input of an earlier one
//!   too late, so the earlier rule's conditions are met on the surface but it
//!   never applied (opacity: the rule is not surface-true);
//!
//! and the rules that never fire on any word. Optional rules are not part of
//! the canonical chain; their counts are where they would apply. Pure and
//! deterministic; it reuses the rewrite engine, so it reports what a real
//! derivation does.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::conlang::phonology::rewrite::{self, Env};
use crate::conlang::types::AllophonyRule;

/// The most example words kept per interaction.
const EXAMPLES: usize = 3;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RuleStat {
    /// 1-based position in the chain.
    pub index: usize,
    pub rule: String,
    pub name: String,
    pub optional: bool,
    /// Words the rule changes (an optional rule: words it would change).
    pub fires_on: usize,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Feeds,
    Bleeds,
    CounterFeeds,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Feeds => "feeds",
            Kind::Bleeds => "bleeds",
            Kind::CounterFeeds => "counter-feeds",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Example {
    pub word: String,
    /// The word's form at the end of the chain.
    pub result: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Interaction {
    pub kind: Kind,
    /// 1-based index of the rule that acts (feeds / bleeds / counter-feeds).
    pub from: usize,
    /// 1-based index of the rule acted on.
    pub to: usize,
    pub words: usize,
    pub examples: Vec<Example>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Report {
    pub chain: String,
    pub words: usize,
    pub rules: Vec<RuleStat>,
    pub interactions: Vec<Interaction>,
    /// 1-based indices of canonical rules that fire on no word.
    pub never_fire: Vec<usize>,
}

/// Analyse `rules` over `words` (each an underlying segment sequence, with
/// the citation form to show in examples). `render` turns a segment
/// sequence back into the language's spelling.
pub fn analyse(
    chain: &str,
    rules: &[AllophonyRule],
    words: &[(String, Vec<String>)],
    env: Env,
    render: &dyn Fn(&[String]) -> String,
) -> Report {
    let n = rules.len();
    let canonical: Vec<bool> = rules.iter().map(|r| !r.optional).collect();
    let mut fires_on = vec![0usize; n];
    let mut tally: BTreeMap<(Kind, usize, usize), (usize, Vec<Example>)> = BTreeMap::new();
    let mut note = |kind: Kind, from: usize, to: usize, word: &str, result: &str| {
        let e = tally.entry((kind, from, to)).or_insert((0, Vec::new()));
        e.0 += 1;
        if e.1.len() < EXAMPLES {
            e.1.push(Example { word: word.to_string(), result: result.to_string() });
        }
    };

    for (word, form) in words {
        if form.is_empty() {
            continue;
        }
        // The chain step by step: states[k] is rule k's input.
        let mut states: Vec<Vec<String>> = Vec::with_capacity(n + 1);
        let mut fired = vec![false; n];
        let mut cur = form.clone();
        let mut bounds = vec![false; cur.len() + 1];
        for (k, rule) in rules.iter().enumerate() {
            states.push(cur.clone());
            if rule.optional {
                if rewrite::fires(&cur, rule, env) {
                    fires_on[k] += 1;
                }
                continue;
            }
            let (next, nb) = rewrite::apply_one(&cur, &bounds, rule, env);
            fired[k] = next != cur;
            if fired[k] {
                fires_on[k] += 1;
            }
            cur = next;
            bounds = nb;
        }
        states.push(cur.clone());
        let result = render(&cur);

        // Feeding and bleeding: drop each rule that fired and see which later
        // rules change their mind.
        for i in (0..n).filter(|&i| fired[i]) {
            let mut mask = canonical.clone();
            mask[i] = false;
            let without = fired_with(form, rules, &mask, env);
            for j in (i + 1..n).filter(|&j| canonical[j]) {
                match (fired[j], without[j]) {
                    (true, false) => note(Kind::Feeds, i + 1, j + 1, word, &result),
                    (false, true) => note(Kind::Bleeds, i + 1, j + 1, word, &result),
                    _ => {}
                }
            }
        }

        // Counter-feeding: a rule whose conditions hold on the surface; blame
        // the first later rule after which they started to hold.
        for j in (0..n).filter(|&j| canonical[j]) {
            if !rewrite::fires(&cur, &rules[j], env) {
                continue;
            }
            let mut before = rewrite::fires(&states[j + 1], &rules[j], env);
            for k in j + 1..n {
                if !canonical[k] {
                    continue;
                }
                let after = rewrite::fires(&states[k + 1], &rules[j], env);
                if after && !before {
                    note(Kind::CounterFeeds, k + 1, j + 1, word, &result);
                    break;
                }
                before = after;
            }
        }
    }

    let stats: Vec<RuleStat> = rules
        .iter()
        .enumerate()
        .map(|(k, r)| RuleStat {
            index: k + 1,
            rule: r.source.clone(),
            name: r.name.clone(),
            optional: r.optional,
            fires_on: fires_on[k],
        })
        .collect();
    let never_fire = stats.iter().filter(|s| !s.optional && s.fires_on == 0).map(|s| s.index).collect();
    let interactions = tally
        .into_iter()
        .map(|((kind, from, to), (words, examples))| Interaction { kind, from, to, words, examples })
        .collect();
    Report {
        chain: chain.to_string(),
        words: words.iter().filter(|(_, f)| !f.is_empty()).count(),
        rules: stats,
        interactions,
        never_fire,
    }
}

/// Which rules fire when the chain runs with `mask`.
fn fired_with(form: &[String], rules: &[AllophonyRule], mask: &[bool], env: Env) -> Vec<bool> {
    let mut cur = form.to_vec();
    let mut bounds = vec![false; cur.len() + 1];
    let mut out = vec![false; rules.len()];
    for (k, rule) in rules.iter().enumerate() {
        if !mask[k] {
            continue;
        }
        let (next, nb) = rewrite::apply_one(&cur, &bounds, rule, env);
        out[k] = next != cur;
        cur = next;
        bounds = nb;
    }
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Plain-text rendering for the CLI and the companion.
pub fn render_text(r: &Report, language: &str) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "rule interactions · {language} · {} · {} over {}",
        r.chain,
        plural(r.rules.len(), "rule", "rules"),
        plural(r.words, "word", "words"),
    );
    if r.rules.is_empty() {
        let _ = writeln!(s, "  (no rules in this chain)");
        return s;
    }
    if r.words == 0 {
        let _ = writeln!(s, "  (no analysable words — add dictionary entries)");
    }
    let width = r.rules.iter().map(|x| x.rule.chars().count()).max().unwrap_or(0).min(40);
    for st in &r.rules {
        let what = if st.optional {
            format!("optional · would change {}", st.fires_on)
        } else if st.fires_on == 0 {
            "never fires".to_string()
        } else {
            format!("changes {}", st.fires_on)
        };
        let _ = writeln!(s, "  {:>2}  {:<width$}  {what}", st.index, st.rule);
    }
    if r.interactions.is_empty() {
        let _ = writeln!(s, "  no rule feeds, bleeds or counter-feeds another on these words.");
    } else {
        let _ = writeln!(s, "  interactions:");
        for i in &r.interactions {
            let eg: Vec<String> = i.examples.iter().map(|e| format!("{} → {}", e.word, e.result)).collect();
            let note = match i.kind {
                Kind::CounterFeeds => "  (its conditions hold on the surface)",
                _ => "",
            };
            let _ = writeln!(
                s,
                "    {:>2} {:<13} {:>2}  on {}{note}   e.g. {}",
                i.from,
                i.kind.label(),
                i.to,
                plural(i.words, "word", "words"),
                eg.join(", ")
            );
        }
    }
    if !r.never_fire.is_empty() {
        let list: Vec<String> = r.never_fire.iter().map(|i| i.to_string()).collect();
        let _ = writeln!(s, "  ⚠ never fires on any word: {}", list.join(", "));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn rules(specs: &[&str]) -> Vec<AllophonyRule> {
        specs.iter().map(|s| AllophonyRule::parse(s).unwrap()).collect()
    }

    fn words(forms: &[&str]) -> Vec<(String, Vec<String>)> {
        forms
            .iter()
            .map(|f| (f.replace(' ', ""), f.split_whitespace().map(String::from).collect()))
            .collect()
    }

    fn classes() -> BTreeMap<String, Vec<String>> {
        [("V".to_string(), vec!["a".into(), "e".into(), "i".into(), "u".into()])].into_iter().collect()
    }

    fn report(specs: &[&str], forms: &[&str]) -> Report {
        let c = classes();
        analyse("allophony", &rules(specs), &words(forms), Env::classes(&c), &|s: &[String]| s.concat())
    }

    fn has(r: &Report, kind: Kind, from: usize, to: usize) -> bool {
        r.interactions.iter().any(|i| i.kind == kind && i.from == from && i.to == to)
    }

    #[test]
    fn feeding_and_bleeding_are_found() {
        // 1 raises a before k, which 2 then palatalises: 1 feeds 2.
        let r = report(&["a > i / _ k", "k > tʃ / i _"], &["a k a", "u k a"]);
        assert!(has(&r, Kind::Feeds, 1, 2), "{r:?}");
        assert_eq!(r.rules[0].fires_on, 1);
        // 1 deletes the final vowel that 2 needs: 1 bleeds 2.
        let r = report(&["V > ∅ / _ #", "t > s / _ i"], &["a t i", "a t a"]);
        assert!(has(&r, Kind::Bleeds, 1, 2), "{r:?}");
    }

    #[test]
    fn counter_feeding_and_dead_rules() {
        // 1 palatalises before i, 2 raises e to i afterwards: on `k e` the
        // surface `k i` meets 1's conditions, but 1 came first.
        let r = report(&["k > tʃ / _ i", "e > i", "p > f / _ u"], &["k e", "k i"]);
        assert!(has(&r, Kind::CounterFeeds, 2, 1), "{r:?}");
        assert_eq!(r.never_fire, vec![3]);
        let text = render_text(&r, "Test");
        assert!(text.contains("counter-feeds"), "{text}");
        assert!(text.contains("never fires on any word: 3"), "{text}");
    }

    #[test]
    fn optional_rules_are_counted_but_not_in_the_chain() {
        let mut rs = rules(&["t > ʔ / _ #", "a > e / _ ʔ"]);
        rs[0].optional = true;
        let c = classes();
        let r = analyse("allophony", &rs, &words(&["a t"]), Env::classes(&c), &|s: &[String]| s.concat());
        assert_eq!(r.rules[0].fires_on, 1);
        // The canonical chain never makes ʔ, so 2 is dead — and not fed by 1.
        assert_eq!(r.never_fire, vec![2]);
        assert!(r.interactions.is_empty(), "{r:?}");
    }
}
