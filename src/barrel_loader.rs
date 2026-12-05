use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const NUM_BARRELS: usize = 40;
pub const DEFAULT_BARRELS_DIR: &str = "docs/barrels";

/// Single posting entry parsed from `doc:url_tf:title_tf:body_tf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Posting {
    pub doc: u64,
    pub url_tf: u32,
    pub title_tf: u32,
    pub body_tf: u32,
}

/// Posting list returned for a queried `word_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermPostings {
    pub word_id: u32,
    pub doc_freq: u32,
    pub postings: Vec<Posting>,
}

/// Offset metadata for one term inside a single barrel file.
#[derive(Debug, Clone, Copy)]
struct OffsetEntry {
    word_id: u32,
    byte_offset: u64,
    byte_len: u64,
}

/// Holds lazy or cached offset tables for all 40 barrels.
pub struct BarrelLoader {
    barrels_dir: PathBuf,
    /// `cached_offsets[barrel_id]` is `Some(sorted_entries)` once loaded.
    cached_offsets: Vec<Option<Vec<OffsetEntry>>>,
}

impl BarrelLoader {
    /// Creates a new loader pointing at `barrels_dir` (e.g. `docs/barrels`).
    pub fn new<P: AsRef<Path>>(barrels_dir: P) -> Self {
        Self {
            barrels_dir: barrels_dir.as_ref().to_path_buf(),
            cached_offsets: vec![None; NUM_BARRELS],
        }
    }

    /// Preloads all 40 offset files into memory for fastest repeated queries.
    pub fn preload_all_offsets(&mut self) -> io::Result<()> {
        for barrel_id in 0..NUM_BARRELS {
            let _ = self.ensure_offsets_loaded(barrel_id)?;
        }
        Ok(())
    }

    /// Looks up a single `word_id` in its assigned barrel using offset seek + single-line read.
    /// Returns `Ok(None)` if the word is not present in the index.
    pub fn get_postings(&mut self, word_id: u32) -> io::Result<Option<TermPostings>> {
        let barrel_id = barrel_for_word(word_id);
        let offsets = self.ensure_offsets_loaded(barrel_id)?;

        // Offset files are written in sorted `word_id` order, so binary search is O(log N).
        let entry = match offsets.binary_search_by_key(&word_id, |e| e.word_id) {
            Ok(idx) => offsets[idx],
            Err(_) => return Ok(None),
        };

        let index_path = self.barrel_tsv_path(barrel_id);
        let mut file = File::open(&index_path)?;
        file.seek(SeekFrom::Start(entry.byte_offset))?;

        // Read the exact byte span recorded for this term's line.
        let mut buf = vec![0u8; entry.byte_len as usize];
        file.read_exact(&mut buf)?;

        let line = std::str::from_utf8(&buf)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            .trim_end_matches(&['\r', '\n'][..]);

        let parsed = parse_term_line(line)?;
        Ok(Some(parsed))
    }

    /// Loads and caches `barrel_XX.offsets` on demand if not already loaded.
    fn ensure_offsets_loaded(&mut self, barrel_id: usize) -> io::Result<&[OffsetEntry]> {
        if self.cached_offsets[barrel_id].is_none() {
            let entries = load_offset_file(&self.barrel_offsets_path(barrel_id))?;
            self.cached_offsets[barrel_id] = Some(entries);
        }
        Ok(self.cached_offsets[barrel_id].as_deref().unwrap())
    }

    fn barrel_tsv_path(&self, barrel_id: usize) -> PathBuf {
        self.barrels_dir.join(format!("barrel_{:02}.tsv", barrel_id))
    }

    fn barrel_offsets_path(&self, barrel_id: usize) -> PathBuf {
        self.barrels_dir
            .join(format!("barrel_{:02}.offsets", barrel_id))
    }
    
}

/// Deterministic 64-bit FNV-1a hash — must stay identical to the barrel builder.
pub fn hash_word_id(word_id: u32) -> u64 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;

    let mut hash = FNV_OFFSET_BASIS;
    for byte in word_id.to_le_bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Maps a `word_id` to barrel index `0..40`.
pub fn barrel_for_word(word_id: u32) -> usize {
    (hash_word_id(word_id) % (NUM_BARRELS as u64)) as usize
}

/// Reads a `barrel_XX.offsets` file (`word_id \t byte_offset \t byte_len`).
fn load_offset_file(path: &Path) -> io::Result<Vec<OffsetEntry>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();

    for line_res in reader.lines() {
        let line = line_res?;
        if line.trim().is_empty() {
            continue;
        }
        let mut cols = line.split('\t');
        let word_id: u32 = match cols.next().and_then(|s| s.trim().parse().ok()) {
            Some(v) => v,
            None => continue,
        };
        let byte_offset: u64 = match cols.next().and_then(|s| s.trim().parse().ok()) {
            Some(v) => v,
            None => continue,
        };
        let byte_len: u64 = match cols.next().and_then(|s| s.trim().parse().ok()) {
            Some(v) => v,
            None => continue,
        };

        entries.push(OffsetEntry {
            word_id,
            byte_offset,
            byte_len,
        });
    }

    // Sort defensively in case an offset file was ever manually edited or appended.
    entries.sort_unstable_by_key(|e| e.word_id);
    Ok(entries)
}

/// Parses one line of `barrel_XX.tsv`:
/// `word_id \t doc_freq \t doc:url_tf:title_tf:body_tf ...`
fn parse_term_line(line: &str) -> io::Result<TermPostings> {
    let mut parts = line.splitn(3, '\t');

    let word_id: u32 = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing word_id"))?
        .trim()
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let doc_freq: u32 = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing doc_freq"))?
        .trim()
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let postings_str = parts.next().unwrap_or("");
    let mut postings = Vec::new();

    for tok in postings_str.split_whitespace() {
        let mut fields = tok.split(':');
        let doc: u64 = match fields.next().and_then(|s| s.parse().ok()) {
            Some(v) => v,
            None => continue,
        };
        let url_tf: u32 = match fields.next().and_then(|s| s.parse().ok()) {
            Some(v) => v,
            None => continue,
        };
        let title_tf: u32 = match fields.next().and_then(|s| s.parse().ok()) {
            Some(v) => v,
            None => continue,
        };
        let body_tf: u32 = match fields.next().and_then(|s| s.parse().ok()) {
            Some(v) => v,
            None => continue,
        };

        postings.push(Posting {
            doc,
            url_tf,
            title_tf,
            body_tf,
        });
    }

    Ok(TermPostings {
        word_id,
        doc_freq,
        postings,
    })
}