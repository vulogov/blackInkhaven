//! 3.28 VL-E — Russian written as it is said, for the speech model.
//!
//! Supertonic reads every Russian letter at full value, so unstressed е and
//! я come out as "дье-вья-тсот" where a Russian speaker says "дивитсо́т",
//! and the soft т of пятьдеся́т stays hard. [`respell`] takes stress-marked
//! text (from [`super::stress::Stress::mark`]) and rewrites it closer to the
//! pronunciation, just before synthesis; the manuscript is never touched.
//!
//! Only number words are rewritten (пятьдеся́т, девятьсо́т, четвёртом,
//! ты́сяча): rewriting ordinary prose made the model sound more foreign, and
//! the numbers are where it stumbled most. Per number word, only when its
//! stress is known (a U+0301 mark or ё):
//!
//! 1. an unstressed е or я after a consonant, outside the last syllable,
//!    becomes и (девятьсо́т → дивитсо́т, во́семьдесят → во́симьдисят).
//!    After ж, ш, ц the vowel is kept; so is a vowel at the start of the
//!    word, after another vowel or after ь / ъ, and in the last syllable
//!    (пятьдеся́т keeps its я);
//! 2. ть before д is said as д (пятьдеся́т → пидися́т), and ть before с
//!    loses its ь (девятьсо́т → дивитсо́т).
//!
//! The unstressed о (го́ловы, "га́ловы") is left alone: the model reduces it
//! well enough once the stress is marked.

const ACUTE: char = '\u{301}';
const GRAVE: char = '\u{300}';

fn is_vowel(c: char) -> bool {
    matches!(c.to_lowercase().next(), Some('а' | 'е' | 'ё' | 'и' | 'о' | 'у' | 'ы' | 'э' | 'ю' | 'я'))
}

fn is_cyrillic_letter(c: char) -> bool {
    ('\u{0410}'..='\u{044F}').contains(&c) || c == 'ё' || c == 'Ё'
}

fn is_consonant(c: char) -> bool {
    is_cyrillic_letter(c) && !is_vowel(c) && !matches!(c, 'ь' | 'ъ' | 'Ь' | 'Ъ')
}

/// Russian `text` as the model should read it: stress marks from `dict`,
/// then, when `phonetic` is on, [`respell`].
pub fn prepare_ru(dict: &super::stress::Stress, text: &str, phonetic: bool) -> String {
    let marked = dict.mark(text).text;
    if phonetic { respell(&marked) } else { marked }
}

/// Rewrite every Russian word of stress-marked `text`.
pub fn respell(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if !is_cyrillic_letter(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() && (is_cyrillic_letter(chars[j]) || chars[j] == ACUTE || chars[j] == GRAVE) {
            j += 1;
        }
        out.extend(respell_word(&chars[i..j]));
        i = j;
    }
    out
}

/// Stems of the Russian number words, cardinal and ordinal, in every case.
const NUMBER_STEMS: &[&str] = &[
    "тысяч", "миллион", "миллиард", "двадцат", "тридцат", "сорок", "пятьдесят", "шестьдесят",
    "семьдесят", "восемьдесят", "пятидесят", "шестидесят", "семидесят", "восьмидесят", "девяност",
    "двест", "двухсот", "трист", "трёхсот", "четырест", "четырёхсот", "пятьсот", "пятисот", "шестьсот",
    "шестисот", "семьсот", "семисот", "восемьсот", "восьмисот", "девятьсот", "девятисот", "двенадцат",
    "четыр", "четвёрт", "четверт", "пят", "шест", "семь", "семи", "седьм", "семнадцат", "восем",
    "восьм", "девят", "десят", "одиннадцат", "тринадцат", "четырнадцат", "пятнадцат", "шестнадцат",
    "восемнадцат", "девятнадцат",
];

/// 3.28 audit C21 — what may follow a stem in a number word: the case
/// endings of cardinals, ordinals and `-ый` / `-овой` / `-ный` forms. A
/// bare prefix caught пятно́, семина́р, шестерня́.
const NUMBER_ENDINGS: &[&str] = &[
    "", "ь", "и", "ью", "а", "у", "е", "о", "ем", "ём", "ёх", "ех", "ьмя", "ям", "ями", "ях", "ами",
    "ам", "ах", "ей", "ов", "ы", "ом", "ой", "ый", "ий", "ая", "ое", "ую", "ые", "ых", "ым", "ыми",
    "ого", "ому", "ового", "овому", "овым", "овом", "овой", "овая", "овое", "овую", "овые", "овых",
    "овыми", "ный", "ная", "ное", "ную", "ного", "ному", "ным", "ном", "ной", "ные", "ных", "ными",
    // Collectives: пя́теро, шестеры́х, се́меро.
    "еро", "ерых", "ерым", "ерыми",
];

fn is_number_word(word: &[char]) -> bool {
    let plain: String =
        word.iter().filter(|c| **c != ACUTE && **c != GRAVE).flat_map(|c| c.to_lowercase()).collect();
    // A stem in ь (семь) is not a number before a vowel (семья́, семьи́).
    NUMBER_STEMS.iter().any(|s| {
        plain.strip_prefix(s).is_some_and(|rest| {
            NUMBER_ENDINGS.contains(&rest) && !(s.ends_with('ь') && rest.chars().next().is_some_and(is_vowel))
        })
    })
}

fn respell_word(word: &[char]) -> Vec<char> {
    if !is_number_word(word) {
        return word.to_vec();
    }
    // Vowel positions, and which one is stressed.
    let vowels: Vec<usize> = (0..word.len()).filter(|&k| is_vowel(word[k])).collect();
    if vowels.len() < 2 {
        return word.to_vec();
    }
    let stressed = vowels
        .iter()
        .position(|&k| word.get(k + 1) == Some(&ACUTE) || matches!(word[k], 'ё' | 'Ё'));
    let Some(stressed) = stressed else { return word.to_vec() };
    if vowels.iter().filter(|&&k| word.get(k + 1) == Some(&ACUTE) || matches!(word[k], 'ё' | 'Ё')).count() > 1 {
        // Two marks (a compound, or an author's secondary stress): leave it.
        return word.to_vec();
    }
    let last = vowels.len() - 1;
    let mut w = word.to_vec();
    for (n, &k) in vowels.iter().enumerate() {
        if n == stressed || n == last || k == 0 {
            continue;
        }
        let prev = w[k - 1];
        if !is_consonant(prev) || matches!(prev, 'ж' | 'ш' | 'ц' | 'Ж' | 'Ш' | 'Ц') {
            continue;
        }
        w[k] = match w[k] {
            'е' | 'я' => 'и',
            'Е' | 'Я' => 'И',
            c => c,
        };
    }
    // Consonant clusters across ь.
    let mut out = Vec::with_capacity(w.len());
    let mut k = 0;
    while k < w.len() {
        let (c, next, after) = (w[k], w.get(k + 1).copied(), w.get(k + 2).copied());
        if matches!(c, 'т' | 'Т') && matches!(next, Some('ь')) {
            match after {
                Some('д') => {
                    k += 2; // ть + д → д
                    continue;
                }
                Some('с') => {
                    out.push(c); // ть + с → тс
                    k += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
        k += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::respell;

    #[test]
    fn unstressed_e_and_ya_become_i_outside_the_last_syllable() {
        assert_eq!(
            respell("В ты́сяча девятьсо́т во́семьдесят четвёртом году́ он заплати́л пятьдеся́т рубле́й."),
            "В ты́сича дивитсо́т во́симьдисят читвёртом году́ он заплати́л пидися́т рубле́й."
        );
    }

    #[test]
    fn the_last_syllable_and_soft_positions_are_kept() {
        assert_eq!(respell("пя́теро девятью́"), "пя́тиро дивитью́");
        assert_eq!(respell("шести́ шестьсо́т"), "шести́ шестсо́т", "е after ш is kept");
    }

    #[test]
    fn ordinary_prose_is_left_as_written() {
        assert_eq!(respell("о́сенью семья́ семьи́ река́ ве́чером"), "о́сенью семья́ семьи́ река́ ве́чером");
        assert_eq!(respell("се́мьдесят семисо́т"), "се́мьдисят симисо́т");
    }

    #[test]
    fn words_without_a_known_stress_are_left_alone() {
        assert_eq!(respell("девятьсот Мара river 1984"), "девятьсот Мара river 1984");
        assert_eq!(respell("дом"), "дом");
    }

    #[test]
    fn case_is_kept() {
        assert_eq!(respell("Девятьсо́т"), "Дивитсо́т");
        assert_eq!(respell("Пятьдеся́т"), "Пидися́т");
    }

    /// 3.28 audit C21 — a stem is a number word only with a number's ending.
    #[test]
    fn only_number_words_are_number_words() {
        let w = |s: &str| super::is_number_word(&s.chars().collect::<Vec<_>>());
        for yes in ["пять", "пяти", "пятого", "пятнадцати", "двадцатью", "тысячами", "сорокового", "девяносто", "четырьмя", "миллионный"] {
            assert!(w(yes), "{yes}");
        }
        for no in ["пятно", "пятница", "семинар", "шестерня", "десятки", "семья"] {
            assert!(!w(no), "{no}");
        }
    }

}
