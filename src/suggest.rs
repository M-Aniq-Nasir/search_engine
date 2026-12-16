use crate::{lexicon_manager::LexiconManager, tokenizer::Tokenizer};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Mutex, RwLock};

const QUERY_LOG: &str = "docs/query_log.tsv";
pub const AUTOCOMPLETE_TERMS_PATH: &str = "docs/autocomplete_terms.tsv";
const MAX: usize = 5;
/// Raise before going public, so one person's search is not shown to others.
const MIN_QUERY_COUNT: u32 = 1;
const CACHE_VERSION: &str = "autocomplete_terms\t1";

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

struct WordCache {
    processed_offset: u64,
    frequencies: HashMap<String, u32>,
}

fn invalid_cache() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid autocomplete terms cache",
    )
}

fn read_word_cache(path: &str) -> io::Result<Option<WordCache>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.ok_or_else(invalid_cache)?;
    let mut fields = header.split('\t');
    if fields.next() != Some("autocomplete_terms") || fields.next() != Some("1") {
        return Err(invalid_cache());
    }
    let processed_offset = fields
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(invalid_cache)?;
    if fields.next().is_some() {
        return Err(invalid_cache());
    }

    let mut frequencies = HashMap::new();
    for line in lines {
        let line = line?;
        let (word, count) = line.split_once('\t').ok_or_else(invalid_cache)?;
        let count = count.parse::<u32>().map_err(|_| invalid_cache())?;
        if word.is_empty() || count == 0 || frequencies.insert(word.to_string(), count).is_some() {
            return Err(invalid_cache());
        }
    }
    Ok(Some(WordCache {
        processed_offset,
        frequencies,
    }))
}

fn document_words(line: &str) -> HashSet<String> {
    let mut seen = HashSet::new();
    for field in line.split('\t').skip(2) {
        for word in field.split(|c: char| !c.is_alphanumeric()) {
            if (2..=30).contains(&word.len()) {
                seen.insert(word.to_lowercase());
            }
        }
    }
    seen
}

fn save_word_cache(
    path: &str,
    processed_offset: u64,
    frequencies: &HashMap<String, u32>,
) -> io::Result<()> {
    let tmp = format!("{path}.tmp");
    let backup = format!("{path}.bak");
    let mut words: Vec<_> = frequencies.iter().collect();
    words.sort_unstable_by(|a, b| a.0.cmp(b.0));

    let file = File::create(&tmp)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "{CACHE_VERSION}\t{processed_offset}")?;
    for (word, count) in words {
        writeln!(writer, "{word}\t{count}")?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);

    if Path::new(&backup).exists() {
        fs::remove_file(&backup)?;
    }
    let had_cache = Path::new(path).exists();
    if had_cache {
        fs::rename(path, &backup)?;
    }
    if let Err(error) = fs::rename(&tmp, path) {
        if had_cache {
            fs::rename(&backup, path)?;
        }
        return Err(error);
    }
    if had_cache {
        fs::remove_file(backup)?;
    }
    Ok(())
}

/// Updates the autocomplete vocabulary through the committed document-file offset.
pub fn update_autocomplete_cache(
    docs_path: &str,
    cache_path: &str,
) -> io::Result<()> {
    let docs_file = File::open(docs_path)?;
    let processed_offset = docs_file.metadata()?.len();
    let loaded = match read_word_cache(cache_path) {
        Ok(Some(cache)) if cache.processed_offset <= processed_offset => Some(cache),
        Ok(Some(_)) | Ok(None) => None,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            eprintln!("Rebuilding invalid autocomplete cache: {e}");
            None
        }
        Err(e) => return Err(e),
    };
    let start = loaded.as_ref().map_or(0, |cache| cache.processed_offset);
    if start == processed_offset && loaded.is_some() {
        return Ok(());
    }
    let mut frequencies = loaded.map_or_else(HashMap::new, |cache| cache.frequencies);
    let mut reader = BufReader::new(docs_file);
    reader.seek(SeekFrom::Start(start))?;
    let mut remaining = processed_offset - start;
    let mut line = Vec::new();
    while remaining > 0 {
        line.clear();
        let bytes = reader.read_until(b'\n', &mut line)?;
        if bytes == 0 || bytes as u64 > remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "autocomplete cache offset is not at a document boundary",
            ));
        }
        remaining -= bytes as u64;
        let text = String::from_utf8_lossy(&line);
        for word in document_words(&text) {
            let count = frequencies.entry(word).or_insert(0);
            *count = count.checked_add(1).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "autocomplete document frequency overflow",
                )
            })?;
        }
    }
    save_word_cache(cache_path, processed_offset, &frequencies)
}

impl Suggester {
    pub fn build(
        autocomplete_terms: &str,
        lex: &LexiconManager,
        tok: &Tokenizer,
    ) -> io::Result<Self> {
        let cache = read_word_cache(autocomplete_terms)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{autocomplete_terms} is missing; run forward_index first"),
            )
        })?;
        let mut words: Vec<(String, u32)> = cache
            .frequencies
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(suffix: &str) -> String {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "search_engine_autocomplete_{}_{}_{suffix}",
                std::process::id(),
                stamp
            ))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn cache_counts_each_title_or_body_word_once_per_document_and_catches_up() {
        let docs_path = temp_path("docs.tsv");
        let cache_path = temp_path("terms.tsv");
        let first = "d1\thttp://example.com\tMachine machine-learning\tLearning machine\n";
        fs::write(&docs_path, first).unwrap();
        update_autocomplete_cache(&docs_path, &cache_path).unwrap();

        let second = "d2\thttp://machine.example\tLEARNING tools\tTools tools\n";
        OpenOptions::new()
            .append(true)
            .open(&docs_path)
            .unwrap()
            .write_all(second.as_bytes())
            .unwrap();
        update_autocomplete_cache(&docs_path, &cache_path).unwrap();

        let cache = read_word_cache(&cache_path).unwrap().unwrap();
        assert_eq!(cache.processed_offset, (first.len() + second.len()) as u64);
        assert_eq!(cache.frequencies.get("machine"), Some(&1));
        assert_eq!(cache.frequencies.get("learning"), Some(&2));
        assert_eq!(cache.frequencies.get("tools"), Some(&1));

        fs::remove_file(docs_path).unwrap();
        fs::remove_file(cache_path).unwrap();
    }

    #[test]
    fn document_word_extraction_keeps_the_existing_title_body_rules() {
        let words = document_words("d1\turl\tCafé cafe cafe\twell-being 123 abc123\n");
        let expected: HashSet<_> = ["café", "cafe", "well", "being", "123", "abc123"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(words, expected);
    }
}
