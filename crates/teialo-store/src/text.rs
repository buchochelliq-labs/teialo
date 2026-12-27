//! Lexical search for the in-memory backend, following SQLite's FTS5 as the
//! SQLite backend configures it (`porter unicode61`, `bm25`), so both rank
//! alike: words are lowercased, stripped of accents and stemmed, a query term
//! matches the start of a word, and hits are scored with BM25.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound;
use std::sync::Arc;

use teialo_core::{Authority, Record, vocab};
use unicode_normalization::UnicodeNormalization;

use crate::SearchHit;

/// BM25's usual constants, as in FTS5.
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// The weight of a word found in over half of the entities.
const MIN_IDF: f64 = 1e-6;

#[derive(Default)]
pub(crate) struct TextIndex {
    /// Entity id and its number of words.
    entities: Vec<(String, usize)>,
    words: usize,
    /// Stemmed word to the entities (by position) that have it, and how often.
    /// Stems are bytes: Porter's algorithm works on bytes, and dropping one of
    /// a doubled pair can leave something that is not UTF-8.
    postings: BTreeMap<Vec<u8>, Vec<(usize, usize)>>,
}

impl TextIndex {
    pub(crate) fn build(subjects: &BTreeMap<String, Vec<Arc<Record>>>) -> Self {
        let mut index = Self::default();
        for (position, (id, records)) in subjects.iter().enumerate() {
            let texts: BTreeSet<&str> = records
                .iter()
                .filter(|r| vocab::SEARCHABLE.contains(&r.claim.predicate.as_str()) && r.provenance.authority != Authority::Proposed)
                .filter_map(|r| r.claim.object.as_text())
                .collect();
            let mut counts: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
            for word in std::iter::once(id.as_str()).chain(texts).flat_map(words) {
                *counts.entry(word).or_default() += 1;
            }
            let length = counts.values().sum();
            index.words += length;
            index.entities.push((id.clone(), length));
            for (word, count) in counts {
                index.postings.entry(word).or_default().push((position, count));
            }
        }
        index
    }

    pub(crate) fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        // For each term: the entities with a word starting with it.
        let terms: Vec<HashMap<usize, usize>> = words(query).into_iter().map(|stem| self.starting_with(&stem)).collect();
        let Some(first) = terms.first() else { return Vec::new() };
        let mut matched: BTreeSet<usize> = first.keys().copied().filter(|e| terms.iter().all(|t| t.contains_key(e))).collect();
        if matched.is_empty() {
            matched = terms.iter().flat_map(|t| t.keys().copied()).collect();
        }

        let total = self.entities.len() as f64;
        let average = self.words as f64 / total;
        let idf: Vec<f64> =
            terms.iter().map(|t| ((total - t.len() as f64 + 0.5) / (t.len() as f64 + 0.5)).ln()).map(|idf| if idf <= 0.0 { MIN_IDF } else { idf }).collect();
        let mut hits: Vec<SearchHit> = matched
            .into_iter()
            .map(|entity| {
                let (id, length) = &self.entities[entity];
                let score = terms.iter().zip(&idf).fold(0.0, |score, (term, idf)| {
                    let count = term.get(&entity).copied().unwrap_or(0) as f64;
                    score + idf * ((count * (K1 + 1.0)) / (count + K1 * (1.0 - B + B * *length as f64 / average)))
                });
                SearchHit { id: id.clone(), score }
            })
            .collect();
        // Columns (`<asset id>#<column>`) rank after models and concepts: a model
        // has many columns, which would otherwise crowd the entities themselves out.
        hits.sort_by(|a, b| {
            vocab::whole(&a.id).is_some().cmp(&vocab::whole(&b.id).is_some()).then_with(|| b.score.total_cmp(&a.score)).then_with(|| a.id.cmp(&b.id))
        });
        hits.truncate(limit);
        hits
    }

    fn starting_with(&self, stem: &[u8]) -> HashMap<usize, usize> {
        let mut found = HashMap::new();
        let from = (Bound::Included(stem), Bound::Unbounded);
        for (_, postings) in self.postings.range::<[u8], _>(from).take_while(|(word, _)| word.starts_with(stem)) {
            for (entity, count) in postings {
                *found.entry(*entity).or_default() += count;
            }
        }
        found
    }
}

/// The stemmed words of `text`.
fn words(text: &str) -> Vec<Vec<u8>> {
    let folded: String = text.nfd().filter(|c| !matches!(c, '\u{300}'..='\u{36f}')).flat_map(char::to_lowercase).collect();
    folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(stem).collect()
}

/// Suffix rules, tried in order; the first whose suffix matches is the only one
/// considered, whether or not the rest of the word is long enough to apply it.
type Rules = &'static [(&'static str, &'static str)];

const STEP_2: Rules = &[
    ("ational", "ate"),
    ("tional", "tion"),
    ("enci", "ence"),
    ("anci", "ance"),
    ("izer", "ize"),
    ("logi", "log"),
    ("bli", "ble"),
    ("alli", "al"),
    ("entli", "ent"),
    ("eli", "e"),
    ("ousli", "ous"),
    ("ization", "ize"),
    ("ation", "ate"),
    ("ator", "ate"),
    ("alism", "al"),
    ("iveness", "ive"),
    ("fulness", "ful"),
    ("ousness", "ous"),
    ("aliti", "al"),
    ("iviti", "ive"),
    ("biliti", "ble"),
];
const STEP_3: Rules = &[("ical", "ic"), ("ness", ""), ("icate", "ic"), ("iciti", "ic"), ("ful", ""), ("ative", ""), ("alize", "al")];
const STEP_4: &[&str] =
    &["al", "ance", "ence", "er", "ic", "able", "ible", "ant", "ement", "ment", "ent", "ion", "ou", "ism", "ate", "iti", "ous", "ive", "ize"];

/// Porter's stemming algorithm (1980), with the two later changes FTS5 also has
/// (`bli` for `abli`, and `logi`).
fn stem(word: &str) -> Vec<u8> {
    let mut w = word.as_bytes().to_vec();
    if !(3..=64).contains(&w.len()) {
        return w;
    }

    // Step 1a: plurals.
    if w.ends_with(b"s") {
        let n = w.len();
        if (n > 4 && w.ends_with(b"sses")) || (n > 3 && w.ends_with(b"ies")) {
            w.truncate(n - 2);
        } else if !w.ends_with(b"ss") {
            w.truncate(n - 1);
        }
    }

    // Step 1b: -ed and -ing.
    if let Some(rest) = before(&w, "eed") {
        if measure(&w[..rest]) > 0 {
            w.truncate(rest + 2);
        }
    } else if let Some(rest) = before(&w, "ed").or_else(|| before(&w, "ing"))
        && has_vowel(&w[..rest])
    {
        w.truncate(rest);
        let n = w.len();
        if ["at", "bl", "iz"].iter().any(|s| before(&w, s).is_some()) {
            w.push(b'e');
        } else if n > 1 && w[n - 1] == w[n - 2] && !is_vowel(w[n - 1], false) && !matches!(w[n - 1], b'l' | b's' | b'z') {
            w.pop();
        } else if measure(&w) == 1 && ends_in_short_syllable(&w) {
            w.push(b'e');
        }
    }

    // Step 1c.
    if let Some((b'y', rest)) = w.split_last()
        && has_vowel(rest)
    {
        *w.last_mut().expect("not empty") = b'i';
    }

    for rules in [STEP_2, STEP_3] {
        if let Some((rest, with)) = rules.iter().find_map(|(suffix, with)| Some((before(&w, suffix)?, with)))
            && measure(&w[..rest]) > 0
        {
            w.truncate(rest);
            w.extend_from_slice(with.as_bytes());
        }
    }
    if let Some((rest, suffix)) = STEP_4.iter().find_map(|suffix| Some((before(&w, suffix)?, *suffix)))
        && measure(&w[..rest]) > 1
        && (suffix != "ion" || matches!(w[rest - 1], b's' | b't'))
    {
        w.truncate(rest);
    }

    // Step 5: a final e, and a double l.
    if let Some((b'e', rest)) = w.split_last() {
        let m = measure(rest);
        if m > 1 || (m == 1 && !ends_in_short_syllable(rest)) {
            w.pop();
        }
    }
    if w.ends_with(b"ll") && measure(&w[..w.len() - 1]) > 1 {
        w.pop();
    }
    w
}

/// Where `suffix` starts, when `word` ends with it and has something before it.
fn before(word: &[u8], suffix: &str) -> Option<usize> {
    (word.len() > suffix.len() && word.ends_with(suffix.as_bytes())).then(|| word.len() - suffix.len())
}

/// `y` is a vowel after a consonant.
fn is_vowel(letter: u8, after_consonant: bool) -> bool {
    matches!(letter, b'a' | b'e' | b'i' | b'o' | b'u') || (letter == b'y' && after_consonant)
}

/// For each letter, whether it is a consonant.
fn consonants(word: &[u8]) -> impl Iterator<Item = bool> + '_ {
    word.iter().scan(false, |previous, &letter| {
        *previous = !is_vowel(letter, *previous);
        Some(*previous)
    })
}

/// How many times a vowel is followed by a consonant.
fn measure(word: &[u8]) -> usize {
    let shape: Vec<bool> = consonants(word).collect();
    shape.windows(2).filter(|pair| pair == &[false, true]).count()
}

fn has_vowel(word: &[u8]) -> bool {
    // As FTS5: any y but the first letter counts.
    word.iter().enumerate().any(|(i, &letter)| is_vowel(letter, i > 0))
}

/// Ends consonant, vowel, consonant, where the last is not w, x or y.
fn ends_in_short_syllable(word: &[u8]) -> bool {
    let shape: Vec<bool> = consonants(word).collect();
    shape.ends_with(&[true, false, true]) && !matches!(word[word.len() - 1], b'w'..=b'y')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stemmed(word: &str) -> String {
        String::from_utf8(stem(word)).unwrap()
    }

    #[test]
    fn stems_words_and_folds_accents_and_case() {
        for (word, expected) in [("customers", "custom"), ("relational", "relat"), ("hopping", "hop"), ("agreed", "agre"), ("skies", "ski"), ("id", "id")] {
            assert_eq!(stemmed(word), expected, "{word}");
        }
        assert_eq!(words("Definição de RECEITA"), words("definicao de receita"));
        assert_eq!(words("concept:order_line"), words("concept order line"));
    }

    /// Every stem agrees with FTS5's, on words built to reach every rule.
    #[cfg(feature = "sqlite")]
    #[test]
    fn stems_as_fts5_does() {
        let starts = [
            "", "a", "b", "y", "tr", "ho", "hop", "hopp", "rel", "fall", "oper", "syst", "yell", "happy", "contr", "general", "adjust", "vietnam", "snow",
            "box",
        ];
        let mut endings: BTreeSet<String> = STEP_2.iter().chain(STEP_3).map(|(suffix, _)| suffix.to_string()).collect();
        endings.extend(
            STEP_4
                .iter()
                .chain(&["", "s", "es", "sses", "ies", "ed", "eed", "ing", "ating", "bled", "izing", "y", "e", "ll", "ss", "zz", "ée"])
                .map(|s| s.to_string()),
        );
        let mut all = BTreeSet::new();
        for start in starts {
            for a in &endings {
                for b in ["", "s", "ed", "ing", "ly", "y", "e", "ness", "ation"] {
                    all.insert(format!("{start}{a}{b}"));
                }
            }
        }
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE t USING fts5(word, tokenize = 'porter unicode61');
             CREATE VIRTUAL TABLE v USING fts5vocab(t, instance);",
        )
        .unwrap();
        let all: Vec<String> = all.into_iter().filter(|w| !w.is_empty()).collect();
        for (i, word) in all.iter().enumerate() {
            conn.execute("INSERT INTO t (rowid, word) VALUES (?1, ?2)", rusqlite::params![i as i64, word]).unwrap();
        }
        let mut stmt = conn.prepare("SELECT doc, term FROM v").unwrap();
        let theirs: Vec<(i64, String)> = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().map(Result::unwrap).collect();
        assert_eq!(theirs.len(), all.len());
        let wrong: Vec<_> = theirs.iter().map(|(i, term)| (&all[*i as usize], term)).filter(|(word, term)| words(word) != [term.as_bytes()]).collect();
        assert!(wrong.is_empty(), "{} of {}: {:?}", wrong.len(), all.len(), &wrong[..wrong.len().min(10)]);
    }
}
