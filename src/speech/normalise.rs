//! 3.28 VL-F — numbers, dates and common abbreviations as spoken words.
//!
//! [`expand`] runs on plain prose (markup already removed) in one of the five
//! book languages and rewrites what a reader would say differently from what
//! is written: `Dr.` → Doctor, `1984` → nineteen eighty-four, `в 1984 г.` →
//! в тысяча девятьсот восемьдесят четвёртом году, `5 %` → cinq pour cent. The
//! rules are deliberately few and predictable; an author fixes anything else
//! by writing the words out.
//!
//! Order matters: ISO dates become written dates, abbreviations are expanded
//! (so `p. 12` is "page 12"), then dates, ordinals, times, ranges, currency
//! and percentages, and last any number still left.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::numbers::{self, RuCase, RuGender};

/// Rewrite `text` (plain prose in `lang`) for speaking. A language outside
/// the five passes through unchanged.
pub fn expand(text: &str, lang: &str) -> String {
    if !matches!(lang, "en" | "ru" | "de" | "fr" | "es") || text.is_empty() {
        return text.to_string();
    }
    let mut t = iso_dates(text, lang);
    t = abbreviations(&t, lang);
    t = written_dates(&t, lang);
    t = ordinals(&t, lang);
    t = times(&t, lang);
    t = ranges(&t, lang);
    t = money(&t, lang);
    t = percent(&t, lang);
    t = plain_numbers(&t, lang);
    t = ampersand(&t, lang);
    MULTI_SPACE.replace_all(&t, " ").into_owned()
}

static MULTI_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]{2,}").unwrap());

// ── Month names ─────────────────────────────────────────────────────────

const EN_MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
/// Genitive, as dates are written (5 марта).
const RU_MONTHS: [&str; 12] = [
    "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября",
    "октября", "ноября", "декабря",
];
const DE_MONTHS: [&str; 12] = [
    "Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober",
    "November", "Dezember",
];
const FR_MONTHS: [&str; 12] = [
    "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre",
    "novembre", "décembre",
];
const ES_MONTHS: [&str; 12] = [
    "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre",
    "octubre", "noviembre", "diciembre",
];

// ── ISO dates ───────────────────────────────────────────────────────────

static ISO_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([0-9]{4})-([0-9]{2})-([0-9]{2})\b").unwrap());

/// `2021-03-05` → the date as the language writes it, for the later rules.
fn iso_dates(t: &str, lang: &str) -> String {
    ISO_DATE
        .replace_all(t, |c: &Captures| {
            let y: u64 = c[1].parse().unwrap_or(0);
            let m: usize = c[2].parse().unwrap_or(0);
            let d: u64 = c[3].parse().unwrap_or(0);
            if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
                return c[0].to_string();
            }
            match lang {
                "en" => format!("{} {d}, {y}", EN_MONTHS[m - 1]),
                "ru" => format!("{d} {} {y} года", RU_MONTHS[m - 1]),
                "de" => format!("{d}. {} {y}", DE_MONTHS[m - 1]),
                "fr" if d == 1 => format!("1er {} {y}", FR_MONTHS[m - 1]),
                "fr" => format!("{d} {} {y}", FR_MONTHS[m - 1]),
                _ => format!("{d} de {} de {y}", ES_MONTHS[m - 1]),
            }
        })
        .into_owned()
}

// ── Abbreviations ───────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum When {
    /// Wherever it stands as a word.
    Any,
    /// Only before a number (`p. 12`, `Nr. 5`).
    BeforeNumber,
    /// Only before a capitalised word (`M. Dupont`, `D. Quijote`).
    BeforeName,
    /// May end a sentence (`etc.`): keep a full stop when it does.
    Ends,
    /// 3.28 audit C10 — Russian `им.` (имени): only before an initial or a
    /// name in the genitive (им. Пушкина, им. М. В. Ломоносова, им.
    /// Горького), so the pronoun ending a sentence ("сказал им. Потом")
    /// stays a pronoun.
    BeforeGenitiveName,
    /// 3.28 audit C10 — Russian `см.` (смотри): not after a number, where
    /// it is centimetres ("5 см." is not "пять смотри").
    NotAfterNumber,
}

/// A capitalised initial (`М.`) or a word with a genitive ending.
fn genitive_name(next: &str) -> bool {
    let word: String = next.chars().take_while(|c| c.is_alphabetic() || *c == '-').collect();
    let first_upper = word.chars().next().is_some_and(char::is_uppercase);
    if !first_upper {
        return false;
    }
    let n = word.chars().count();
    if n == 1 {
        return next[word.len()..].starts_with('.');
    }
    // Not -ой: "сказал им. Длиной…" is far commoner than им. Крупской.
    n >= 4 && ["а", "я", "ого", "его"].iter().any(|e| word.ends_with(e))
}

/// (written, spoken, when), longest first where one is a prefix of another.
fn abbreviation_table(lang: &str) -> &'static [(&'static str, &'static str, When)] {
    use When::*;
    match lang {
        "en" => &[
            ("e.g.", "for example", Any),
            ("i.e.", "that is", Any),
            ("etc.", "et cetera", Ends),
            ("vs.", "versus", Any),
            ("Mrs.", "Missus", Any),
            ("Mr.", "Mister", Any),
            ("Ms.", "Miz", Any),
            ("Dr.", "Doctor", Any),
            ("Prof.", "Professor", Any),
            ("Jr.", "Junior", Any),
            ("Sr.", "Senior", Any),
            ("Mt.", "Mount", Any),
            ("approx.", "approximately", Any),
            ("No.", "number", BeforeNumber),
            ("no.", "number", BeforeNumber),
            ("pp.", "pages", BeforeNumber),
            ("p.", "page", BeforeNumber),
            ("Ch.", "Chapter", BeforeNumber),
            ("ch.", "chapter", BeforeNumber),
            ("Vol.", "Volume", BeforeNumber),
            ("vol.", "volume", BeforeNumber),
            ("Fig.", "Figure", BeforeNumber),
            ("fig.", "figure", BeforeNumber),
            ("ca.", "circa", BeforeNumber),
            ("c.", "circa", BeforeNumber),
        ],
        "ru" => &[
            ("и т. д.", "и так далее", Ends),
            ("и т.д.", "и так далее", Ends),
            ("и т. п.", "и тому подобное", Ends),
            ("и т.п.", "и тому подобное", Ends),
            ("и др.", "и другие", Ends),
            ("т. е.", "то есть", Any),
            ("т.е.", "то есть", Any),
            ("т. к.", "так как", Any),
            ("т.к.", "так как", Any),
            ("т. н.", "так называемый", Any),
            ("т.н.", "так называемый", Any),
            ("напр.", "например", Any),
            ("см.", "смотри", NotAfterNumber),
            ("ср.", "сравни", Any),
            ("проф.", "профессор", Any),
            ("акад.", "академик", Any),
            ("им.", "имени", BeforeGenitiveName),
            ("ул.", "улица", Any),
            ("стр.", "страница", BeforeNumber),
            ("с.", "страница", BeforeNumber),
            ("№", "номер", BeforeNumber),
        ],
        "de" => &[
            ("z. B.", "zum Beispiel", Any),
            ("z.B.", "zum Beispiel", Any),
            ("d. h.", "das heißt", Any),
            ("d.h.", "das heißt", Any),
            ("u. a.", "unter anderem", Any),
            ("u.a.", "unter anderem", Any),
            ("usw.", "und so weiter", Ends),
            ("etc.", "et cetera", Ends),
            ("bzw.", "beziehungsweise", Any),
            ("ca.", "circa", Any),
            ("vgl.", "vergleiche", Any),
            ("evtl.", "eventuell", Any),
            ("ggf.", "gegebenenfalls", Any),
            ("Dr.", "Doktor", Any),
            ("Prof.", "Professor", Any),
            ("Hr.", "Herr", Any),
            ("Fr.", "Frau", BeforeName),
            ("Str.", "Straße", Any),
            ("St.", "Sankt", BeforeName),
            ("Nr.", "Nummer", BeforeNumber),
            ("S.", "Seite", BeforeNumber),
        ],
        "fr" => &[
            ("c.-à-d.", "c'est-à-dire", Any),
            ("p. ex.", "par exemple", Any),
            ("etc.", "et cetera", Ends),
            ("MM.", "Messieurs", BeforeName),
            ("M.", "Monsieur", BeforeName),
            ("Mmes", "Mesdames", Any),
            ("Mme", "Madame", Any),
            ("Mlles", "Mesdemoiselles", Any),
            ("Mlle", "Mademoiselle", Any),
            ("Dr", "Docteur", BeforeName),
            ("Pr", "Professeur", BeforeName),
            ("Ste", "Sainte", BeforeName),
            ("St", "Saint", BeforeName),
            ("env.", "environ", Any),
            ("n°", "numéro", BeforeNumber),
            ("chap.", "chapitre", BeforeNumber),
            ("vol.", "volume", BeforeNumber),
            ("p.", "page", BeforeNumber),
        ],
        _ => &[
            ("EE. UU.", "Estados Unidos", Any),
            ("EE.UU.", "Estados Unidos", Any),
            ("p. ej.", "por ejemplo", Any),
            ("etc.", "etcétera", Ends),
            ("Srta.", "señorita", Any),
            ("Sra.", "señora", Any),
            ("Sr.", "señor", Any),
            ("Dra.", "doctora", Any),
            ("Dr.", "doctor", Any),
            ("Uds.", "ustedes", Any),
            ("Ud.", "usted", Any),
            ("Dña.", "doña", Any),
            ("D.", "don", BeforeName),
            ("aprox.", "aproximadamente", Any),
            ("n.º", "número", BeforeNumber),
            ("nº", "número", BeforeNumber),
            ("núm.", "número", BeforeNumber),
            ("págs.", "páginas", BeforeNumber),
            ("pág.", "página", BeforeNumber),
            ("cap.", "capítulo", BeforeNumber),
        ],
    }
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '\u{00A0}' || c == '\u{202F}' || c == '\u{2009}' || c == '\t'
}

/// Expand the language's abbreviations, each where it stands as a word.
fn abbreviations(t: &str, lang: &str) -> String {
    let mut out = t.to_string();
    for &(abbr, spoken, when) in abbreviation_table(lang) {
        if !out.contains(abbr) {
            continue;
        }
        let mut res = String::with_capacity(out.len());
        let mut pos = 0;
        while let Some(off) = out[pos..].find(abbr) {
            let start = pos + off;
            let end = start + abbr.len();
            let before = out[..start].chars().next_back();
            let after_rest = &out[end..];
            let left_ok = before.is_none_or(|c| !c.is_alphanumeric() && c != '.' && c != '-');
            // An abbreviation without a closing dot (`Mme`, `Dr`) must end the word.
            let right_ok = abbr.ends_with('.')
                || abbr.ends_with('°')
                || abbr.ends_with('º')
                || abbr == "№"
                || after_rest.chars().next().is_none_or(|c| !c.is_alphanumeric());
            let next_word = after_rest.trim_start_matches(is_space);
            let spaced = next_word.len() < after_rest.len();
            let cond_ok = match when {
                When::Any | When::Ends => true,
                When::BeforeNumber => next_word.chars().next().is_some_and(|c| c.is_ascii_digit()),
                When::BeforeName => spaced && next_word.chars().next().is_some_and(char::is_uppercase),
                When::BeforeGenitiveName => spaced && genitive_name(next_word),
                When::NotAfterNumber => !out[..start].trim_end_matches(is_space).ends_with(|c: char| c.is_ascii_digit()),
            };
            res.push_str(&out[pos..start]);
            if left_ok && right_ok && cond_ok {
                res.push_str(spoken);
                if when == When::BeforeNumber && !spaced {
                    res.push(' ');
                }
                if when == When::Ends {
                    // The dot was also the sentence's full stop.
                    let ends_sentence = after_rest.is_empty()
                        || after_rest.starts_with('\n')
                        || (spaced && next_word.chars().next().is_some_and(char::is_uppercase));
                    if ends_sentence {
                        res.push('.');
                    }
                }
            } else {
                res.push_str(abbr);
            }
            pos = end;
        }
        res.push_str(&out[pos..]);
        out = res;
    }
    // English `St.`: Saint before a name, Street otherwise.
    if lang == "en" && out.contains("St.") {
        out = EN_ST
            .replace_all(&out, |c: &Captures| {
                let next = &c[2];
                if next.chars().next().is_some_and(char::is_uppercase) {
                    format!("{}Saint {next}", &c[1])
                } else {
                    format!("{}Street {next}", &c[1])
                }
            })
            .into_owned();
    }
    out
}

static EN_ST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[^\w])St\.\s*(\S?)").unwrap());

// ── Written dates ───────────────────────────────────────────────────────

static EN_MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(January|February|March|April|May|June|July|August|September|October|November|December)\s+([0-9]{1,2})(?:st|nd|rd|th)?\b(?:(,?\s+)([0-9]{4})\b)?").unwrap()
});
static EN_DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([0-9]{1,2})(?:st|nd|rd|th)?\s+(January|February|March|April|May|June|July|August|September|October|November|December)\b(?:\s+([0-9]{4})\b)?").unwrap()
});
static RU_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:(\w+)\s+)?\b([0-9]{1,2})\s+(января|февраля|марта|апреля|мая|июня|июля|августа|сентября|октября|ноября|декабря)\b(?:\s+([0-9]{3,4})(?:\s*(?:года\b|г\.))?)?").unwrap()
});
static DE_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([0-9]{1,2})\.\s*(Januar|Februar|März|April|Mai|Juni|Juli|August|September|Oktober|November|Dezember)\b").unwrap()
});

fn written_dates(t: &str, lang: &str) -> String {
    match lang {
        "en" => {
            let t = EN_MONTH_DAY.replace_all(t, |c: &Captures| {
                let day = numbers::en_ordinal(c[2].parse().unwrap_or(0)).unwrap_or_else(|| c[2].to_string());
                match c.get(4) {
                    Some(y) => format!("{} {day}, {}", &c[1], numbers::en_year(y.as_str().parse().unwrap_or(0))),
                    None => format!("{} {day}", &c[1]),
                }
            });
            EN_DAY_MONTH
                .replace_all(&t, |c: &Captures| {
                    let day = numbers::en_ordinal(c[1].parse().unwrap_or(0)).unwrap_or_else(|| c[1].to_string());
                    match c.get(3) {
                        Some(y) => format!("the {day} of {}, {}", &c[2], numbers::en_year(y.as_str().parse().unwrap_or(0))),
                        None => format!("the {day} of {}", &c[2]),
                    }
                })
                .into_owned()
        }
        "ru" => RU_DATE
            .replace_all(t, |c: &Captures| {
                let prev = c.get(1).map(|m| m.as_str()).unwrap_or("");
                // Dates are genitive as a time (пятого марта), dative after к,
                // nominative-neuter after на / по (на пятое марта).
                let case = match prev.to_lowercase().as_str() {
                    "к" | "ко" => RuCase::Dat,
                    "на" | "по" => RuCase::NomNeut,
                    _ => RuCase::Gen,
                };
                let day: u64 = c[2].parse().unwrap_or(0);
                let day_w = numbers::ru_ordinal(day, case).unwrap_or_else(|| c[2].to_string());
                let mut s = String::new();
                if !prev.is_empty() {
                    s.push_str(prev);
                    s.push(' ');
                }
                s.push_str(&day_w);
                s.push(' ');
                s.push_str(&c[3]);
                if let Some(y) = c.get(4) {
                    let yn: u64 = y.as_str().parse().unwrap_or(0);
                    let yw = numbers::ru_ordinal(yn, RuCase::Gen).unwrap_or_else(|| y.as_str().to_string());
                    s.push_str(&format!(" {yw} года"));
                }
                s
            })
            .into_owned(),
        "de" => DE_DATE
            .replace_all(t, |c: &Captures| {
                let day = numbers::de_ordinal_dative(c[1].parse().unwrap_or(0)).unwrap_or_else(|| c[1].to_string());
                format!("{day} {}", &c[2])
            })
            .into_owned(),
        _ => t.to_string(),
    }
}

// ── Ordinals ────────────────────────────────────────────────────────────

static EN_ORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([0-9]+)(st|nd|rd|th)\b").unwrap());
static FR_ORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([0-9]+)(ère|re|er|ème|eme|e)\b").unwrap());
static ES_ORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([0-9]+)\.?([ºª])").unwrap());
static RU_ORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([0-9]+)-(ыми|ими|ми|ого|его|го|ому|ему|му|ый|ий|ой|й|ая|яя|я|ое|ее|ые|ие|е|ых|их|х|ом|ем|м|ым|им)\b(\s+год)?").unwrap()
});
static RU_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    // Three or four digits: "2 года" is two years, not the second year.
    Regex::new(r"(?:(\w+)\s+)?\b([0-9]{3,4})\s*(?:(годом|году|года|год)\b|(гг?\.))").unwrap()
});
static RU_SCALE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([0-9]+)\s*(млрд|млн|тыс)\b\.?").unwrap());

fn ordinals(t: &str, lang: &str) -> String {
    match lang {
        "en" => EN_ORD
            .replace_all(t, |c: &Captures| {
                c[1].parse().ok().and_then(numbers::en_ordinal).unwrap_or_else(|| c[0].to_string())
            })
            .into_owned(),
        "fr" => FR_ORD
            .replace_all(t, |c: &Captures| {
                let fem = matches!(&c[2], "re" | "ère");
                c[1].parse().ok().and_then(|n| numbers::fr_ordinal(n, fem)).unwrap_or_else(|| c[0].to_string())
            })
            .into_owned(),
        "es" => ES_ORD
            .replace_all(t, |c: &Captures| {
                let fem = &c[2] == "ª";
                c[1].parse().ok().and_then(|n| numbers::es_ordinal(n, fem)).unwrap_or_else(|| c[0].to_string())
            })
            .into_owned(),
        "ru" => {
            let t = RU_ORD.replace_all(t, |c: &Captures| {
                let n: u64 = c[1].parse().unwrap_or(0);
                let decade_plural = c.get(3).is_some() || (n >= 100 && n % 10 == 0);
                let case = match &c[2] {
                    "ый" | "ий" | "ой" | "й" => RuCase::NomMasc,
                    "ая" | "яя" | "я" => RuCase::NomFem,
                    "ые" | "ие" => RuCase::NomPl,
                    "ое" | "ее" | "е" if decade_plural => RuCase::NomPl,
                    "ое" | "ее" | "е" => RuCase::NomNeut,
                    "ого" | "его" | "го" => RuCase::Gen,
                    "ому" | "ему" | "му" => RuCase::Dat,
                    "ом" | "ем" | "м" => RuCase::Prep,
                    "ым" | "им" => RuCase::Ins,
                    "ых" | "их" | "х" => RuCase::GenPl,
                    _ => RuCase::InsPl,
                };
                let tail = c.get(3).map(|m| m.as_str()).unwrap_or("");
                match numbers::ru_ordinal(n, case) {
                    Some(w) => format!("{w}{tail}"),
                    None => c[0].to_string(),
                }
            });
            let t = RU_YEAR.replace_all(&t, |c: &Captures| {
                let prev = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let n: u64 = c[2].parse().unwrap_or(0);
                let (case, noun) = match (c.get(3).map(|m| m.as_str()), c.get(4).map(|m| m.as_str())) {
                    (Some("год"), _) => (RuCase::NomMasc, "год"),
                    (Some("года"), _) => (RuCase::Gen, "года"),
                    (Some("году"), _) => (RuCase::Prep, "году"),
                    (Some(_), _) => (RuCase::Ins, "годом"),
                    // `гг.` is a range of years; read it as the plural.
                    (None, Some("гг.")) => (RuCase::GenPl, "годов"),
                    _ if matches!(prev.to_lowercase().as_str(), "в" | "во") => (RuCase::Prep, "году"),
                    _ => (RuCase::Gen, "года"),
                };
                let words = numbers::ru_ordinal(n, case).unwrap_or_else(|| c[2].to_string());
                if prev.is_empty() {
                    format!("{words} {noun}")
                } else {
                    format!("{prev} {words} {noun}")
                }
            });
            RU_SCALE
                .replace_all(&t, |c: &Captures| {
                    // 3.28 audit C1 — past MAX (or past u64) leave it to the
                    // digit reading below instead of "ноль тысяч".
                    let Some(n) = c[1].parse::<u64>().ok().filter(|n| *n <= numbers::MAX) else {
                        return c[0].to_string();
                    };
                    let (g, forms) = match &c[2] {
                        "млрд" => (RuGender::Masc, ["миллиард", "миллиарда", "миллиардов"]),
                        "млн" => (RuGender::Masc, ["миллион", "миллиона", "миллионов"]),
                        _ => (RuGender::Fem, ["тысяча", "тысячи", "тысяч"]),
                    };
                    format!(
                        "{} {}",
                        numbers::ru_cardinal(n, g),
                        numbers::ru_plural(n, forms[0], forms[1], forms[2])
                    )
                })
                .into_owned()
        }
        _ => t.to_string(),
    }
}

// ── Times and ranges ────────────────────────────────────────────────────

static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([01]?[0-9]|2[0-3]):([0-5][0-9])\b").unwrap());

fn times(t: &str, lang: &str) -> String {
    TIME.replace_all(t, |c: &Captures| {
        let h: u64 = c[1].parse().unwrap_or(0);
        let m: u64 = c[2].parse().unwrap_or(0);
        let card = |n: u64| numbers::cardinal(n, lang).unwrap_or_else(|| n.to_string());
        match lang {
            "en" => match m {
                0 => format!("{} o'clock", card(h)),
                1..=9 => format!("{} oh {}", card(h), card(m)),
                _ => format!("{} {}", card(h), card(m)),
            },
            "ru" => {
                let hw = format!("{} {}", card(h), numbers::ru_plural(h, "час", "часа", "часов"));
                match m {
                    0 => hw,
                    _ => format!("{hw} {} {}", numbers::ru_cardinal(m, RuGender::Fem), numbers::ru_plural(m, "минута", "минуты", "минут")),
                }
            }
            "de" => {
                let hw = if h == 1 { "ein".to_string() } else { card(h) };
                if m == 0 { format!("{hw} Uhr") } else { format!("{hw} Uhr {}", card(m)) }
            }
            "fr" => {
                let hw = if h == 1 { "une heure".to_string() } else { format!("{} heures", card(h)) };
                if m == 0 { hw } else { format!("{hw} {}", card(m)) }
            }
            _ => {
                let hw = if h == 1 { "una".to_string() } else { card(h) };
                if m == 0 { format!("{hw} en punto") } else { format!("{hw} y {}", card(m)) }
            }
        }
    })
    .into_owned()
}

static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([0-9])\s*[–-]\s*([0-9])").unwrap());

/// `1914–1918` → "1914 to 1918". Russian keeps the dash, read as a pause.
fn ranges(t: &str, lang: &str) -> String {
    let word = match lang {
        "en" => "to",
        "de" => "bis",
        "fr" => "à",
        "es" => "a",
        _ => return t.to_string(),
    };
    RANGE.replace_all(t, format!("$1 {word} $2").as_str()).into_owned()
}

// ── Numbers ─────────────────────────────────────────────────────────────

/// The integer part (with the language's grouping) and an optional fraction.
fn number_pattern(lang: &str) -> &'static str {
    match lang {
        "en" => r"([0-9]{1,3}(?:,[0-9]{3})+|[0-9]+)(?:\.([0-9]+))?",
        "de" | "es" => r"([0-9]{1,3}(?:\.[0-9]{3})+|[0-9]+)(?:[.,]([0-9]+))?",
        _ => r"([0-9]{1,3}(?:[\x{00A0}\x{202F}\x{2009}][0-9]{3})+|[0-9]+)(?:[.,]([0-9]+))?",
    }
}

static NUM_EN: LazyLock<Regex> = LazyLock::new(|| Regex::new(number_pattern("en")).unwrap());
static NUM_DE_ES: LazyLock<Regex> = LazyLock::new(|| Regex::new(number_pattern("de")).unwrap());
static NUM_RU_FR: LazyLock<Regex> = LazyLock::new(|| Regex::new(number_pattern("ru")).unwrap());

fn number_re(lang: &str) -> &'static Regex {
    match lang {
        "en" => &NUM_EN,
        "de" | "es" => &NUM_DE_ES,
        _ => &NUM_RU_FR,
    }
}

/// Russian prepositions that put a following number in the genitive.
const RU_GEN_PREPOSITIONS: &[&str] = &[
    "около", "до", "от", "из", "без", "для", "у", "после", "кроме", "более", "менее", "свыше",
    "порядка", "вокруг", "против", "среди", "возле", "вместо", "больше", "меньше",
];

/// Whether the word before byte `start` of `t` is a genitive preposition.
fn ru_genitive_before(t: &str, start: usize) -> bool {
    let before = t[..start].trim_end();
    let word: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    RU_GEN_PREPOSITIONS.contains(&word.to_lowercase().as_str())
}

/// A parsed number: the integer value (when it fits) and the fraction digits.
struct Num<'a> {
    int_digits: String,
    frac: Option<&'a str>,
}

impl Num<'_> {
    fn value(&self) -> Option<u64> {
        if self.int_digits.len() > 1 && self.int_digits.starts_with('0') {
            return None;
        }
        self.int_digits.parse().ok().filter(|n| *n <= numbers::MAX)
    }
}

fn parse_num<'a>(c: &Captures<'a>) -> Num<'a> {
    Num {
        int_digits: c[1].chars().filter(char::is_ascii_digit).collect(),
        frac: c.get(2).map(|m| m.as_str()),
    }
}

/// The words for a number, or its digits one by one when it is too long or
/// has leading zeros.
fn spell(n: &Num, lang: &str) -> String {
    let int = match n.value() {
        Some(v) => numbers::cardinal(v, lang).unwrap_or_else(|| n.int_digits.clone()),
        None => numbers::digits(&n.int_digits, lang),
    };
    let Some(frac) = n.frac else { return int };
    let point = match lang {
        "en" => "point",
        "ru" => "запятая",
        "de" => "Komma",
        "fr" => "virgule",
        _ => "coma",
    };
    // English and German read the decimals digit by digit; the others say
    // the number after the comma, unless it opens with a zero.
    let frac_w = if matches!(lang, "en" | "de") || frac.starts_with('0') || frac.len() > 6 {
        numbers::digits(frac, lang)
    } else {
        numbers::cardinal(frac.parse().unwrap_or(0), lang).unwrap_or_else(|| frac.to_string())
    };
    format!("{int} {point} {frac_w}")
}

static MONEY_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([$€£₽])\s?([0-9]{1,3}(?:[,.\x{00A0}\x{202F}][0-9]{3})+|[0-9]+)(?:[.,]([0-9]{2}))?\b").unwrap()
});
static MONEY_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([0-9]{1,3}(?:[,.\x{00A0}\x{202F}][0-9]{3})+|[0-9]+)(?:[.,]([0-9]{2}))?\s?(€|\$|£|₽|руб\.|EUR\b|USD\b)").unwrap()
});

#[derive(Clone, Copy)]
enum Currency {
    Dollar,
    Euro,
    Pound,
    Rouble,
}

fn currency_of(sym: &str) -> Currency {
    match sym {
        "$" | "USD" => Currency::Dollar,
        "€" | "EUR" => Currency::Euro,
        "£" => Currency::Pound,
        _ => Currency::Rouble,
    }
}

/// (singular, plural-or-few, many) for the unit and its hundredth.
fn currency_words(cur: Currency, lang: &str) -> ([&'static str; 3], [&'static str; 3]) {
    use Currency::*;
    match (lang, cur) {
        ("ru", Dollar) => (["доллар", "доллара", "долларов"], ["цент", "цента", "центов"]),
        ("ru", Euro) => (["евро", "евро", "евро"], ["цент", "цента", "центов"]),
        ("ru", Pound) => (["фунт", "фунта", "фунтов"], ["пенс", "пенса", "пенсов"]),
        ("ru", Rouble) => (["рубль", "рубля", "рублей"], ["копейка", "копейки", "копеек"]),
        ("de", Dollar) => (["Dollar", "Dollar", "Dollar"], ["Cent", "Cent", "Cent"]),
        ("de", Euro) => (["Euro", "Euro", "Euro"], ["Cent", "Cent", "Cent"]),
        ("de", Pound) => (["Pfund", "Pfund", "Pfund"], ["Pence", "Pence", "Pence"]),
        ("de", Rouble) => (["Rubel", "Rubel", "Rubel"], ["Kopeke", "Kopeken", "Kopeken"]),
        ("fr", Dollar) => (["dollar", "dollars", "dollars"], ["cent", "cents", "cents"]),
        ("fr", Euro) => (["euro", "euros", "euros"], ["centime", "centimes", "centimes"]),
        ("fr", Pound) => (["livre", "livres", "livres"], ["penny", "pence", "pence"]),
        ("fr", Rouble) => (["rouble", "roubles", "roubles"], ["kopeck", "kopecks", "kopecks"]),
        ("es", Dollar) => (["dólar", "dólares", "dólares"], ["centavo", "centavos", "centavos"]),
        ("es", Euro) => (["euro", "euros", "euros"], ["céntimo", "céntimos", "céntimos"]),
        ("es", Pound) => (["libra", "libras", "libras"], ["penique", "peniques", "peniques"]),
        ("es", Rouble) => (["rublo", "rublos", "rublos"], ["kopek", "kopeks", "kopeks"]),
        (_, Dollar) => (["dollar", "dollars", "dollars"], ["cent", "cents", "cents"]),
        (_, Euro) => (["euro", "euros", "euros"], ["cent", "cents", "cents"]),
        (_, Pound) => (["pound", "pounds", "pounds"], ["penny", "pence", "pence"]),
        (_, Rouble) => (["rouble", "roubles", "roubles"], ["kopeck", "kopecks", "kopecks"]),
    }
}

fn amount_words(n: u64, forms: [&str; 3], lang: &str, feminine_ru: bool) -> String {
    let words = match lang {
        "ru" => numbers::ru_cardinal(n, if feminine_ru { RuGender::Fem } else { RuGender::Masc }),
        "es" => numbers::es_apocope(&numbers::cardinal(n, "es").unwrap_or_default()),
        "de" if n == 1 => "ein".to_string(),
        "fr" if n == 1 && forms[0].ends_with('e') => "une".to_string(),
        _ => numbers::cardinal(n, lang).unwrap_or_else(|| n.to_string()),
    };
    let noun = match lang {
        "ru" => numbers::ru_plural(n, forms[0], forms[1], forms[2]),
        _ if n == 1 => forms[0],
        // French uses the singular for 0 and 1.
        "fr" if n == 0 => forms[0],
        _ => forms[2],
    };
    format!("{words} {noun}")
}

fn money_phrase(int: &str, cents: Option<&str>, sym: &str, lang: &str, genitive: bool) -> Option<String> {
    let digits: String = int.chars().filter(char::is_ascii_digit).collect();
    let n: u64 = digits.parse().ok().filter(|n| *n <= numbers::MAX)?;
    let cur = currency_of(sym);
    if lang == "ru" && genitive && cents.is_none() {
        let (sg, pl) = match cur {
            Currency::Dollar => ("доллара", "долларов"),
            Currency::Euro => ("евро", "евро"),
            Currency::Pound => ("фунта", "фунтов"),
            Currency::Rouble => ("рубля", "рублей"),
        };
        return Some(format!("{} {}", numbers::ru_cardinal_gen(n, RuGender::Masc), numbers::ru_gen_noun(n, sg, pl)));
    }
    let (unit, sub) = currency_words(cur, lang);
    let mut s = amount_words(n, unit, lang, false);
    if let Some(c) = cents.and_then(|c| c.parse::<u64>().ok()).filter(|c| *c > 0) {
        let joiner = match lang {
            "en" => " and ",
            "fr" => " et ",
            "es" => " con ",
            "de" => " und ",
            _ => " ",
        };
        s.push_str(joiner);
        s.push_str(&amount_words(c, sub, lang, matches!(cur, Currency::Rouble)));
    }
    Some(s)
}

fn money(t: &str, lang: &str) -> String {
    let genitive = |text: &str, c: &Captures| lang == "ru" && ru_genitive_before(text, c.get(0).map_or(0, |m| m.start()));
    let t = MONEY_BEFORE.replace_all(t, |c: &Captures| {
        money_phrase(&c[2], c.get(3).map(|m| m.as_str()), &c[1], lang, genitive(t, c)).unwrap_or_else(|| c[0].to_string())
    });
    let t2 = t.clone();
    MONEY_AFTER
        .replace_all(&t, |c: &Captures| {
            money_phrase(&c[1], c.get(2).map(|m| m.as_str()), &c[3], lang, genitive(&t2, c)).unwrap_or_else(|| c[0].to_string())
        })
        .into_owned()
}

static PCT_EN: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"{}\s?%", number_pattern("en"))).unwrap());
static PCT_DE_ES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"{}\s?%", number_pattern("de"))).unwrap());
static PCT_RU_FR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"{}[\s\x{{00A0}}\x{{202F}}]?%", number_pattern("ru"))).unwrap());

fn percent(t: &str, lang: &str) -> String {
    let re: &Regex = match lang {
        "en" => &PCT_EN,
        "de" | "es" => &PCT_DE_ES,
        _ => &PCT_RU_FR,
    };
    re.replace_all(t, |c: &Captures| {
        let n = parse_num(c);
        if lang == "ru" && n.frac.is_none() && ru_genitive_before(t, c.get(0).map_or(0, |m| m.start())) {
            if let Some(v) = n.value() {
                return format!(
                    "{} {}",
                    numbers::ru_cardinal_gen(v, RuGender::Masc),
                    numbers::ru_gen_noun(v, "процента", "процентов")
                );
            }
        }
        let words = spell(&n, lang);
        let unit = match lang {
            "en" => "percent",
            "ru" => match (n.frac, n.value()) {
                (Some(_), _) => "процента",
                (None, Some(v)) => numbers::ru_plural(v, "процент", "процента", "процентов"),
                _ => "процентов",
            },
            "de" => "Prozent",
            "fr" => "pour cent",
            _ => "por ciento",
        };
        format!("{words} {unit}")
    })
    .into_owned()
}

/// Every number still in the text, as words. A four-digit year reads as one
/// in English and German (nineteen eighty-four, neunzehnhundertvierundachtzig).
fn plain_numbers(t: &str, lang: &str) -> String {
    let re = number_re(lang);
    let mut out = String::with_capacity(t.len() + 32);
    let mut last = 0;
    for c in re.captures_iter(t) {
        let m = c.get(0).expect("whole match");
        out.push_str(&t[last..m.start()]);
        let n = parse_num(&c);
        let plain_int = n.frac.is_none() && c[1].len() == 4 && c[1].chars().all(|ch| ch.is_ascii_digit());
        let words = match (lang, n.value()) {
            ("ru", Some(v)) if n.frac.is_none() && ru_genitive_before(t, m.start()) => {
                numbers::ru_cardinal_gen(v, RuGender::Masc)
            }
            ("en", Some(v)) if plain_int && (1100..=2099).contains(&v) => numbers::en_year(v),
            ("de", Some(v)) if plain_int && (1100..=1999).contains(&v) => numbers::de_year(v),
            _ => spell(&n, lang),
        };
        // Keep a word joined to the number apart from it (MP3 → MP three).
        if t[..m.start()].chars().next_back().is_some_and(char::is_alphabetic) {
            out.push(' ');
        }
        out.push_str(&words);
        if t[m.end()..].chars().next().is_some_and(char::is_alphabetic) {
            out.push(' ');
        }
        last = m.end();
    }
    out.push_str(&t[last..]);
    out
}

static AMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s&\s").unwrap());

fn ampersand(t: &str, lang: &str) -> String {
    let w = match lang {
        "en" => " and ",
        "ru" => " и ",
        "de" => " und ",
        "fr" => " et ",
        _ => " y ",
    };
    AMP.replace_all(t, w).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_years_dates_and_abbreviations() {
        assert_eq!(expand("In 1984 Dr. Hale met Mr. Ross.", "en"), "In nineteen eighty-four Doctor Hale met Mister Ross.");
        assert_eq!(expand("See p. 12, e.g. the map.", "en"), "See page twelve, for example the map.");
        assert_eq!(expand("On March 5, 2021 it rained.", "en"), "On March fifth, twenty twenty-one it rained.");
        assert_eq!(expand("On 5 March 2021 it rained.", "en"), "On the fifth of March, twenty twenty-one it rained.");
        assert_eq!(expand("It was 2021-03-05.", "en"), "It was March fifth, twenty twenty-one.");
        assert_eq!(expand("the 21st floor", "en"), "the twenty-first floor");
        assert_eq!(expand("at 7:05 and 9:00", "en"), "at seven oh five and nine o'clock");
        assert_eq!(expand("1914–1918", "en"), "nineteen fourteen to nineteen eighteen");
        assert_eq!(expand("It cost $3.50, about 12%.", "en"), "It cost three dollars and fifty cents, about twelve percent.");
        assert_eq!(expand("12,500 men and 3.14", "en"), "twelve thousand five hundred men and three point one four");
        assert_eq!(expand("bread & salt", "en"), "bread and salt");
        assert_eq!(expand("an MP3 file", "en"), "an MP three file");
    }

    #[test]
    fn english_et_cetera_keeps_the_full_stop_that_ends_a_sentence() {
        assert_eq!(expand("Pens, ink, etc. Then rain.", "en"), "Pens, ink, et cetera. Then rain.");
        assert_eq!(expand("pens, ink, etc. and paper", "en"), "pens, ink, et cetera and paper");
        assert_eq!(expand("pens, etc.", "en"), "pens, et cetera.");
    }

    #[test]
    fn english_saint_or_street() {
        assert_eq!(expand("St. Paul lived on Baker St. now.", "en"), "Saint Paul lived on Baker Street now.");
    }

    #[test]
    fn abbreviations_need_a_word_boundary_and_their_condition() {
        // `p.` only before a number; not inside a word.
        assert_eq!(expand("a cap. b", "en"), "a cap. b");
        assert_eq!(expand("Act p. Two", "en"), "Act p. Two");
        // German `S.` only before a page number.
        assert_eq!(expand("Siehe S. 5 und S. Bach", "de"), "Siehe Seite fünf und S. Bach");
    }

    #[test]
    fn russian_years_take_their_case() {
        assert_eq!(expand("в 1984 году", "ru"), "в тысяча девятьсот восемьдесят четвёртом году");
        assert_eq!(expand("в 1984 г. он уехал", "ru"), "в тысяча девятьсот восемьдесят четвёртом году он уехал");
        assert_eq!(expand("с 1984 г.", "ru"), "с тысяча девятьсот восемьдесят четвёртого года");
        assert_eq!(expand("1984 год был трудным", "ru"), "тысяча девятьсот восемьдесят четвёртый год был трудным");
        assert_eq!(expand("в 1990-х", "ru"), "в тысяча девятьсот девяностых");
        assert_eq!(expand("1990-е годы", "ru"), "тысяча девятьсот девяностые годы");
        assert_eq!(expand("на 2-м этаже", "ru"), "на втором этаже");
    }

    #[test]
    fn russian_dates_and_abbreviations() {
        assert_eq!(expand("Это было 5 марта 2021 года.", "ru"), "Это было пятого марта две тысячи двадцать первого года.");
        assert_eq!(expand("к 8 марта", "ru"), "к восьмому марта");
        assert_eq!(expand("т. е. книги, журналы и т. д. Потом", "ru"), "то есть книги, журналы и так далее. Потом");
        assert_eq!(expand("см. с. 12", "ru"), "смотри страница двенадцать");
        assert_eq!(expand("3 млн жителей", "ru"), "три миллиона жителей");
        // 3.28 audit C20 — non-ASCII digits are left as written, not
        // dropped or read as zero.
        assert_eq!(expand("١٢٣ млн", "ru"), "١٢٣ млн");
        assert!(!expand("١٢٣", "en").is_empty());
        // 3.28 audit C10 — the pronoun and centimetres stay.
        assert_eq!(expand("Я сказал им. Потом ушёл.", "ru"), "Я сказал им. Потом ушёл.");
        assert!(expand("Я сказал им. Длиной в метр.", "ru").starts_with("Я сказал им."));
        assert!(expand("театр им. Пушкина", "ru").contains("имени Пушкина"));
        assert!(expand("университет им. М. В. Ломоносова", "ru").contains("имени"));
        assert!(!expand("длиной 5 см.", "ru").contains("смотри"));
        assert!(expand("см. главу 3", "ru").starts_with("смотри"));
        // 3.28 audit C1 — this panicked (RU_HUNDREDS[10]).
        let huge = expand("1000000000000 тыс. рублей", "ru");
        assert!(!huge.contains("ноль тысяч"), "{huge}");
        assert_eq!(expand("рост на 21 %", "ru"), "рост на двадцать один процент");
        assert_eq!(expand("5 руб.", "ru"), "пять рублей");
        assert_eq!(expand("в 7:30", "ru"), "в семь часов тридцать минут");
        assert_eq!(expand("3,5 кг", "ru"), "три запятая пять кг");
    }

    #[test]
    fn german_french_spanish() {
        assert_eq!(expand("Am 5. März 1984 kam er, z. B. mit Nr. 7.", "de"), "Am fünften März neunzehnhundertvierundachtzig kam er, zum Beispiel mit Nummer sieben.");
        assert_eq!(expand("Es kostet 12,50 €.", "de"), "Es kostet zwölf Euro und fünfzig Cent.");
        assert_eq!(expand("1.500 Menschen", "de"), "eintausendfünfhundert Menschen");
        assert_eq!(expand("M. Dupont, le 1er mars 1984, à 9:00.", "fr"), "Monsieur Dupont, le premier mars mille neuf cent quatre-vingt-quatre, à neuf heures.");
        assert_eq!(expand("le XIXe et le 2e", "fr"), "le XIXe et le deuxième");
        assert_eq!(expand("Mme Roux paie 5 %", "fr"), "Madame Roux paie cinq pour cent");
        assert_eq!(expand("El Sr. Gómez, el 1º de mayo, pagó 21 €.", "es"), "El señor Gómez, el primero de mayo, pagó veintiún euros.");
        assert_eq!(expand("la 3ª vez, p. ej. hoy", "es"), "la tercera vez, por ejemplo hoy");
    }

    #[test]
    fn long_and_zero_led_numbers_are_digits() {
        assert_eq!(expand("agent 007", "en"), "agent zero zero seven");
        assert_eq!(expand("1234567890123", "en"), "one two three four five six seven eight nine zero one two three");
    }

    #[test]
    fn russian_numbers_after_a_genitive_preposition_decline() {
        assert_eq!(expand("около 21 %", "ru"), "около двадцати одного процента");
        assert_eq!(expand("до 5 человек", "ru"), "до пяти человек");
        assert_eq!(expand("от 250 руб.", "ru"), "от двухсот пятидесяти рублей");
        assert_eq!(expand("за 250 руб.", "ru"), "за двести пятьдесят рублей");
        assert_eq!(expand("у 3 детей", "ru"), "у трёх детей");
        // A decimal stays in the nominative.
        assert_eq!(expand("около 3,5 %", "ru"), "около три запятая пять процента");
    }

    #[test]
    fn ordinary_counts_stay_cardinal() {
        assert_eq!(expand("2 года назад", "ru"), "два года назад");
        assert_eq!(expand("He was 25. Then he left.", "en"), "He was twenty-five. Then he left.");
        assert_eq!(expand("Prose without numbers stays as it is.", "en"), "Prose without numbers stays as it is.");
        assert_eq!(expand("Es waren 3 Katzen.", "de"), "Es waren drei Katzen.");
    }

    #[test]
    fn unknown_languages_pass_through() {
        assert_eq!(expand("1984 Dr.", "it"), "1984 Dr.");
    }
}
