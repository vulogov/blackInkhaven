//! 3.28 VL-E — Russian stress marks for the speech model.
//!
//! Supertonic reads Russian well only when the stressed vowel of each word
//! carries a combining acute accent (U+0301): without it the model stresses
//! the wrong syllable and does not reduce the unstressed vowels
//! ("дьевьятсот" for девятьсо́т). [`Stress::mark`] adds the marks just before
//! synthesis, so they never reach the manuscript or the exports. Per word:
//!
//! 1. an author's own mark wins;
//! 2. a word of one syllable gets none;
//! 3. a written ё is the stress (no mark needed); a word the dictionary
//!    spells with ё (четвертом → четвёртом) has its ё restored;
//! 4. the RUAccent dictionary (about 3.2 million word forms, MIT) gives the
//!    stressed vowel. A homograph (за́мок / замо́к) gets the dictionary's
//!    default and is reported, for the author to settle with a mark;
//! 5. otherwise the word is left as written and reported as unknown.
//!
//! The dictionary is downloaded as RUAccent's JSON files with the model and
//! compiled once into [`COMPILED`]: three sorted, front-coded tables (about
//! 20 MB) searched in place.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The compiled dictionary, relative to the model directory.
pub const COMPILED: &str = "stress/ru/ru-stress.bin";
/// The RUAccent source files, relative to the model directory.
pub const ACCENTS: &str = "stress/ru/accents.json.gz";
pub const YO_WORDS: &str = "stress/ru/yo_words.json.gz";
pub const HOMOGRAPHS: &str = "stress/ru/omographs.json.gz";

/// Version 3: the homograph value packs the locative and genitive readings.
const MAGIC: &[u8; 8] = b"INKSTRS4";
const BLOCK: usize = 16;
const ACUTE: char = '\u{301}';
/// A homograph's value byte: the locative reading's vowel index in the low
/// nibble, the genitive singular's in the high nibble; [`NONE`] for none.
const NONE: u8 = 0x0F;
const GRAVE: char = '\u{300}';

fn is_vowel(c: char) -> bool {
    matches!(
        c,
        'а' | 'е' | 'ё' | 'и' | 'о' | 'у' | 'ы' | 'э' | 'ю' | 'я' | 'А' | 'Е' | 'Ё' | 'И' | 'О' | 'У' | 'Ы' | 'Э' | 'Ю' | 'Я'
    )
}

fn is_cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
}

// ── Front-coded tables ──────────────────────────────────────────────────

/// A sorted table of `(key, value byte)`, front-coded in blocks of
/// [`BLOCK`]. Entry: shared-prefix length, suffix length, suffix, value.
#[derive(Debug, Clone)]
struct Table {
    count: u32,
    /// Byte offset of each block in `data`.
    blocks: Vec<u32>,
    /// Range of the table's entries in the file buffer.
    data: std::ops::Range<usize>,
}

fn encode_table(entries: &mut Vec<(Vec<u8>, u8)>, out: &mut Vec<u8>) {
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.dedup_by(|a, b| a.0 == b.0);
    let mut data = Vec::new();
    let mut blocks = Vec::new();
    let mut prev: &[u8] = &[];
    for (i, (k, v)) in entries.iter().enumerate() {
        let shared = if i % BLOCK == 0 {
            blocks.push(data.len() as u32);
            0
        } else {
            k.iter().zip(prev).take_while(|(a, b)| a == b).count().min(255)
        };
        let suffix = &k[shared..];
        data.push(shared as u8);
        data.push(suffix.len() as u8);
        data.extend_from_slice(suffix);
        data.push(*v);
        prev = k;
    }
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    for b in &blocks {
        out.extend_from_slice(&b.to_le_bytes());
    }
    out.extend_from_slice(&data);
}

fn read_u32(buf: &[u8], at: usize) -> Option<u32> {
    buf.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn decode_table(buf: &[u8], at: usize) -> Option<(Table, usize)> {
    let count = read_u32(buf, at)?;
    let nblocks = read_u32(buf, at + 4)? as usize;
    let len = read_u32(buf, at + 8)? as usize;
    // 3.28 audit S4 — bound the reservation by what the file can hold.
    if nblocks > buf.len().saturating_sub(at + 12) / 4 {
        return None;
    }
    let mut blocks = Vec::with_capacity(nblocks);
    let mut p = at + 12;
    for _ in 0..nblocks {
        blocks.push(read_u32(buf, p)?);
        p += 4;
    }
    let data = p..p.checked_add(len)?;
    if data.end > buf.len() || !entries_valid(&buf[data.clone()], &blocks, count) {
        return None;
    }
    Some((Table { count, blocks, data: data.clone() }, data.end))
}

/// 3.28 audit S4 — walk every entry once, so `Table::get` can index
/// without checks: each entry fits, a shared prefix never exceeds the key
/// before it, every block starts on an entry with `shared = 0`, and the
/// count matches. A corrupt file reads as "not installed", not a panic.
fn entries_valid(data: &[u8], blocks: &[u32], count: u32) -> bool {
    let mut next_block = blocks.iter().map(|b| *b as usize).peekable();
    let (mut o, mut n_entries, mut prev_len) = (0usize, 0u64, 0usize);
    while o < data.len() {
        let (Some(&shared), Some(&n)) = (data.get(o), data.get(o + 1)) else {
            return false;
        };
        let (shared, n) = (shared as usize, n as usize);
        let at_block = next_block.peek() == Some(&o);
        if at_block {
            next_block.next();
            if shared != 0 {
                return false;
            }
        } else if n_entries == 0 || shared > prev_len {
            return false;
        }
        if o + 3 + n > data.len() {
            return false;
        }
        prev_len = shared + n;
        n_entries += 1;
        o += 3 + n;
    }
    next_block.next().is_none() && n_entries == count as u64 && (count == 0) == blocks.is_empty()
}

impl Table {
    fn get(&self, buf: &[u8], key: &[u8]) -> Option<u8> {
        let data = &buf[self.data.clone()];
        // The first key of a block is stored whole (shared = 0).
        let first = |b: usize| -> &[u8] {
            let o = self.blocks[b] as usize;
            let n = data[o + 1] as usize;
            &data[o + 2..o + 2 + n]
        };
        // The last block whose first key is not after `key`.
        let (mut lo, mut hi) = (0usize, self.blocks.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if first(mid) <= key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let b = lo.checked_sub(1)?;
        let mut o = self.blocks[b] as usize;
        let end = self.blocks.get(b + 1).map_or(data.len(), |n| *n as usize);
        let mut cur: Vec<u8> = Vec::with_capacity(64);
        while o < end {
            let shared = data[o] as usize;
            let n = data[o + 1] as usize;
            cur.truncate(shared);
            cur.extend_from_slice(&data[o + 2..o + 2 + n]);
            let v = data[o + 2 + n];
            match cur.as_slice().cmp(key) {
                std::cmp::Ordering::Equal => return Some(v),
                std::cmp::Ordering::Greater => return None,
                std::cmp::Ordering::Less => {}
            }
            o += 3 + n;
        }
        None
    }
}

// ── Compiling RUAccent's JSON ───────────────────────────────────────────

/// Read a gzipped JSON object entry by entry (the accents file has 3.2
/// million keys; a `HashMap` of it would need several hundred MB).
fn for_each_entry(path: &Path, mut f: impl FnMut(String, serde_json::Value)) -> Result<(), String> {
    use serde::de::{Deserializer, MapAccess, Visitor};
    struct V<'a, F: FnMut(String, serde_json::Value)>(&'a mut F);
    impl<'de, F: FnMut(String, serde_json::Value)> Visitor<'de> for V<'_, F> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some((k, v)) = map.next_entry::<String, serde_json::Value>()? {
                (self.0)(k, v);
            }
            Ok(())
        }
    }
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reader = std::io::BufReader::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    let mut de = serde_json::Deserializer::from_reader(reader);
    de.deserialize_map(V(&mut f)).map_err(|e| format!("{}: {e}", path.display()))
}

/// `аар+оновец` → the index of the stressed vowel among the word's vowels.
fn stressed_vowel(marked: &str) -> Option<u8> {
    if marked.matches('+').count() != 1 {
        return None;
    }
    let (before, after) = marked.split_once('+')?;
    after.chars().next().filter(|c| is_vowel(*c))?;
    u8::try_from(before.chars().filter(|c| is_vowel(*c)).count()).ok()
}

fn usable_key(k: &str) -> Option<Vec<u8>> {
    let k = k.to_lowercase();
    (!k.is_empty() && k.len() <= 255 && !k.contains(' ')).then(|| k.into_bytes())
}

/// Compile the RUAccent files under `dir` into [`COMPILED`]. Returns the
/// number of stressed word forms.
pub fn compile(dir: &Path) -> Result<u32, String> {
    let mut accents = Vec::new();
    for_each_entry(&dir.join(ACCENTS), |k, v| {
        if let (Some(key), Some(idx)) = (usable_key(&k), v.as_str().and_then(stressed_vowel)) {
            accents.push((key, idx));
        }
    })?;
    let mut yo = Vec::new();
    for_each_entry(&dir.join(YO_WORDS), |k, v| {
        let (Some(key), Some(target)) = (usable_key(&k), v.as_str()) else { return };
        // The value is the word with its ё: keep the char index of the first.
        if let Some(i) = target.chars().position(|c| c == 'ё' || c == 'Ё') {
            if let Ok(i) = u8::try_from(i) {
                yo.push((key, i));
            }
        }
    })?;
    // The order and the survivor of a duplicate key are `encode_table`'s.
    accents.sort_by(|a, b| a.0.cmp(&b.0));
    accents.dedup_by(|a, b| a.0 == b.0);
    let by_word = |w: &str| accents.binary_search_by(|(k, _)| k.as_slice().cmp(w.as_bytes())).ok().map(|i| accents[i].1);
    let mut homographs = Vec::new();
    for_each_entry(&dir.join(HOMOGRAPHS), |k, v| {
        let Some(key) = usable_key(&k) else { return };
        // The reading stressed on the final vowel: after в / на it is the
        // locative of a word in -у / -ю (в году́, в лесу́); after a genitive
        // preposition, the genitive singular of a word in -и / -ы (у реки́,
        // без воды́), where the other reading is the plural (ре́ки), and the
        // genitive plural of a noun with no ending (у воро́т, not во́рот).
        let vowels = k.chars().filter(|c| is_vowel(*c)).count();
        let last = k.chars().last().unwrap_or(' ');
        let final_stress = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str().and_then(stressed_vowel))
            .find(|i| usize::from(*i) + 1 == vowels && *i < NONE);
        let readings: Vec<u8> =
            v.as_array().into_iter().flatten().filter_map(|r| r.as_str().and_then(stressed_vowel)).collect();
        let (locative, genitive) = match (final_stress, last) {
            (Some(i), 'у' | 'ю') => (i, NONE),
            // у реки́ (река́), but у но́чи (ночь), у две́ри (дверь): the
            // nominative decides; without one, the stressed ending.
            (Some(i), 'и' | 'ы') => (NONE, nominative_stress(&k, by_word, &readings).unwrap_or(i)),
            (Some(i), c) if zero_ending_noun(&k, c) => (NONE, i),
            // The genitive singular of a masculine or neuter noun in -а / -я
            // is stressed where its nominative is: от го́рода (го́род, not
            // the plural города́), у мо́ря (мо́ре), but у окна́ (окно́).
            (_, 'а' | 'я') => (NONE, nominative_stress(&k, by_word, &readings).unwrap_or(NONE)),
            _ => (NONE, NONE),
        };
        homographs.push((key, genitive << 4 | locative));
    })?;
    let n = accents.len() as u32;
    let mut out = MAGIC.to_vec();
    encode_table(&mut accents, &mut out);
    encode_table(&mut yo, &mut out);
    encode_table(&mut homographs, &mut out);
    let dest = dir.join(COMPILED);
    // 3.28 audit C12 — a name of its own, so two compiles (the install
    // thread and a synthesis) cannot interleave in one file.
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = dest.with_extension(format!(
        "bin.{}.{}.part",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&tmp, &out).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(n)
}

/// Whether the dictionary's source files are in `dir`.
pub fn sources_present(dir: &Path) -> bool {
    [ACCENTS, YO_WORDS, HOMOGRAPHS].iter().all(|p| dir.join(p).is_file())
}

// ── The loaded dictionary ───────────────────────────────────────────────

/// The Russian stress dictionary, loaded.
#[derive(Debug, Clone)]
pub struct Stress {
    buf: Arc<Vec<u8>>,
    accents: Table,
    yo: Table,
    homographs: Table,
}

/// How one word was handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The author marked it.
    Author,
    /// One syllable, or no vowel.
    Single,
    /// Its ё carries the stress.
    Yo,
    /// From the dictionary.
    Known,
    /// From the dictionary, but the word has more than one reading.
    Homograph,
    /// Not in the dictionary: left to the model.
    Unknown,
}

/// The marked text and what the author may want to check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marked {
    pub text: String,
    /// Words (lowercase, in order, repeated) the dictionary does not know.
    pub unknown: Vec<String>,
    /// Homographs given the dictionary's default reading.
    pub homographs: Vec<String>,
}

impl Stress {
    /// Load [`COMPILED`] from `dir`, compiling it first when it is missing
    /// or older than the source files. `None` when the dictionary is not
    /// installed.
    pub fn load(dir: &Path) -> Result<Option<Stress>, String> {
        let compiled = dir.join(COMPILED);
        if !sources_present(dir) && !compiled.is_file() {
            return Ok(None);
        }
        let mtime = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let stale = match mtime(compiled.clone()) {
            None => true,
            Some(t) => sources_present(dir)
                && [ACCENTS, YO_WORDS, HOMOGRAPHS].iter().any(|p| mtime(dir.join(p)).is_some_and(|s| s > t)),
        };
        // 3.28 audit P8 — the 8-byte header, not the whole file.
        let older_format = || {
            use std::io::Read;
            let mut head = [0u8; 8];
            std::fs::File::open(&compiled).and_then(|mut f| f.read_exact(&mut head)).map(|_| &head != MAGIC).unwrap_or(true)
        };
        if stale || (sources_present(dir) && older_format()) {
            compile(dir)?;
        }
        let buf = std::fs::read(&compiled).map_err(|e| format!("{}: {e}", compiled.display()))?;
        Stress::from_bytes(buf).map(Some).ok_or_else(|| format!("{}: not a stress dictionary", compiled.display()))
    }

    fn from_bytes(buf: Vec<u8>) -> Option<Stress> {
        if buf.get(..8)? != MAGIC {
            return None;
        }
        let (accents, p) = decode_table(&buf, 8)?;
        let (yo, p) = decode_table(&buf, p)?;
        let (homographs, _) = decode_table(&buf, p)?;
        Some(Stress { buf: Arc::new(buf), accents, yo, homographs })
    }

    /// Stressed word forms in the dictionary.
    pub fn len(&self) -> u32 {
        self.accents.count
    }

    /// The index of the stressed vowel of `lower` (a lowercase word).
    pub fn lookup(&self, lower: &str) -> Option<u8> {
        self.accents.get(&self.buf, lower.as_bytes())
    }

    pub fn is_homograph(&self, lower: &str) -> bool {
        self.homographs.get(&self.buf, lower.as_bytes()).is_some()
    }

    /// The locative reading of a homograph (в году́), if it has one.
    fn locative(&self, lower: &str) -> Option<u8> {
        self.homographs.get(&self.buf, lower.as_bytes()).map(|v| v & 0x0F).filter(|v| *v != NONE)
    }

    /// The genitive singular reading of a homograph (у реки́), if it has one.
    fn genitive(&self, lower: &str) -> Option<u8> {
        self.homographs.get(&self.buf, lower.as_bytes()).map(|v| v >> 4).filter(|v| *v != NONE)
    }

    fn yo_position(&self, lower: &str) -> Option<usize> {
        self.yo.get(&self.buf, lower.as_bytes()).map(usize::from)
    }

    /// Add stress marks to every Russian word of `text`.
    pub fn mark(&self, text: &str) -> Marked {
        let mut m = Marked { text: String::with_capacity(text.len() + text.len() / 8), ..Default::default() };
        let chars: Vec<char> = text.chars().collect();
        let mut locative = false;
        let mut genitive = false;
        // Inside a prepositional phrase, before its head noun.
        let mut phrase = false;
        let mut i = 0;
        while i < chars.len() {
            if !is_cyrillic(chars[i]) {
                if !chars[i].is_whitespace() {
                    locative = false;
                    genitive = false;
                    phrase = false;
                }
                m.text.push(chars[i]);
                i += 1;
                continue;
            }
            let mut j = i;
            while j < chars.len()
                && (is_cyrillic(chars[j])
                    || chars[j] == ACUTE
                    || chars[j] == GRAVE
                    || (chars[j] == '-' && chars.get(j + 1).is_some_and(|c| is_cyrillic(*c)) && j > i))
            {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let lower = word.to_lowercase();
            let authored = word.contains(ACUTE) || word.contains(GRAVE);
            let (marked, outcome) = match (self.locative(&lower), self.genitive(&lower)) {
                (Some(v), _) if locative && !authored => (insert_mark(&word, v), Outcome::Known),
                (_, Some(v)) if genitive && !authored => (insert_mark(&word, v), Outcome::Known),
                _ => self.mark_word(&word),
            };
            // в / на open a locative phrase; it runs on through number words
            // and prepositional adjective endings (в тысяча девятьсот
            // восемьдесят четвёртом году́).
            locative = matches!(lower.as_str(), "в" | "во" | "на")
                || (locative && (is_number_word(&lower) || PREPOSITIONAL_ENDINGS.iter().any(|e| lower.ends_with(e))));
            // A genitive preposition, through feminine adjective endings
            // (у широкой реки́).
            // The noun that ends a prepositional phrase is often followed by
            // a genitive (на берегу́ реки́, у края воды́).
            let modifier = is_number_word(&lower) || ADJECTIVE_ENDINGS.iter().any(|e| lower.ends_with(e));
            let preposition = ANY_PREPOSITIONS.contains(&lower.as_str()) || GENITIVE_PREPOSITIONS.contains(&lower.as_str());
            genitive = GENITIVE_PREPOSITIONS.contains(&lower.as_str())
                || (genitive && GENITIVE_FEMININE_ENDINGS.iter().chain(GENITIVE_MASCULINE_ENDINGS).any(|e| lower.ends_with(e)))
                || (phrase && !preposition && !modifier);
            phrase = preposition || (phrase && modifier);
            match outcome {
                Outcome::Unknown => m.unknown.push(word.to_lowercase()),
                Outcome::Homograph => m.homographs.push(word.to_lowercase()),
                _ => {}
            }
            m.text.push_str(&marked);
            i = j;
        }
        m
    }

    /// One word (Cyrillic letters, inner hyphens, marks).
    pub fn mark_word(&self, word: &str) -> (String, Outcome) {
        if word.contains(ACUTE) || word.contains(GRAVE) {
            return (word.to_string(), Outcome::Author);
        }
        let vowels = word.chars().filter(|c| is_vowel(*c)).count();
        // Compound prepositions lean on the next word and carry no stress.
        if vowels <= 1 || matches!(word.to_lowercase().as_str(), "из-за" | "из-под" | "по-над") {
            return (word.to_string(), Outcome::Single);
        }
        let lower = word.to_lowercase();
        if lower.contains('ё') {
            // ё is stressed; a word with a second, stressed vowel elsewhere
            // is in the dictionary.
            return match self.lookup(&lower) {
                Some(v) if nth_vowel(&lower, v) != Some('ё') => (insert_mark(word, v), Outcome::Known),
                _ => (word.to_string(), Outcome::Yo),
            };
        }
        if let Some(pos) = self.yo_position(&lower) {
            let restored: String = word
                .chars()
                .enumerate()
                .map(|(k, c)| match (k == pos, c) {
                    (true, 'е') => 'ё',
                    (true, 'Е') => 'Ё',
                    _ => c,
                })
                .collect();
            if restored != word {
                return (restored, Outcome::Yo);
            }
        }
        if let Some(v) = preferred_reading(&lower) {
            return (insert_mark(word, v), Outcome::Known);
        }
        if let Some(v) = self.lookup(&lower) {
            let outcome = if self.is_homograph(&lower) { Outcome::Homograph } else { Outcome::Known };
            return (insert_mark(word, v), outcome);
        }
        if word.contains('-') {
            // по-моему is in the dictionary; a free compound is marked by part.
            let mut worst = Outcome::Known;
            let parts: Vec<String> = word
                .split('-')
                .map(|p| {
                    let (m, o) = self.mark_word(p);
                    if o == Outcome::Unknown || (o == Outcome::Homograph && worst != Outcome::Unknown) {
                        worst = o;
                    }
                    m
                })
                .collect();
            return (parts.join("-"), worst);
        }
        (word.to_string(), Outcome::Unknown)
    }
}

/// Homographs whose dictionary default is the rare reading: the everyday
/// one, as the index of its stressed vowel. RUAccent's default for
/// полудня / полудню / полудне is по́лудень ("the south", archaic); prose
/// means полдень (к полу́дню).
const PREFERRED_READINGS: &[(&str, u8)] = &[("полудня", 1), ("полудню", 1), ("полудне", 1)];

fn preferred_reading(lower: &str) -> Option<u8> {
    PREFERRED_READINGS.iter().find(|(w, _)| *w == lower).map(|(_, v)| *v)
}

const PREPOSITIONAL_ENDINGS: &[&str] = &["ом", "ем", "ём", "ой", "ей", "ых", "их"];

/// Prepositions that take only the genitive. Comparatives (больше, более)
/// and с (also instrumental) are left out.
const GENITIVE_PREPOSITIONS: &[&str] = &[
    "у", "до", "от", "ото", "из", "изо", "без", "безо", "для", "около", "после", "кроме", "вокруг",
    "против", "среди", "возле", "вместо", "мимо", "вдоль", "внутри", "напротив", "ради", "из-за",
    "из-под", "посреди", "близ", "насчёт", "вроде",
    // с / со also take the instrumental (с ним), which never ends in -а /
    // -я / -и / -ы, the endings the genitive readings are for (с горы́).
    "с", "со",
];
/// Genitive adjective endings, through which a genitive phrase runs on
/// (у широкой реки́, у старых воро́т).
const GENITIVE_FEMININE_ENDINGS: &[&str] = &["ой", "ей", "ых", "их"];
/// Masculine and neuter genitive adjective endings (от старого го́рода).
const GENITIVE_MASCULINE_ENDINGS: &[&str] = &["ого", "его"];
/// A word that, after a genitive preposition, can only be a genitive plural
/// with no ending (воро́т, доро́г): it ends in a hard consonant and not like
/// an adjective or a dative / locative plural.
/// The stressed vowel of the nominative singular behind a genitive
/// singular (дома → дом, окна → окно, моря → море, края → край, учителя →
/// учитель; реки → река, земли → земля, ночи → ночь), when it is one of
/// the homograph's `readings`.
fn nominative_stress(word: &str, by_word: impl Fn(&str) -> Option<u8>, readings: &[u8]) -> Option<u8> {
    let mut chars: Vec<char> = word.chars().collect();
    let last = chars.pop()?;
    let stem: String = chars.into_iter().collect();
    let candidates: &[&str] = match last {
        'а' => &["о", ""],
        'я' => &["е", "ь", "й"],
        'ы' => &["а"],
        _ => &["а", "я", "ь"],
    };
    candidates
        .iter()
        .filter_map(|end| by_word(&format!("{stem}{end}")))
        .find(|i| readings.contains(i))
}

fn zero_ending_noun(word: &str, last: char) -> bool {
    !is_vowel(last)
        && !matches!(last, 'й' | 'ь' | 'ъ')
        && !ADJECTIVE_ENDINGS.iter().chain(["ам", "ям", "ах", "ях"].iter()).any(|e| word.ends_with(e))
}

/// Prepositions with other cases, which also open a phrase.
const ANY_PREPOSITIONS: &[&str] = &[
    "в", "во", "на", "с", "со", "к", "ко", "по", "о", "об", "обо", "за", "под", "подо", "над", "надо",
    "перед", "передо", "при", "через", "про", "сквозь", "между",
];
/// Endings of adjectives, participles and pronouns, which come before the
/// head noun of a phrase.
const ADJECTIVE_ENDINGS: &[&str] = &[
    "ый", "ий", "ой", "ая", "яя", "ое", "ее", "ые", "ие", "ого", "его", "ому", "ему", "ым", "им", "ом",
    "ем", "ую", "юю", "ых", "их", "ыми", "ими", "ей",
];

/// A Russian cardinal number word (as `numbers` spells them).
fn is_number_word(w: &str) -> bool {
    const WORDS: &[&str] = &[
        "один", "одна", "одно", "два", "две", "три", "четыре", "пять", "шесть", "семь", "восемь",
        "девять", "десять", "одиннадцать", "двенадцать", "тринадцать", "четырнадцать", "пятнадцать",
        "шестнадцать", "семнадцать", "восемнадцать", "девятнадцать", "двадцать", "тридцать", "сорок",
        "пятьдесят", "шестьдесят", "семьдесят", "восемьдесят", "девяносто", "сто", "двести", "триста",
        "четыреста", "пятьсот", "шестьсот", "семьсот", "восемьсот", "девятьсот", "тысяча", "тысячи",
        "тысяч", "миллион", "миллиона", "миллионов",
    ];
    WORDS.contains(&w)
}

fn nth_vowel(word: &str, n: u8) -> Option<char> {
    word.chars().filter(|c| is_vowel(*c)).nth(usize::from(n))
}

/// `word` with U+0301 after its `n`-th vowel (none when that vowel is ё).
fn insert_mark(word: &str, n: u8) -> String {
    let mut out = String::with_capacity(word.len() + 2);
    let mut seen = 0u8;
    let mut done = false;
    for c in word.chars() {
        out.push(c);
        if !done && is_vowel(c) {
            if seen == n {
                if c != 'ё' && c != 'Ё' {
                    out.push(ACUTE);
                }
                done = true;
            }
            seen = seen.saturating_add(1);
        }
    }
    out
}

/// The dictionary of a model directory, loaded once per directory and kept
/// for the session (about 24 MB), shared as an `Arc` (3.28 audit P2: a
/// clone copied ~800 KB of block offsets per call). `None` when it is not
/// installed — not cached, so an install during the session is seen (audit
/// C12) — or cannot be read (cached and logged once, until [`forget`]).
pub fn shared(dir: &Path) -> Option<Arc<Stress>> {
    if let Some(hit) = cached(dir) {
        return hit;
    }
    // Loaded outside the lock: a first compile takes seconds.
    let loaded = match Stress::load(dir) {
        Ok(None) => return None,
        Ok(Some(s)) => Some(Arc::new(s)),
        Err(e) => {
            tracing::warn!(target: "inkhaven::speech", "Russian stress dictionary unavailable: {e}");
            None
        }
    };
    cache().lock().unwrap_or_else(|p| p.into_inner()).entry(dir.to_path_buf()).or_insert(loaded).clone()
}

type Cache = std::sync::Mutex<std::collections::HashMap<PathBuf, Option<Arc<Stress>>>>;

fn cache() -> &'static Cache {
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached(dir: &Path) -> Option<Option<Arc<Stress>>> {
    cache().lock().unwrap_or_else(|p| p.into_inner()).get(dir).cloned()
}

/// Drop a directory's cached dictionary (after an install or a remove).
pub fn forget(dir: &Path) {
    cache().lock().unwrap_or_else(|p| p.into_inner()).remove(dir);
}

/// The model directory the poetry tools look in: the local engine's, once it
/// has been resolved this session, else the per-user default.
static POETRY_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Remember the local engine's model directory for [`for_poetry`].
pub fn remember_dir(dir: &Path) {
    let _ = POETRY_DIR.set(dir.to_path_buf());
}

/// 3.28 VL-E — the dictionary for the Inner Poet's Russian metre and rhyme,
/// if installed. Never in unit tests, so they do not depend on the machine.
///
/// 3.28 audit P2 — the Inner Poet runs on the UI thread, so this never
/// compiles: until a fresh compiled file exists (speech compiles it on its
/// own thread), it is `None`.
pub fn for_poetry() -> Option<Arc<Stress>> {
    if cfg!(test) {
        return None;
    }
    let dir = POETRY_DIR.get().cloned().or_else(super::default_model_dir)?;
    if let Some(hit) = cached(&dir) {
        return hit;
    }
    if !compiled_is_fresh(&dir) {
        return None;
    }
    shared(&dir)
}

/// The compiled file exists, is of this format and is not older than its
/// sources (so loading it will not compile).
fn compiled_is_fresh(dir: &Path) -> bool {
    use std::io::Read;
    let compiled = dir.join(COMPILED);
    let mtime = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let Some(t) = mtime(compiled.clone()) else { return false };
    let mut head = [0u8; 8];
    let same_format = std::fs::File::open(&compiled).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == MAGIC;
    same_format && ![ACCENTS, YO_WORDS, HOMOGRAPHS].iter().any(|p| mtime(dir.join(p)).is_some_and(|s| s > t))
}

impl Stress {
    /// `word` with an acute on its stressed vowel — ё included, which speech
    /// leaves unmarked — for scansion. `None` when the author already marked
    /// it, it has one syllable, or the dictionary does not know it.
    pub fn mark_for_metre(&self, word: &str) -> Option<String> {
        if word.contains(ACUTE) || word.chars().filter(|c| is_vowel(*c)).count() <= 1 {
            return None;
        }
        let yo = self.yo_position(&word.to_lowercase());
        // The word with its ё restored (case kept), then looked up.
        let word: String = word
            .chars()
            .enumerate()
            .map(|(k, c)| match (Some(k) == yo, c) {
                (true, 'е') => 'ё',
                (true, 'Е') => 'Ё',
                _ => c,
            })
            .collect();
        let lower = word.to_lowercase();
        let v = self.lookup(&lower).or_else(|| {
            // An unknown word with ё: the ё is the stress.
            let k = lower.chars().filter(|c| is_vowel(*c)).position(|c| c == 'ё')?;
            u8::try_from(k).ok()
        })?;
        let mut out = String::with_capacity(word.len() + 2);
        let mut seen = 0u8;
        for c in word.chars() {
            out.push(c);
            if is_vowel(c) {
                if seen == v {
                    out.push(ACUTE);
                }
                seen = seen.saturating_add(1);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gz_json(path: &Path, json: &str) {
        let f = std::fs::File::create(path).unwrap();
        let mut e = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        e.write_all(json.as_bytes()).unwrap();
        e.finish().unwrap();
    }

    /// A small dictionary in RUAccent's format.
    fn fixture() -> (tempfile::TempDir, Stress) {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("stress/ru")).unwrap();
        let mut words = vec![
            ("река", "рек+а"),
            ("девятьсот", "девятьс+от"),
            ("пятого", "п+ятого"),
            ("пятьдесят", "пятьдес+ят"),
            ("четвёртом", "четв+ёртом"),
            ("замок", "з+амок"),
            ("по-моему", "по-м+оему"),
            ("около", "+около"),
            ("году", "г+оду"),
            ("реки", "р+еки"),
            ("ворот", "в+орот"),
            ("старших", "ст+арших"),
            ("полудню", "п+олудню"),
            ("город", "г+ород"),
            ("города", "город+а"),
            ("окно", "окн+о"),
            ("окна", "+окна"),
            ("море", "м+оре"),
            ("моря", "мор+я"),
            ("старого", "ст+арого"),
            ("ночь", "н+очь"),
            ("ночи", "н+очи"),
            ("аав", "аав"),
        ];
        // Enough words for several blocks.
        let filler: Vec<(String, String)> =
            (0..100).map(|i| (format!("слово{i:03}а"), format!("сл+ово{i:03}а"))).collect();
        let mut all: Vec<(String, String)> = words.drain(..).map(|(a, b)| (a.to_string(), b.to_string())).collect();
        all.extend(filler);
        let accents = serde_json::to_string(&all.into_iter().collect::<std::collections::BTreeMap<_, _>>()).unwrap();
        gz_json(&d.path().join(ACCENTS), &accents);
        gz_json(&d.path().join(YO_WORDS), r#"{"четвертом": "четвёртом", "еще": "ещё"}"#);
        gz_json(&d.path().join(HOMOGRAPHS), r#"{"замок": ["з+амок", "зам+ок"], "году": ["г+оду", "год+у"], "реки": ["р+еки", "рек+и"], "ворот": ["в+орот", "вор+от"], "старших": ["ст+арших", "старш+их"], "полудню": ["пол+удню", "полудн+ю"], "города": ["г+орода", "город+а"], "окна": ["+окна", "окн+а"], "моря": ["м+оря", "мор+я"], "ночи": ["н+очи", "ноч+и"]}"#);
        let s = Stress::load(d.path()).unwrap().unwrap();
        (d, s)
    }

    /// The everyday reading of полдень, not the dictionary's archaic
    /// по́лудень.
    #[test]
    fn noon_is_read_polUdnyu_not_the_archaic_south() {
        let (_d, s) = fixture();
        assert_eq!(s.mark("К полудню он вернулся.").text, "К полу\u{301}дню он вернулся.");
    }

    /// After a genitive preposition a noun in -а / -я is the genitive
    /// singular, stressed like its nominative — not the plural.
    #[test]
    fn a_genitive_in_a_is_stressed_like_its_nominative() {
        let (_d, s) = fixture();
        let a = "\u{301}";
        assert_eq!(s.mark("от города").text, format!("от го{a}рода"));
        assert_eq!(s.mark("от старого города").text, format!("от ста{a}рого го{a}рода"));
        assert_eq!(s.mark("у моря").text, format!("у мо{a}ря"));
        // Neuter with a stressed ending: у окна́.
        assert_eq!(s.mark("у окна").text, format!("у окна{a}"));
        // A genitive in -и: река́ → у реки́, but ночь → до но́чи.
        assert_eq!(s.mark("у реки").text, format!("у реки{a}"));
        assert_eq!(s.mark("с реки").text, format!("с реки{a}"));
        assert_eq!(s.mark("до ночи").text, format!("до но{a}чи"));
        // Without the preposition, the dictionary's default.
        assert_eq!(s.mark("Города стояли").text, format!("Города{a} стояли"));
    }

    /// 3.28 audit S4 — a corrupt table is refused at load, never indexed.
    #[test]
    fn a_corrupt_table_is_refused_not_indexed() {
        let mut entries: Vec<(Vec<u8>, u8)> =
            (0..40).map(|i| (format!("слово{i:03}").into_bytes(), 1)).collect();
        let mut buf = Vec::new();
        encode_table(&mut entries, &mut buf);
        let (t, end) = decode_table(&buf, 0).expect("a good table decodes");
        assert_eq!(end, buf.len());
        assert_eq!(t.get(&buf, "слово007".as_bytes()), Some(1));
        // A suffix length that runs past the end.
        let data_at = 12 + 4 * t.blocks.len();
        let mut bad = buf.clone();
        bad[data_at + 1] = 255;
        assert!(decode_table(&bad, 0).is_none());
        // A block offset in the middle of an entry.
        let mut bad = buf.clone();
        bad[16] = bad[16].wrapping_add(1);
        assert!(decode_table(&bad, 0).is_none());
        // A block count the file cannot hold is not reserved.
        let mut bad = buf.clone();
        bad[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_table(&bad, 0).is_none());
        // A wrong entry count.
        let mut bad = buf;
        bad[0] = bad[0].wrapping_add(1);
        assert!(decode_table(&bad, 0).is_none());
    }

    #[test]
    fn compiles_and_looks_up_every_word() {
        let (d, s) = fixture();
        assert!(d.path().join(COMPILED).is_file());
        assert_eq!(s.len(), 122, "the entry without a `+` is skipped");
        assert_eq!(s.lookup("река"), Some(1));
        assert_eq!(s.lookup("около"), Some(0));
        assert_eq!(s.lookup("слово042а"), Some(0));
        assert_eq!(s.lookup("слово099а"), Some(0));
        assert_eq!(s.lookup("аав"), None);
        assert_eq!(s.lookup("ааа"), None);
        assert_eq!(s.lookup("яяя"), None);
        assert!(s.is_homograph("замок"));
        assert!(!s.is_homograph("река"));
    }

    #[test]
    fn marks_follow_the_order_of_precedence() {
        let (_d, s) = fixture();
        let m = s.mark("Река́ и река, девятьсот, Пятого, четвертом, ещё, замок, по-моему, Мара.");
        assert_eq!(
            m.text,
            "Река́ и река́, девятьсо́т, Пя́того, четвёртом, ещё, за́мок, по-мо́ему, Мара."
        );
        assert_eq!(m.homographs, vec!["замок"]);
        assert_eq!(m.unknown, vec!["мара"]);
    }

    #[test]
    fn a_homograph_after_v_or_na_takes_its_locative_reading() {
        let (_d, s) = fixture();
        assert_eq!(s.mark("в году, к году, на году, Во году").text, "в году́, к го́ду, на году́, Во году́");
        // Punctuation between breaks the link.
        assert_eq!(s.mark("в, году").text, "в, го́ду");
        // Through number words and adjective endings.
        assert_eq!(s.mark("в девятьсот четвертом году").text, "в девятьсо́т четвёртом году́");
        assert_eq!(s.mark("в реке году").text, "в реке го́ду");
    }

    #[test]
    fn a_homograph_after_a_genitive_preposition_takes_its_genitive_reading() {
        let (_d, s) = fixture();
        assert_eq!(s.mark("у реки, из-за реки, реки текли").text, "у реки́, из-за реки́, ре́ки текли");
        assert_eq!(s.mark("у широкой реки").text, "у широкой реки́");
        assert_eq!(s.mark("у, реки").text, "у, ре́ки");
        assert_eq!(s.mark("у ре́ки").text, "у ре́ки", "an author's mark wins");
        // After the noun that ends a prepositional phrase.
        assert_eq!(s.mark("на берегу реки, на старом берегу реки").text, "на берегу реки́, на старом берегу реки́");
        assert_eq!(s.mark("на старом реки").text, "на старом ре́ки", "no head noun yet");
        // A genitive plural with no ending; not an adjective.
        assert_eq!(s.mark("у ворот, у старых ворот, ворот рубашки").text, "у воро́т, у старых воро́т, во́рот рубашки");
        assert_eq!(s.mark("у старших").text, "у ста́рших");
        assert_eq!(s.mark("Из-за реки").text, "Из-за реки́", "a compound preposition is unstressed");
    }

    #[test]
    fn an_older_compiled_file_is_rebuilt() {
        let (d, _s) = fixture();
        let path = d.path().join(COMPILED);
        let mut buf = std::fs::read(&path).unwrap();
        buf[..8].copy_from_slice(b"INKSTRS2");
        std::fs::write(&path, &buf).unwrap();
        let s = Stress::load(d.path()).unwrap().unwrap();
        assert_eq!(s.mark("у реки").text, "у реки́");
    }

    #[test]
    fn metre_marks_include_yo() {
        let (_d, s) = fixture();
        assert_eq!(s.mark_for_metre("река").as_deref(), Some("река́"));
        assert_eq!(s.mark_for_metre("четвертом").as_deref(), Some("четвё́ртом"));
        assert_eq!(s.mark_for_metre("ещё").as_deref(), Some("ещё́"));
        assert_eq!(s.mark_for_metre("река́"), None);
        assert_eq!(s.mark_for_metre("дом"), None);
        assert_eq!(s.mark_for_metre("мара"), None);
    }

    #[test]
    fn latin_and_one_syllable_words_are_left_alone() {
        let (_d, s) = fixture();
        assert_eq!(s.mark("Mara и дом, 1984.").text, "Mara и дом, 1984.");
    }

    #[test]
    fn a_damaged_file_is_not_loaded() {
        assert!(Stress::from_bytes(b"INKSTRS1\x05\x00".to_vec()).is_none());
        assert!(Stress::from_bytes(b"nonsense".to_vec()).is_none());
    }

    #[test]
    fn no_dictionary_is_none() {
        let d = tempfile::tempdir().unwrap();
        assert!(Stress::load(d.path()).unwrap().is_none());
    }

    /// Against the real RUAccent files: `INKHAVEN_SPEECH_MODEL_DIR=… cargo
    /// test --bin inkhaven speech::stress -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_dictionary_marks_the_vl_f_sentence() {
        let dir = PathBuf::from(std::env::var("INKHAVEN_SPEECH_MODEL_DIR").expect("set INKHAVEN_SPEECH_MODEL_DIR"));
        let t = std::time::Instant::now();
        let s = Stress::load(&dir).unwrap().expect("dictionary installed");
        eprintln!("load: {:?}, {} forms", t.elapsed(), s.len());
        let m = s.mark("В тысяча девятьсот восемьдесят четвертом году, то есть пятого марта, профессор купил три книги за двести пятьдесят рублей, около двадцати одного процента.");
        eprintln!("{}", m.text);
        assert_eq!(
            m.text,
            "В ты́сяча девятьсо́т во́семьдесят четвёртом году́, то есть пя́того ма́рта, профе́ссор купи́л три кни́ги за две́сти пятьдеся́т рубле́й, о́коло двадцати́ одного́ проце́нта."
        );
        assert!(m.unknown.is_empty(), "{:?}", m.unknown);
    }
}
