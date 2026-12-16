use crate::lexicon_manager::LexiconManager;
use crate::semantic::SemanticSearch;
use crate::tokenizer::Tokenizer;
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};
use std::fs::File;
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

// ---------------------------------------------------------------- configuration
const NUM_BARRELS: usize = 40;
const BARRELS_DIR: &str = "docs/barrels";
const DOC_LENGTHS: &str = "docs/doc_lengths.tsv";
const CORPUS_STATS: &str = "docs/corpus_stats.tsv";
pub const LEXICON_PATH: &str = "docs/lexicon.tsv";
pub const DOCS_PATH: &str = "docs/docstemp.tsv";

// Field order everywhere is [url, title, body].
// Your original weights (2, 6, 1) are kept as the field weights.
const FIELD_WEIGHT: [f32; 3] = [2.0, 6.0, 1.0];
// Length-normalisation strength per field: 0 = ignore length, 1 = full normalisation.
const FIELD_B: [f32; 3] = [0.5, 0.5, 0.75];
// Term-frequency saturation: bigger = repeated words keep helping for longer.
const K1: f32 = 1.2;

// Words that appear in more than this fraction of all documents are skipped
// (when other query words exist): their idf is ~0 and their lists are the most
// expensive to read and parse.
const MAX_DF_RATIO: f32 = 0.5;

// ---------------------------------------------------------------- hashing
/// Must stay identical to `hash_word_id` in the barrel builder.
fn barrel_for_word(word_id: u32) -> usize {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut h = OFFSET;
    for b in word_id.to_le_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    (h % NUM_BARRELS as u64) as usize
}

/// Cheap hasher for u64 doc offsets (SipHash is needless overhead here).
#[derive(Default)]
struct DocHasher(u64);
impl Hasher for DocHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ b as u64;
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = n.wrapping_mul(0x9E3779B97F4A7C15);
    }
}
type DocMap<V> = HashMap<u64, V, BuildHasherDefault<DocHasher>>;

// ---------------------------------------------------------------- data
#[derive(Clone, Copy)]
struct Posting {
    doc: u64, // byte offset in docstemp.tsv
    url_tf: u32,
    title_tf: u32,
    body_tf: u32,
}

#[derive(Clone, Copy, Default)]
struct Entry {
    offset: u64,
    len: u32, // 0 = word not present
}

#[derive(Clone, Copy)]
pub struct Hit {
    pub score: f32,
    pub doc: u64,
}
impl Ord for Hit {
    fn cmp(&self, o: &Self) -> Ordering {
        // Higher score wins; on ties the earlier document wins (deterministic).
        self.score
            .total_cmp(&o.score)
            .then_with(|| o.doc.cmp(&self.doc))
    }
}
impl PartialOrd for Hit {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl PartialEq for Hit {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Hit {}

struct Term {
    idf: f32,
    postings: Vec<Posting>,
    pos: usize,
}

pub struct Index {
    barrels: Vec<File>,
    entries: Vec<Entry>, // indexed by word_id
    lengths: DocMap<[u32; 3]>,
    pub num_docs: f32,
    avg_len: [f32; 3],
    buf: Vec<u8>,
}

impl Index {
    pub fn load() -> io::Result<Self> {
        let mut barrels = Vec::with_capacity(NUM_BARRELS);
        let mut entries: Vec<Entry> = Vec::new();

        for b in 0..NUM_BARRELS {
            barrels.push(File::open(format!("{BARRELS_DIR}/barrel_{b:02}.tsv"))?);
            let reader = BufReader::new(File::open(format!("{BARRELS_DIR}/barrel_{b:02}.offsets"))?);
            for line in reader.lines() {
                let line = line?;
                let mut f = line.split('\t');
                let (Some(w), Some(o), Some(l)) = (f.next(), f.next(), f.next()) else { continue };
                let (Ok(w), Ok(o), Ok(l)) = (w.parse::<usize>(), o.parse::<u64>(), l.parse::<u32>())
                else {
                    continue;
                };
                if w >= entries.len() {
                    entries.resize(w + 1, Entry::default());
                }
                entries[w] = Entry { offset: o, len: l };
            }
        }

        // doc_lengths.tsv: doc_offset \t doc_id \t url_len \t title_len \t body_len
        let mut lengths: DocMap<[u32; 3]> = DocMap::default();
        for line in BufReader::new(File::open(DOC_LENGTHS)?).lines() {
            let line = line?;
            let mut f = line.split('\t');
            let (Some(d), Some(_), Some(u), Some(t), Some(b)) =
                (f.next(), f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            if let (Ok(d), Ok(u), Ok(t), Ok(b)) =
                (d.parse::<u64>(), u.parse::<u32>(), t.parse::<u32>(), b.parse::<u32>())
            {
                lengths.insert(d, [u, t, b]);
            }
        }

        // corpus_stats.tsv: key \t value
        let mut num_docs = lengths.len() as f32;
        let mut avg_len = [1.0f32; 3];
        for line in BufReader::new(File::open(CORPUS_STATS)?).lines() {
            let line = line?;
            let mut f = line.split('\t');
            if let (Some(k), Some(v)) = (f.next(), f.next()) {
                if let Ok(v) = v.parse::<f32>() {
                    match k {
                        "num_docs" => num_docs = v,
                        "avg_url_len" => avg_len[0] = v.max(1.0),
                        "avg_title_len" => avg_len[1] = v.max(1.0),
                        "avg_body_len" => avg_len[2] = v.max(1.0),
                        _ => {}
                    }
                }
            }
        }

        Ok(Self { barrels, entries, lengths, num_docs, avg_len, buf: Vec::new() })
    }

    fn entry(&self, word: u32) -> Option<(usize, Entry)> {
        let e = *self.entries.get(word as usize)?;
        (e.len > 0).then(|| (barrel_for_word(word), e))
    }

    fn read_at(&mut self, barrel: usize, offset: u64, len: usize) -> io::Result<()> {
        self.buf.resize(len, 0);
        let f = &mut self.barrels[barrel];
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(&mut self.buf)
    }

    /// Reads only the first bytes of the term's line (`word_id \t doc_freq \t ...`).
    fn doc_freq(&mut self, word: u32) -> io::Result<u32> {
        let Some((b, e)) = self.entry(word) else { return Ok(0) };
        self.read_at(b, e.offset, (e.len as usize).min(32))?;
        let head = String::from_utf8_lossy(&self.buf);
        Ok(head.split('\t').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0))
    }

    /// Reads and parses one term's whole posting list (sorted by doc).
    fn postings(&mut self, word: u32) -> io::Result<Vec<Posting>> {
        let Some((b, e)) = self.entry(word) else { return Ok(Vec::new()) };
        self.read_at(b, e.offset, e.len as usize)?;
        let Ok(line) = std::str::from_utf8(&self.buf) else { return Ok(Vec::new()) };
        let mut parts = line.trim_end().splitn(3, '\t');
        let _word = parts.next();
        let df: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let body = parts.next().unwrap_or("");
        let mut out = Vec::with_capacity(df);
        for entry in body.split_ascii_whitespace() {
            let mut f = entry.split(':');
            // Fields are evaluated in written order, which matches the file order.
            let p = (|| -> Option<Posting> {
                Some(Posting {
                    doc: f.next()?.parse().ok()?,
                    url_tf: f.next()?.parse().ok()?,
                    title_tf: f.next()?.parse().ok()?,
                    body_tf: f.next()?.parse().ok()?,
                })
            })();
            if let Some(p) = p {
                out.push(p);
            }
        }
        Ok(out)
    }

    /// BM25F-style score of one term in one document.
    ///
    /// Each field's tf is divided by a length factor (long field => smaller tf),
    /// the three fields are combined with your weights (2 url, 6 title, 1 body),
    /// and the combined tf is saturated so repetition has diminishing returns.
    fn term_score(&self, idf: f32, p: &Posting, lens: Option<&[u32; 3]>) -> f32 {
        let tf = [p.url_tf as f32, p.title_tf as f32, p.body_tf as f32];
        let mut weighted = 0.0f32;
        for f in 0..3 {
            let norm = match lens {
                Some(l) => 1.0 - FIELD_B[f] + FIELD_B[f] * (l[f] as f32 / self.avg_len[f]),
                None => 1.0,
            };
            weighted += FIELD_WEIGHT[f] * tf[f] / norm;
        }
        idf * weighted / (K1 + weighted)
    }
}

// ---------------------------------------------------------------- search
/// Document-at-a-time traversal with a size-k min-heap.
/// `require_all` = AND (leapfrog intersection with binary-search skipping); false = OR.
fn top_k(idx: &Index, terms: &mut [Term], require_all: bool, k: usize) -> Vec<Hit> {
    let mut heap: BinaryHeap<Reverse<Hit>> = BinaryHeap::with_capacity(k + 1);
    if terms.is_empty() || k == 0 {
        return Vec::new();
    }
    for t in terms.iter_mut() {
        t.pos = 0;
    }

    loop {
        let mut target = if require_all { 0 } else { u64::MAX };
        let mut live = 0;
        for t in terms.iter() {
            if let Some(p) = t.postings.get(t.pos) {
                live += 1;
                target = if require_all { target.max(p.doc) } else { target.min(p.doc) };
            }
        }
        if live == 0 || (require_all && live < terms.len()) {
            break;
        }

        if require_all {
            // Skip every list forward to `target` in O(log n) instead of one by one.
            let mut aligned = true;
            for t in terms.iter_mut() {
                t.pos += t.postings[t.pos..].partition_point(|p| p.doc < target);
                if t.postings.get(t.pos).map_or(true, |p| p.doc != target) {
                    aligned = false;
                }
            }
            if !aligned {
                continue;
            }
        }

        let lens = idx.lengths.get(&target);
        let mut score = 0.0f32;
        for t in terms.iter_mut() {
            if let Some(p) = t.postings.get(t.pos) {
                if p.doc == target {
                    score += idx.term_score(t.idf, p, lens);
                    t.pos += 1;
                }
            }
        }

        let hit = Hit { score, doc: target };
        if heap.len() < k {
            heap.push(Reverse(hit));
        } else if heap.peek().map_or(true, |m| hit > m.0) {
            heap.pop();
            heap.push(Reverse(hit));
        }
    }

    heap.into_sorted_vec().into_iter().map(|r| r.0).collect()
}

/// Assumption: `LexiconManager` can look a word up without inserting it.
/// Change this one function if your method has a different name.
fn lookup_word(lex: &LexiconManager, word: &str) -> Option<u32> {
    lex.get_word_id(word)
}

pub fn run_query(
    idx: &mut Index,
    lex: &LexiconManager,
    tokenizer: &Tokenizer,
    query: &str,
    k: usize,
) -> io::Result<Vec<Hit>> {
    let mut ids: Vec<u32> = tokenizer
        .tokenize(query)
        .iter()
        .filter_map(|w| lookup_word(lex, w))
        .collect();
    ids.sort_unstable();
    ids.dedup();

    // Cheap header read gives doc_freq before we commit to parsing a whole list.
    let mut words: Vec<(u32, u32)> = Vec::new();
    for id in ids {
        let df = idx.doc_freq(id)?;
        if df > 0 {
            words.push((id, df));
        }
    }
    if words.len() > 1 {
        let keep: Vec<(u32, u32)> = words
            .iter()
            .copied()
            .filter(|&(_, df)| df as f32 <= MAX_DF_RATIO * idx.num_docs)
            .collect();
        if !keep.is_empty() {
            words = keep;
        }
    }

    let n = idx.num_docs;
    let mut terms = Vec::with_capacity(words.len());
    for (id, df) in words {
        let df = df as f32;
        let idf = (1.0 + (n - df + 0.5).max(0.0) / (df + 0.5)).ln();
        terms.push(Term { idf, postings: idx.postings(id)?, pos: 0 });
    }

    let mut hits = top_k(idx, &mut terms, true, k);
    if hits.is_empty() && terms.len() > 1 {
        hits = top_k(idx, &mut terms, false, k); // nothing has every word: fall back to OR
    }
    Ok(hits)
}

// ---------------------------------------------------------------- display
pub fn fetch_doc(reader: &mut BufReader<File>, offset: u64, line: &mut String) -> Option<[String; 4]> {
    reader.seek(SeekFrom::Start(offset)).ok()?;
    line.clear();
    reader.read_line(line).ok()?;
    let mut f = line.trim_end_matches(&['\r', '\n'][..]).split('\t');
    let (id, url, title, body) = (f.next()?, f.next()?, f.next()?, f.next()?);
    
    Some([id.to_string(), url.to_string(), title.to_string(), body.to_string()])
}

// ---------------------------------------------------------------- semantic search
/// How many similar words to add per query word.
const SEM_NEIGHBORS: usize = 5;
/// Ignore neighbours below this cosine similarity (0..1) so weak matches don't add noise.
const SEM_MIN_SIM: f32 = 0.6;
/// Similar words count for less than the words the user actually typed.
const SEM_WEIGHT: f32 = 0.5;

/// Like `run_query`, but first adds words with a similar meaning (query expansion).
/// Returns the hits plus the extra words that were added, so the UI can show them.
pub fn run_query_semantic(
    idx: &mut Index,
    lex: &LexiconManager,
    tokenizer: &Tokenizer,
    sem: &SemanticSearch,
    query: &str,
    k: usize,
) -> io::Result<(Vec<Hit>, Vec<String>)> {
    let words = tokenizer.tokenize(query);

    // 1. The words the user typed (full weight).
    let mut ids: Vec<u32> = words.iter().filter_map(|w| lookup_word(lex, w)).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut candidates: Vec<(u32, f32)> = ids.iter().map(|&id| (id, 1.0)).collect();

    // 2. Similar words from the embeddings (reduced weight, only words we have indexed).
    let mut added: Vec<String> = Vec::new();
    for w in &words {
        for (syn, sim) in sem.similar(w, SEM_NEIGHBORS, SEM_MIN_SIM, |c| lookup_word(lex, c).is_some()) {
            if let Some(id) = lookup_word(lex, &syn) {
                if !candidates.iter().any(|&(c, _)| c == id) {
                    candidates.push((id, sim * SEM_WEIGHT));
                    added.push(syn);
                }
            }
        }
    }

    // 3. Skip words that don't exist in the index, and very common ones (as run_query does).
    let n = idx.num_docs;
    let mut with_df: Vec<(u32, f32, u32)> = Vec::new();
    for (id, weight) in candidates {
        let df = idx.doc_freq(id)?;
        if df > 0 {
            with_df.push((id, weight, df));
        }
    }
    if with_df.len() > 1 {
        let keep: Vec<(u32, f32, u32)> = with_df
            .iter()
            .copied()
            .filter(|&(_, _, df)| df as f32 <= MAX_DF_RATIO * n)
            .collect();
        if !keep.is_empty() {
            with_df = keep;
        }
    }

    // 4. One term per word; a similar word's idf is scaled down by its weight.
    let mut terms = Vec::with_capacity(with_df.len());
    for (id, weight, df) in with_df {
        let df = df as f32;
        let idf = (1.0 + (n - df + 0.5).max(0.0) / (df + 0.5)).ln() * weight;
        terms.push(Term { idf, postings: idx.postings(id)?, pos: 0 });
    }

    // OR search: a document matching any word is a candidate, and matching more
    // (or the exact words) scores higher, so exact matches still rank first.
    let hits = top_k(idx, &mut terms, false, k);
    Ok((hits, added))
}
