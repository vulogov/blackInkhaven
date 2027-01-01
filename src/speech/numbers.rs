//! 3.28 VL-F — numbers as words in the five book languages.
//!
//! Supertonic reads characters, and its own normaliser is basic ("TODO: Need
//! advanced normalizer" in its source): a digit string reaches the model as
//! digits and is spoken badly or not at all. These functions spell cardinals
//! and ordinals out. Russian ordinals take a case, because a year is almost
//! always an ordinal there (в 1984 году — в тысяча девятьсот восемьдесят
//! четвёртом году).
//!
//! The range is 0 to 999 999 999 999. A caller spells a longer number digit by
//! digit.

/// The largest number spelt as one cardinal.
pub const MAX: u64 = 999_999_999_999;

/// A number as cardinal words, or `None` past [`MAX`] or for an unknown language.
pub fn cardinal(n: u64, lang: &str) -> Option<String> {
    if n > MAX {
        return None;
    }
    Some(match lang {
        "en" => en_cardinal(n),
        "ru" => ru_cardinal(n, RuGender::Masc),
        "de" => de_cardinal(n),
        "fr" => fr_cardinal(n),
        "es" => es_cardinal(n),
        _ => return None,
    })
}

/// Each digit as a word: for a long number or one with leading zeros.
pub fn digits(s: &str, lang: &str) -> String {
    s.chars()
        .filter_map(|c| c.to_digit(10))
        .filter_map(|d| cardinal(d as u64, lang))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The plural form a Russian noun takes after `n`: 1 → `one`, 2–4 → `few`,
/// otherwise `many` (рубль, рубля, рублей).
pub fn ru_plural<'a>(n: u64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let (d, h) = (n % 10, n % 100);
    if d == 1 && h != 11 {
        one
    } else if (2..=4).contains(&d) && !(12..=14).contains(&h) {
        few
    } else {
        many
    }
}

// ── English ─────────────────────────────────────────────────────────────

const EN_ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const EN_TENS: [&str; 10] =
    ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

fn en_below_100(n: u64) -> String {
    if n < 20 {
        EN_ONES[n as usize].to_string()
    } else if n % 10 == 0 {
        EN_TENS[(n / 10) as usize].to_string()
    } else {
        format!("{}-{}", EN_TENS[(n / 10) as usize], EN_ONES[(n % 10) as usize])
    }
}

fn en_below_1000(n: u64) -> String {
    let (h, r) = (n / 100, n % 100);
    match (h, r) {
        (0, _) => en_below_100(r),
        (_, 0) => format!("{} hundred", EN_ONES[h as usize]),
        _ => format!("{} hundred and {}", EN_ONES[h as usize], en_below_100(r)),
    }
}

fn en_cardinal(n: u64) -> String {
    if n == 0 {
        return "zero".into();
    }
    let groups = [(1_000_000_000, "billion"), (1_000_000, "million"), (1_000, "thousand")];
    let mut parts = Vec::new();
    let mut rest = n;
    for (size, name) in groups {
        if rest >= size {
            parts.push(format!("{} {name}", en_below_1000(rest / size)));
            rest %= size;
        }
    }
    if rest > 0 {
        // "one thousand and five": the "and" a reader says before a last
        // group under a hundred.
        if !parts.is_empty() && rest < 100 {
            parts.push(format!("and {}", en_below_100(rest)));
        } else {
            parts.push(en_below_1000(rest));
        }
    }
    parts.join(" ")
}

/// A year as English speakers say it: 1984 → nineteen eighty-four, 1905 →
/// nineteen oh five, 1900 → nineteen hundred, 2005 → two thousand five,
/// 2021 → twenty twenty-one. Outside 1000–2099, the cardinal.
pub fn en_year(n: u64) -> String {
    if !(1000..=2099).contains(&n) || (2000..=2009).contains(&n) {
        return if (2001..=2009).contains(&n) {
            format!("two thousand {}", EN_ONES[(n % 10) as usize])
        } else {
            en_cardinal(n)
        };
    }
    let (hi, lo) = (n / 100, n % 100);
    match lo {
        0 => format!("{} hundred", en_below_100(hi)),
        1..=9 => format!("{} oh {}", en_below_100(hi), EN_ONES[lo as usize]),
        _ => format!("{} {}", en_below_100(hi), en_below_100(lo)),
    }
}

/// English ordinal: 1 → first, 21 → twenty-first, 100 → one hundredth.
pub fn en_ordinal(n: u64) -> Option<String> {
    let words = cardinal(n, "en")?;
    let (head, last) = match words.rfind([' ', '-']) {
        Some(i) => (&words[..=i], &words[i + 1..]),
        None => ("", words.as_str()),
    };
    let last = match last {
        "one" => "first".to_string(),
        "two" => "second".to_string(),
        "three" => "third".to_string(),
        "five" => "fifth".to_string(),
        "eight" => "eighth".to_string(),
        "nine" => "ninth".to_string(),
        "twelve" => "twelfth".to_string(),
        w if w.ends_with('y') => format!("{}ieth", &w[..w.len() - 1]),
        w => format!("{w}th"),
    };
    Some(format!("{head}{last}"))
}

// ── Russian ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuGender {
    Masc,
    Fem,
}

const RU_ONES_M: [&str; 20] = [
    "ноль", "один", "два", "три", "четыре", "пять", "шесть", "семь", "восемь", "девять", "десять",
    "одиннадцать", "двенадцать", "тринадцать", "четырнадцать", "пятнадцать", "шестнадцать",
    "семнадцать", "восемнадцать", "девятнадцать",
];
const RU_TENS: [&str; 10] = [
    "", "", "двадцать", "тридцать", "сорок", "пятьдесят", "шестьдесят", "семьдесят", "восемьдесят",
    "девяносто",
];
const RU_HUNDREDS: [&str; 10] = [
    "", "сто", "двести", "триста", "четыреста", "пятьсот", "шестьсот", "семьсот", "восемьсот",
    "девятьсот",
];

/// Each digit as its own word, for numbers past [`MAX`].
fn ru_digits(n: u64, ones: [&str; 20]) -> String {
    n.to_string()
        .bytes()
        .map(|b| ones[(b - b'0') as usize])
        .collect::<Vec<_>>()
        .join(" ")
}

fn ru_below_1000(n: u64, g: RuGender) -> Vec<&'static str> {
    let mut w = Vec::new();
    let (h, r) = (n / 100, n % 100);
    if h > 0 {
        w.push(RU_HUNDREDS[h as usize]);
    }
    let unit = if r < 20 {
        r
    } else {
        w.push(RU_TENS[(r / 10) as usize]);
        r % 10
    };
    if unit > 0 {
        w.push(match (unit, g) {
            (1, RuGender::Fem) => "одна",
            (2, RuGender::Fem) => "две",
            _ => RU_ONES_M[unit as usize],
        });
    }
    w
}

/// Russian cardinal. `g` is the gender of the last group (одна книга).
pub fn ru_cardinal(n: u64, g: RuGender) -> String {
    if n == 0 {
        return "ноль".into();
    }
    // 3.28 audit C1 — above MAX the billions group passes 999 and would
    // index past the tables; read such a number digit by digit.
    if n > MAX {
        return ru_digits(n, RU_ONES_M);
    }
    let groups: [(u64, RuGender, [&str; 3]); 3] = [
        (1_000_000_000, RuGender::Masc, ["миллиард", "миллиарда", "миллиардов"]),
        (1_000_000, RuGender::Masc, ["миллион", "миллиона", "миллионов"]),
        (1_000, RuGender::Fem, ["тысяча", "тысячи", "тысяч"]),
    ];
    let mut words: Vec<&str> = Vec::new();
    let mut rest = n;
    for (size, gender, forms) in groups {
        let q = rest / size;
        if q > 0 {
            // "тысяча", not "одна тысяча", for exactly one thousand at the head.
            if !(q == 1 && size == 1_000 && words.is_empty()) {
                words.extend(ru_below_1000(q, gender));
            }
            words.push(ru_plural(q, forms[0], forms[1], forms[2]));
            rest %= size;
        }
    }
    words.extend(ru_below_1000(rest, g));
    words.join(" ")
}

const RU_ONES_GEN: [&str; 20] = [
    "ноля", "одного", "двух", "трёх", "четырёх", "пяти", "шести", "семи", "восьми", "девяти",
    "десяти", "одиннадцати", "двенадцати", "тринадцати", "четырнадцати", "пятнадцати",
    "шестнадцати", "семнадцати", "восемнадцати", "девятнадцати",
];
const RU_TENS_GEN: [&str; 10] = [
    "", "", "двадцати", "тридцати", "сорока", "пятидесяти", "шестидесяти", "семидесяти",
    "восьмидесяти", "девяноста",
];
const RU_HUNDREDS_GEN: [&str; 10] = [
    "", "ста", "двухсот", "трёхсот", "четырёхсот", "пятисот", "шестисот", "семисот", "восьмисот",
    "девятисот",
];

fn ru_below_1000_gen(n: u64, g: RuGender) -> Vec<&'static str> {
    let mut w = Vec::new();
    let (h, r) = (n / 100, n % 100);
    if h > 0 {
        w.push(RU_HUNDREDS_GEN[h as usize]);
    }
    let unit = if r < 20 {
        r
    } else {
        w.push(RU_TENS_GEN[(r / 10) as usize]);
        r % 10
    };
    if unit > 0 {
        w.push(if unit == 1 && g == RuGender::Fem { "одной" } else { RU_ONES_GEN[unit as usize] });
    }
    w
}

/// Russian cardinal in the genitive (около двадцати одного, до пяти тысяч).
pub fn ru_cardinal_gen(n: u64, g: RuGender) -> String {
    if n == 0 {
        return "ноля".into();
    }
    if n > MAX {
        return ru_digits(n, RU_ONES_GEN);
    }
    let groups: [(u64, RuGender, [&str; 2]); 3] = [
        (1_000_000_000, RuGender::Masc, ["миллиарда", "миллиардов"]),
        (1_000_000, RuGender::Masc, ["миллиона", "миллионов"]),
        (1_000, RuGender::Fem, ["тысячи", "тысяч"]),
    ];
    let mut words: Vec<&str> = Vec::new();
    let mut rest = n;
    for (size, gender, forms) in groups {
        let q = rest / size;
        if q > 0 {
            if !(q == 1 && size == 1_000 && words.is_empty()) {
                words.extend(ru_below_1000_gen(q, gender));
            }
            words.push(if q % 10 == 1 && q % 100 != 11 { forms[0] } else { forms[1] });
            rest %= size;
        }
    }
    words.extend(ru_below_1000_gen(rest, g));
    words.join(" ")
}

/// The genitive of a noun after a genitive number: singular after …1
/// (одного процента), plural otherwise (пяти процентов).
pub fn ru_gen_noun<'a>(n: u64, gen_sg: &'a str, gen_pl: &'a str) -> &'a str {
    if n % 10 == 1 && n % 100 != 11 { gen_sg } else { gen_pl }
}

/// The case (and number) of a Russian ordinal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuCase {
    /// первый
    NomMasc,
    /// первая
    NomFem,
    /// первое
    NomNeut,
    /// первого
    Gen,
    /// первому
    Dat,
    /// первом
    Prep,
    /// первым
    Ins,
    /// первые
    NomPl,
    /// первых
    GenPl,
    /// первыми
    InsPl,
}

/// The ordinal stem of one number-word value, and whether it takes the
/// stressed ending (второй, not второый).
fn ru_ordinal_stem(v: u64) -> Option<(&'static str, bool)> {
    Some(match v {
        1 => ("перв", false),
        2 => ("втор", true),
        3 => ("трет", false), // special endings, see `ru_ordinal_ending`
        4 => ("четвёрт", false),
        5 => ("пят", false),
        6 => ("шест", true),
        7 => ("седьм", true),
        8 => ("восьм", true),
        9 => ("девят", false),
        10 => ("десят", false),
        11 => ("одиннадцат", false),
        12 => ("двенадцат", false),
        13 => ("тринадцат", false),
        14 => ("четырнадцат", false),
        15 => ("пятнадцат", false),
        16 => ("шестнадцат", false),
        17 => ("семнадцат", false),
        18 => ("восемнадцат", false),
        19 => ("девятнадцат", false),
        20 => ("двадцат", false),
        30 => ("тридцат", false),
        40 => ("сороков", true),
        50 => ("пятидесят", false),
        60 => ("шестидесят", false),
        70 => ("семидесят", false),
        80 => ("восьмидесят", false),
        90 => ("девяност", false),
        100 => ("сот", false),
        200 => ("двухсот", false),
        300 => ("трёхсот", false),
        400 => ("четырёхсот", false),
        500 => ("пятисот", false),
        600 => ("шестисот", false),
        700 => ("семисот", false),
        800 => ("восьмисот", false),
        900 => ("девятисот", false),
        1000 => ("тысячн", false),
        _ => return None,
    })
}

fn ru_ordinal_ending(stem: &str, stressed: bool, case: RuCase) -> String {
    if stem == "трет" {
        let e = match case {
            RuCase::NomMasc => "ий",
            RuCase::NomFem => "ья",
            RuCase::NomNeut => "ье",
            RuCase::Gen => "ьего",
            RuCase::Dat => "ьему",
            RuCase::Prep => "ьем",
            RuCase::Ins => "ьим",
            RuCase::NomPl => "ьи",
            RuCase::GenPl => "ьих",
            RuCase::InsPl => "ьими",
        };
        return format!("{stem}{e}");
    }
    let e = match case {
        RuCase::NomMasc if stressed => "ой",
        RuCase::NomMasc => "ый",
        RuCase::NomFem => "ая",
        RuCase::NomNeut => "ое",
        RuCase::Gen => "ого",
        RuCase::Dat => "ому",
        RuCase::Prep => "ом",
        RuCase::Ins => "ым",
        RuCase::NomPl => "ые",
        RuCase::GenPl => "ых",
        RuCase::InsPl => "ыми",
    };
    format!("{stem}{e}")
}

/// The genitive prefix of a round thousands count (двух|тысячный).
fn ru_thousands_prefix(t: u64) -> Option<&'static str> {
    Some(match t {
        2 => "двух",
        3 => "трёх",
        4 => "четырёх",
        5 => "пяти",
        6 => "шести",
        7 => "семи",
        8 => "восьми",
        9 => "девяти",
        10 => "десяти",
        20 => "двадцати",
        100 => "сто",
        _ => return None,
    })
}

/// Russian ordinal in `case`: 1984 → тысяча девятьсот восемьдесят четвёртый.
/// Only the last word declines. `None` from a million up, or for a round
/// thousands count without a compound form.
pub fn ru_ordinal(n: u64, case: RuCase) -> Option<String> {
    if n == 0 {
        return Some(ru_ordinal_ending("нулев", true, case));
    }
    if n >= 1_000_000 {
        return None;
    }
    if n % 1000 == 0 {
        let t = n / 1000;
        let prefix = if t == 1 { "" } else { ru_thousands_prefix(t)? };
        return Some(ru_ordinal_ending(&format!("{prefix}тысячн"), false, case));
    }
    let r100 = n % 100;
    let last = if r100 == 0 {
        n % 1000
    } else if r100 < 20 || r100 % 10 == 0 {
        r100
    } else {
        r100 % 10
    };
    let (stem, stressed) = ru_ordinal_stem(last)?;
    let head = n - last;
    let word = ru_ordinal_ending(stem, stressed, case);
    Some(if head == 0 { word } else { format!("{} {word}", ru_cardinal(head, RuGender::Masc)) })
}

// ── German ──────────────────────────────────────────────────────────────

const DE_ONES: [&str; 20] = [
    "null", "eins", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun", "zehn", "elf",
    "zwölf", "dreizehn", "vierzehn", "fünfzehn", "sechzehn", "siebzehn", "achtzehn", "neunzehn",
];
const DE_TENS: [&str; 10] =
    ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig"];

/// `ein` in compounds (einundzwanzig, einhundert), `eins` at the end.
fn de_unit(n: u64, at_end: bool) -> &'static str {
    if n == 1 && !at_end {
        "ein"
    } else {
        DE_ONES[n as usize]
    }
}

fn de_below_100(n: u64, at_end: bool) -> String {
    if n < 20 {
        if n == 1 {
            return de_unit(1, at_end).to_string();
        }
        DE_ONES[n as usize].to_string()
    } else if n % 10 == 0 {
        DE_TENS[(n / 10) as usize].to_string()
    } else {
        format!("{}und{}", de_unit(n % 10, false), DE_TENS[(n / 10) as usize])
    }
}

fn de_below_1000(n: u64, at_end: bool) -> String {
    let (h, r) = (n / 100, n % 100);
    let mut s = String::new();
    if h > 0 {
        s.push_str(de_unit(h, false));
        s.push_str("hundert");
    }
    if r > 0 {
        s.push_str(&de_below_100(r, at_end));
    }
    s
}

fn de_cardinal(n: u64) -> String {
    if n == 0 {
        return "null".into();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut rest = n;
    for (size, one, many) in [(1_000_000_000u64, "Milliarde", "Milliarden"), (1_000_000, "Million", "Millionen")] {
        let q = rest / size;
        if q > 0 {
            let count = if q == 1 { "eine".to_string() } else { de_below_1000(q, true) };
            parts.push(format!("{count} {}", if q == 1 { one } else { many }));
            rest %= size;
        }
    }
    // Below a million German writes one word.
    let mut word = String::new();
    let th = rest / 1000;
    if th > 0 {
        word.push_str(&de_below_1000(th, false));
        word.push_str("tausend");
    }
    let r = rest % 1000;
    if r > 0 {
        word.push_str(&de_below_1000(r, true));
    }
    if !word.is_empty() {
        parts.push(word);
    }
    parts.join(" ")
}

/// A German year: 1100–1999 as hundreds (neunzehnhundertvierundachtzig),
/// otherwise the cardinal (zweitausendeinundzwanzig).
pub fn de_year(n: u64) -> String {
    if (1100..=1999).contains(&n) {
        let (hi, lo) = (n / 100, n % 100);
        let mut s = format!("{}hundert", de_below_100(hi, false));
        if lo > 0 {
            s.push_str(&de_below_100(lo, true));
        }
        s
    } else {
        de_cardinal(n)
    }
}

/// German ordinal stem with the weak ending `-ten`/`-sten` (am fünften März).
pub fn de_ordinal_dative(n: u64) -> Option<String> {
    let base = match n {
        1 => return Some("ersten".into()),
        3 => return Some("dritten".into()),
        7 => return Some("siebten".into()),
        8 => return Some("achten".into()),
        _ => cardinal(n, "de")?,
    };
    Some(if n < 20 { format!("{base}ten") } else { format!("{base}sten") })
}

// ── French ──────────────────────────────────────────────────────────────

const FR_ONES: [&str; 17] = [
    "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze",
    "douze", "treize", "quatorze", "quinze", "seize",
];

fn fr_below_100(n: u64, at_end: bool) -> String {
    match n {
        0..=16 => FR_ONES[n as usize].to_string(),
        17..=19 => format!("dix-{}", FR_ONES[(n - 10) as usize]),
        _ => {
            let (t, u) = (n / 10, n % 10);
            let (base, rem) = match t {
                2 => ("vingt", u),
                3 => ("trente", u),
                4 => ("quarante", u),
                5 => ("cinquante", u),
                6 => ("soixante", u),
                7 => ("soixante", 10 + u),
                8 => ("quatre-vingt", u),
                _ => ("quatre-vingt", 10 + u),
            };
            match rem {
                0 if t == 8 && at_end => "quatre-vingts".to_string(),
                0 => base.to_string(),
                1 if t != 8 => format!("{base} et un"),
                11 if t == 7 => format!("{base} et onze"),
                r => format!("{base}-{}", fr_below_100(r, at_end)),
            }
        }
    }
}

fn fr_below_1000(n: u64, at_end: bool) -> String {
    let (h, r) = (n / 100, n % 100);
    let mut parts = Vec::new();
    match h {
        0 => {}
        1 => parts.push("cent".to_string()),
        _ if r == 0 && at_end => parts.push(format!("{} cents", FR_ONES[h as usize])),
        _ => parts.push(format!("{} cent", FR_ONES[h as usize])),
    }
    if r > 0 {
        parts.push(fr_below_100(r, at_end));
    }
    parts.join(" ")
}

fn fr_cardinal(n: u64) -> String {
    if n == 0 {
        return "zéro".into();
    }
    let mut parts = Vec::new();
    let mut rest = n;
    for (size, one, many) in [(1_000_000_000u64, "milliard", "milliards"), (1_000_000, "million", "millions")] {
        let q = rest / size;
        if q > 0 {
            parts.push(format!("{} {}", fr_below_1000(q, true), if q == 1 { one } else { many }));
            rest %= size;
        }
    }
    let th = rest / 1000;
    if th > 0 {
        // "mille", never "un mille"; "deux mille" never takes an s.
        if th == 1 {
            parts.push("mille".to_string());
        } else {
            parts.push(format!("{} mille", fr_below_1000(th, false)));
        }
    }
    let r = rest % 1000;
    if r > 0 {
        parts.push(fr_below_1000(r, true));
    }
    parts.join(" ")
}

/// French ordinal: 1 → premier / première, 21 → vingt et unième.
pub fn fr_ordinal(n: u64, feminine: bool) -> Option<String> {
    if n == 1 {
        return Some(if feminine { "première" } else { "premier" }.into());
    }
    let words = cardinal(n, "fr")?;
    let (head, last) = match words.rfind([' ', '-']) {
        Some(i) => (&words[..=i], &words[i + 1..]),
        None => ("", words.as_str()),
    };
    let last = match last {
        "cinq" => "cinquième".to_string(),
        "neuf" => "neuvième".to_string(),
        "un" => "unième".to_string(),
        w => {
            let w = w.strip_suffix('s').filter(|_| w.ends_with("ts")).unwrap_or(w);
            format!("{}ième", w.strip_suffix('e').unwrap_or(w))
        }
    };
    Some(format!("{head}{last}"))
}

// ── Spanish ─────────────────────────────────────────────────────────────

const ES_ONES: [&str; 30] = [
    "cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve", "diez",
    "once", "doce", "trece", "catorce", "quince", "dieciséis", "diecisiete", "dieciocho",
    "diecinueve", "veinte", "veintiuno", "veintidós", "veintitrés", "veinticuatro", "veinticinco",
    "veintiséis", "veintisiete", "veintiocho", "veintinueve",
];
const ES_TENS: [&str; 10] =
    ["", "", "", "treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa"];
const ES_HUNDREDS: [&str; 10] = [
    "", "ciento", "doscientos", "trescientos", "cuatrocientos", "quinientos", "seiscientos",
    "setecientos", "ochocientos", "novecientos",
];

fn es_below_100(n: u64) -> String {
    if n < 30 {
        ES_ONES[n as usize].to_string()
    } else if n % 10 == 0 {
        ES_TENS[(n / 10) as usize].to_string()
    } else {
        format!("{} y {}", ES_TENS[(n / 10) as usize], ES_ONES[(n % 10) as usize])
    }
}

fn es_below_1000(n: u64) -> String {
    if n == 100 {
        return "cien".into();
    }
    let (h, r) = (n / 100, n % 100);
    let mut parts = Vec::new();
    if h > 0 {
        parts.push(ES_HUNDREDS[h as usize].to_string());
    }
    if r > 0 {
        parts.push(es_below_100(r));
    }
    parts.join(" ")
}

/// "uno" → "un" before a noun (un millón, veintiún mil).
pub fn es_apocope(words: &str) -> String {
    if let Some(head) = words.strip_suffix("veintiuno") {
        format!("{head}veintiún")
    } else if let Some(head) = words.strip_suffix("uno") {
        format!("{head}un")
    } else {
        words.to_string()
    }
}

fn es_cardinal(n: u64) -> String {
    if n == 0 {
        return "cero".into();
    }
    let mut parts = Vec::new();
    let mut rest = n;
    // Spanish counts in millions of thousands: mil millones, not a billion.
    let mil = rest / 1_000_000;
    if mil > 0 {
        parts.push(if mil == 1 {
            "un millón".to_string()
        } else {
            let thousands = mil / 1000;
            let units = mil % 1000;
            let mut s = Vec::new();
            if thousands > 0 {
                s.push(if thousands == 1 { "mil".to_string() } else { format!("{} mil", es_apocope(&es_below_1000(thousands))) });
            }
            if units > 0 {
                s.push(es_apocope(&es_below_1000(units)));
            }
            format!("{} millones", s.join(" "))
        });
        rest %= 1_000_000;
    }
    let th = rest / 1000;
    if th > 0 {
        parts.push(if th == 1 { "mil".to_string() } else { format!("{} mil", es_apocope(&es_below_1000(th))) });
    }
    let r = rest % 1000;
    if r > 0 {
        parts.push(es_below_1000(r));
    }
    parts.join(" ")
}

/// Spanish ordinal for 1–10 (primero … décimo), feminine with `-a`; above
/// ten Spanish speakers say the cardinal.
pub fn es_ordinal(n: u64, feminine: bool) -> Option<String> {
    let m = match n {
        1 => "primero",
        2 => "segundo",
        3 => "tercero",
        4 => "cuarto",
        5 => "quinto",
        6 => "sexto",
        7 => "séptimo",
        8 => "octavo",
        9 => "noveno",
        10 => "décimo",
        _ => return cardinal(n, "es"),
    };
    Some(if feminine { format!("{}a", &m[..m.len() - 1]) } else { m.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_cardinals_years_and_ordinals() {
        assert_eq!(cardinal(0, "en").unwrap(), "zero");
        assert_eq!(cardinal(42, "en").unwrap(), "forty-two");
        assert_eq!(cardinal(105, "en").unwrap(), "one hundred and five");
        assert_eq!(cardinal(1005, "en").unwrap(), "one thousand and five");
        assert_eq!(cardinal(12_345, "en").unwrap(), "twelve thousand three hundred and forty-five");
        assert_eq!(cardinal(2_000_000, "en").unwrap(), "two million");
        assert_eq!(en_year(1984), "nineteen eighty-four");
        assert_eq!(en_year(1905), "nineteen oh five");
        assert_eq!(en_year(1900), "nineteen hundred");
        assert_eq!(en_year(2000), "two thousand");
        assert_eq!(en_year(2005), "two thousand five");
        assert_eq!(en_year(2021), "twenty twenty-one");
        assert_eq!(en_ordinal(1).unwrap(), "first");
        assert_eq!(en_ordinal(12).unwrap(), "twelfth");
        assert_eq!(en_ordinal(20).unwrap(), "twentieth");
        assert_eq!(en_ordinal(21).unwrap(), "twenty-first");
        assert_eq!(en_ordinal(103).unwrap(), "one hundred and third");
        assert!(cardinal(MAX + 1, "en").is_none());
    }

    #[test]
    fn russian_cardinals_agree_in_gender_and_number() {
        assert_eq!(ru_cardinal(1, RuGender::Masc), "один");
        assert_eq!(ru_cardinal(1, RuGender::Fem), "одна");
        assert_eq!(ru_cardinal(1000, RuGender::Masc), "тысяча");
        assert_eq!(ru_cardinal(2000, RuGender::Masc), "две тысячи");
        assert_eq!(ru_cardinal(5000, RuGender::Masc), "пять тысяч");
        assert_eq!(ru_cardinal(21_000, RuGender::Masc), "двадцать одна тысяча");
        assert_eq!(ru_cardinal(1984, RuGender::Masc), "тысяча девятьсот восемьдесят четыре");
        assert_eq!(ru_cardinal(3_000_002, RuGender::Masc), "три миллиона два");
        assert_eq!(ru_plural(11, "рубль", "рубля", "рублей"), "рублей");
        assert_eq!(ru_plural(22, "рубль", "рубля", "рублей"), "рубля");
        assert_eq!(ru_plural(101, "рубль", "рубля", "рублей"), "рубль");
    }

    #[test]
    fn russian_genitive_cardinals() {
        assert_eq!(ru_cardinal_gen(21, RuGender::Masc), "двадцати одного");
        assert_eq!(ru_cardinal_gen(1, RuGender::Fem), "одной");
        assert_eq!(ru_cardinal_gen(40, RuGender::Masc), "сорока");
        assert_eq!(ru_cardinal_gen(90, RuGender::Masc), "девяноста");
        assert_eq!(ru_cardinal_gen(100, RuGender::Masc), "ста");
        assert_eq!(ru_cardinal_gen(250, RuGender::Masc), "двухсот пятидесяти");
        assert_eq!(ru_cardinal_gen(1000, RuGender::Masc), "тысячи");
        assert_eq!(ru_cardinal_gen(5000, RuGender::Masc), "пяти тысяч");
        assert_eq!(ru_cardinal_gen(21_000, RuGender::Masc), "двадцати одной тысячи");
        assert_eq!(ru_cardinal_gen(2_000_000, RuGender::Masc), "двух миллионов");
        assert_eq!(ru_gen_noun(21, "процента", "процентов"), "процента");
        assert_eq!(ru_gen_noun(11, "процента", "процентов"), "процентов");
    }

    #[test]
    fn russian_ordinals_decline_the_last_word() {
        assert_eq!(ru_ordinal(1984, RuCase::Prep).unwrap(), "тысяча девятьсот восемьдесят четвёртом");
        assert_eq!(ru_ordinal(1984, RuCase::NomMasc).unwrap(), "тысяча девятьсот восемьдесят четвёртый");
        assert_eq!(ru_ordinal(2021, RuCase::Gen).unwrap(), "две тысячи двадцать первого");
        assert_eq!(ru_ordinal(1900, RuCase::NomMasc).unwrap(), "тысяча девятисотый");
        assert_eq!(ru_ordinal(2000, RuCase::Prep).unwrap(), "двухтысячном");
        assert_eq!(ru_ordinal(1000, RuCase::NomMasc).unwrap(), "тысячный");
        assert_eq!(ru_ordinal(2, RuCase::NomMasc).unwrap(), "второй");
        assert_eq!(ru_ordinal(3, RuCase::Gen).unwrap(), "третьего");
        assert_eq!(ru_ordinal(1990, RuCase::GenPl).unwrap(), "тысяча девятьсот девяностых");
        assert_eq!(ru_ordinal(40, RuCase::NomMasc).unwrap(), "сороковой");
        assert_eq!(ru_ordinal(5, RuCase::NomNeut).unwrap(), "пятое");
        assert_eq!(ru_ordinal(13, RuCase::Prep).unwrap(), "тринадцатом");
        assert!(ru_ordinal(1_000_000, RuCase::NomMasc).is_none());
    }

    #[test]
    fn german_cardinals_are_one_word_below_a_million() {
        assert_eq!(cardinal(1, "de").unwrap(), "eins");
        assert_eq!(cardinal(21, "de").unwrap(), "einundzwanzig");
        assert_eq!(cardinal(101, "de").unwrap(), "einhunderteins");
        assert_eq!(cardinal(1984, "de").unwrap(), "eintausendneunhundertvierundachtzig");
        assert_eq!(cardinal(2_000_001, "de").unwrap(), "zwei Millionen eins");
        assert_eq!(cardinal(1_000_000, "de").unwrap(), "eine Million");
        assert_eq!(de_year(1984), "neunzehnhundertvierundachtzig");
        assert_eq!(de_year(2021), "zweitausendeinundzwanzig");
        assert_eq!(de_ordinal_dative(5).unwrap(), "fünften");
        assert_eq!(de_ordinal_dative(3).unwrap(), "dritten");
        assert_eq!(de_ordinal_dative(21).unwrap(), "einundzwanzigsten");
    }

    #[test]
    fn french_cardinals_count_by_twenties() {
        assert_eq!(cardinal(21, "fr").unwrap(), "vingt et un");
        assert_eq!(cardinal(71, "fr").unwrap(), "soixante et onze");
        assert_eq!(cardinal(75, "fr").unwrap(), "soixante-quinze");
        assert_eq!(cardinal(80, "fr").unwrap(), "quatre-vingts");
        assert_eq!(cardinal(81, "fr").unwrap(), "quatre-vingt-un");
        assert_eq!(cardinal(99, "fr").unwrap(), "quatre-vingt-dix-neuf");
        assert_eq!(cardinal(200, "fr").unwrap(), "deux cents");
        assert_eq!(cardinal(201, "fr").unwrap(), "deux cent un");
        assert_eq!(cardinal(1984, "fr").unwrap(), "mille neuf cent quatre-vingt-quatre");
        assert_eq!(cardinal(2000, "fr").unwrap(), "deux mille");
        assert_eq!(cardinal(80_000, "fr").unwrap(), "quatre-vingt mille");
        assert_eq!(fr_ordinal(1, false).unwrap(), "premier");
        assert_eq!(fr_ordinal(1, true).unwrap(), "première");
        assert_eq!(fr_ordinal(2, false).unwrap(), "deuxième");
        assert_eq!(fr_ordinal(5, false).unwrap(), "cinquième");
        assert_eq!(fr_ordinal(9, false).unwrap(), "neuvième");
        assert_eq!(fr_ordinal(21, false).unwrap(), "vingt et unième");
        assert_eq!(fr_ordinal(80, false).unwrap(), "quatre-vingtième");
        assert_eq!(fr_ordinal(11, false).unwrap(), "onzième");
    }

    #[test]
    fn spanish_cardinals_and_apocope() {
        assert_eq!(cardinal(21, "es").unwrap(), "veintiuno");
        assert_eq!(cardinal(35, "es").unwrap(), "treinta y cinco");
        assert_eq!(cardinal(100, "es").unwrap(), "cien");
        assert_eq!(cardinal(101, "es").unwrap(), "ciento uno");
        assert_eq!(cardinal(1984, "es").unwrap(), "mil novecientos ochenta y cuatro");
        assert_eq!(cardinal(21_000, "es").unwrap(), "veintiún mil");
        assert_eq!(cardinal(1_000_000, "es").unwrap(), "un millón");
        assert_eq!(cardinal(2_500_000, "es").unwrap(), "dos millones quinientos mil");
        assert_eq!(es_apocope("treinta y uno"), "treinta y un");
        assert_eq!(es_ordinal(1, false).unwrap(), "primero");
        assert_eq!(es_ordinal(1, true).unwrap(), "primera");
        assert_eq!(es_ordinal(7, true).unwrap(), "séptima");
    }

    #[test]
    fn digits_spell_each_one() {
        assert_eq!(digits("007", "en"), "zero zero seven");
        assert_eq!(digits("12", "ru"), "один два");
    }

    #[test]
    fn russian_cardinals_past_max_are_read_digit_by_digit_not_panicking() {
        assert_eq!(ru_cardinal(MAX + 1, RuGender::Masc).split(' ').count(), 13);
        assert!(ru_cardinal(u64::MAX, RuGender::Fem).starts_with("один восемь"));
        assert!(ru_cardinal_gen(u64::MAX, RuGender::Masc).starts_with("одного восьми"));
    }

}
