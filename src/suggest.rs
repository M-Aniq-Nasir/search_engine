use crate::{lexicon_manager::LexiconManager, tokenizer::Tokenizer};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::sync::{Mutex, RwLock};

const QUERY_LOG: &str = "docs/query_log.tsv";
const MAX: usize = 5;
/// Raise before going public, so one person's search is not shown to others.
const MIN_QUERY_COUNT: u32 = 1;

pub struct Suggester {
    words: Vec<(String, u32)>, // sorted by word, with document frequency
    queries: RwLock<HashMap<String, u32>>,
    log: Mutex<File>,
}

/// Lowercase and collapse spaces, keeping one trailing space if typed.
fn normalize(q: &str) -> String {
    let mut s = q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    if !s.is_empty() && q.ends_with(char::is_whitespace) {
        s.push(' ');
    }
    s
}

impl Suggester {
    pub fn build(docs: &str, lex: &LexiconManager, tok: &Tokenizer) -> io::Result<Self> {
        let mut df: HashMap<String, u32> = HashMap::new();
        for line in BufReader::new(File::open(docs)?).split(b'\n') {
            let line = line?;
            let line = String::from_utf8_lossy(&line);
            let mut seen = HashSet::new();
            for field in line.split('\t').skip(2) {
                for w in field.split(|c: char| !c.is_alphanumeric()) {
                    if (2..=30).contains(&w.len()) {
                        seen.insert(w.to_lowercase());
                    }
                }
            }
            for w in seen {
                *df.entry(w).or_insert(0) += 1;
            }
        }
        let mut words: Vec<(String, u32)> = df
            .into_iter()
            .filter(|(w, _)| tok.tokenize(w).iter().any(|t| lex.get_word_id(t).is_some()))
            .collect();
        words.sort_unstable();

        let mut queries = HashMap::new();
        if let Ok(f) = File::open(QUERY_LOG) {
            for q in BufReader::new(f).lines() {
                *queries.entry(q?).or_insert(0) += 1;
            }
        }
        let log = OpenOptions::new().create(true).append(true).open(QUERY_LOG)?;
        Ok(Self { words, queries: RwLock::new(queries), log: Mutex::new(log) })
    }

    pub fn record(&self, query: &str) {
        let q = normalize(query).trim_end().to_string();
        if q.is_empty() || q.len() > 100 {
            return;
        }
        if let Err(e) = writeln!(self.log.lock().unwrap(), "{q}") {
            eprintln!("query log: {e}");
        }
        *self.queries.write().unwrap().entry(q).or_insert(0) += 1;
    }

    /// Past queries first, then completions of the last word.
    pub fn suggest(&self, input: &str) -> Vec<String> {
        let q = normalize(input);
        if q.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<String> = {
            let queries = self.queries.read().unwrap();
            let mut past: Vec<_> = queries
                .iter()
                .filter(|(s, n)| **n >= MIN_QUERY_COUNT && s.starts_with(&q))
                .collect();
            past.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            past.into_iter().take(MAX).map(|(s, _)| s.clone()).collect()
        };

        let (head, last) = q.split_at(q.rfind(' ').map_or(0, |i| i + 1));
        if !last.is_empty() {
            let start = self.words.partition_point(|w| w.0.as_str() < last);
            let mut found: Vec<_> =
                self.words[start..].iter().take_while(|w| w.0.starts_with(last)).collect();
            found.sort_by(|a, b| b.1.cmp(&a.1));
            for (w, _) in found {
                if out.len() >= MAX {
                    break;
                }
                let s = format!("{head}{w}");
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        out
    }
}
