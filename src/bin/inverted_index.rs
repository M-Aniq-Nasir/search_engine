use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

// Forward index line (input):
//   doc_id \t doc_byte_offset \t url_word_ids \t title_word_ids \t body_word_ids
//
// docs/barrels/barrel_XX.tsv      : word_id \t doc_freq \t doc:url_tf:title_tf:body_tf ...
// docs/barrels/barrel_XX.offsets  : word_id \t byte_offset \t byte_len
// docs/doc_lengths.tsv            : doc_byte_offset \t doc_id \t url_len \t title_len \t body_len
// docs/corpus_stats.tsv           : num_docs and average field lengths (for BM25)
//
// Assumption: forward_index.tsv is in ascending doc_byte_offset order (the indexer
// appends in docstemp.tsv order), so postings come out sorted without extra work.

const NUM_BARRELS: usize = 40;
// Lower this (e.g. 10 => 4 passes) to cut peak RAM roughly 4x at the cost of re-reading
// the forward index once per pass.
const BARRELS_PER_PASS: usize = 40;

const FORWARD_INDEX: &str = "docs/forward_index.tsv";
const BARRELS_DIR: &str = "docs/barrels";
const DOC_LENGTHS: &str = "docs/doc_lengths.tsv";
const CORPUS_STATS: &str = "docs/corpus_stats.tsv";
const IO_BUF: usize = 1 << 20;

/// 16 bytes instead of 24: url/title term frequencies saturate at 65535.
#[derive(Clone, Copy)]
struct Posting {
    doc: u64, // byte offset of the document in docstemp.tsv
    body_tf: u32,
    url_tf: u16,
    title_tf: u16,
}

fn clamp16(x: u32) -> u16 {
    x.min(u16::MAX as u32) as u16
}

/// A finished temp file waiting to be renamed to its final name.
struct PendingFile {
    tmp: PathBuf,
    dst: PathBuf,
}

struct BarrelWriter {
    index_tmp: PathBuf,
    index_dst: PathBuf,
    offsets_tmp: PathBuf,
    offsets_dst: PathBuf,
    index_writer: BufWriter<File>,
    offsets_writer: BufWriter<File>,
    line: Vec<u8>, // reused line buffer: one write per term, exact byte length for free
    byte_offset: u64,
}

impl BarrelWriter {
    fn create(dir: &Path, barrel_id: usize) -> io::Result<Self> {
        let stem = format!("barrel_{barrel_id:02}");
        let index_dst = dir.join(format!("{stem}.tsv"));
        let offsets_dst = dir.join(format!("{stem}.offsets"));
        let index_tmp = dir.join(format!("{stem}.tsv.tmp"));
        let offsets_tmp = dir.join(format!("{stem}.offsets.tmp"));
        Ok(Self {
            index_writer: BufWriter::with_capacity(IO_BUF, File::create(&index_tmp)?),
            offsets_writer: BufWriter::with_capacity(IO_BUF / 4, File::create(&offsets_tmp)?),
            index_tmp,
            index_dst,
            offsets_tmp,
            offsets_dst,
            line: Vec::with_capacity(64 * 1024),
            byte_offset: 0,
        })
    }

    fn write_term(&mut self, word_id: u32, postings: &mut [Posting]) -> io::Result<()> {
        // Already sorted in practice; pdqsort is ~linear on sorted input.
        postings.sort_unstable_by_key(|p| p.doc);

        self.line.clear();
        write!(self.line, "{}\t{}\t", word_id, postings.len())?;
        for (i, p) in postings.iter().enumerate() {
            if i > 0 {
                self.line.push(b' ');
            }
            write!(self.line, "{}:{}:{}:{}", p.doc, p.url_tf, p.title_tf, p.body_tf)?;
        }
        self.line.push(b'\n');

        self.index_writer.write_all(&self.line)?;
        let len = self.line.len() as u64;
        writeln!(self.offsets_writer, "{}\t{}\t{}", word_id, self.byte_offset, len)?;
        self.byte_offset += len;
        Ok(())
    }

    /// Flush + fsync, release the file handles, and hand back the pending renames.
    fn finish(mut self) -> io::Result<[PendingFile; 2]> {
        self.index_writer.flush()?;
        self.index_writer.get_ref().sync_all()?;
        self.offsets_writer.flush()?;
        self.offsets_writer.get_ref().sync_all()?;
        Ok([
            PendingFile { tmp: self.index_tmp, dst: self.index_dst },
            PendingFile { tmp: self.offsets_tmp, dst: self.offsets_dst },
        ])
    }
}

/// Deterministic 64-bit FNV-1a so routing is identical across runs and processes.
/// (Unchanged, so existing query-side code keeps working.)
fn hash_word_id(word_id: u32) -> u64 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let mut hash = FNV_OFFSET_BASIS;
    for byte in word_id.to_le_bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn barrel_for_word(word_id: u32) -> usize {
    (hash_word_id(word_id) % (NUM_BARRELS as u64)) as usize
}

/// Pushes `(word_id << 2) | field` for every token and returns the field's token count.
fn collect_field(text: &str, field: u64, toks: &mut Vec<u64>) -> u32 {
    let mut total: u32 = 0;
    for tok in text.split_ascii_whitespace() {
        if let Ok(word_id) = tok.parse::<u32>() {
            toks.push(((word_id as u64) << 2) | field);
            total = total.saturating_add(1);
        }
    }
    total
}

#[derive(Default)]
struct Stats {
    docs: u64,
    skipped: u64,
    url_len: u64,
    title_len: u64,
    body_len: u64,
}

/// One scan of the forward index, building postings only for barrels `lo..hi`.
/// Returns (stats, unique terms written).
fn run_pass(
    lo: usize,
    hi: usize,
    write_lengths: bool,
    barrels_dir: &Path,
    pending: &mut Vec<PendingFile>,
) -> io::Result<(Stats, usize)> {
    let mut reader = BufReader::with_capacity(IO_BUF, File::open(FORWARD_INDEX)?);

    let lengths_tmp = PathBuf::from(format!("{DOC_LENGTHS}.tmp"));
    let mut lengths = if write_lengths {
        Some(BufWriter::with_capacity(IO_BUF, File::create(&lengths_tmp)?))
    } else {
        None
    };

    // Indexed directly by word_id: no hashing or tree walking on insert.
    let mut postings: Vec<Vec<Posting>> = Vec::new();
    let mut toks: Vec<u64> = Vec::new();
    let mut stats = Stats::default();
    let mut line = String::new();

    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.trim_end_matches(&['\r', '\n'][..]);

        let mut f = text.split('\t');
        let (Some(doc_id), Some(off), Some(url), Some(title), Some(body), None) =
            (f.next(), f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            stats.skipped += 1;
            continue;
        };
        let Ok(doc) = off.trim().parse::<u64>() else {
            stats.skipped += 1;
            continue;
        };

        toks.clear();
        let url_len = collect_field(url, 0, &mut toks);
        let title_len = collect_field(title, 1, &mut toks);
        let body_len = collect_field(body, 2, &mut toks);

        if let Some(w) = lengths.as_mut() {
            writeln!(w, "{}\t{}\t{}\t{}\t{}", doc, doc_id, url_len, title_len, body_len)?;
        }
        stats.docs += 1;
        stats.url_len += url_len as u64;
        stats.title_len += title_len as u64;
        stats.body_len += body_len as u64;

        // Sorting the doc's tokens groups equal words together: a cache-friendly
        // replacement for a per-document HashMap.
        toks.sort_unstable();
        let mut i = 0;
        while i < toks.len() {
            let word = (toks[i] >> 2) as u32;
            let mut tf = [0u32; 3];
            while i < toks.len() && (toks[i] >> 2) as u32 == word {
                let slot = (toks[i] & 3) as usize;
                tf[slot] = tf[slot].saturating_add(1);
                i += 1;
            }

            let b = barrel_for_word(word);
            if b < lo || b >= hi {
                continue; // handled in another pass
            }

            let idx = word as usize;
            if idx >= postings.len() {
                postings.resize_with(idx + 1, Vec::new);
            }
            let list = &mut postings[idx];
            // Only the last posting can belong to the same doc (input is doc-ordered),
            // so this is O(1) instead of scanning the whole list for every word.
            match list.last_mut() {
                Some(last) if last.doc == doc => {
                    last.url_tf = last.url_tf.saturating_add(clamp16(tf[0]));
                    last.title_tf = last.title_tf.saturating_add(clamp16(tf[1]));
                    last.body_tf = last.body_tf.saturating_add(tf[2]);
                }
                _ => list.push(Posting {
                    doc,
                    url_tf: clamp16(tf[0]),
                    title_tf: clamp16(tf[1]),
                    body_tf: tf[2],
                }),
            }
        }
    }

    if let Some(mut w) = lengths {
        w.flush()?;
        w.get_ref().sync_all()?;
        pending.push(PendingFile { tmp: lengths_tmp, dst: PathBuf::from(DOC_LENGTHS) });
    }

    // Bucket non-empty words by barrel. Ascending iteration => ids already sorted.
    let mut ids_by_barrel: Vec<Vec<u32>> = vec![Vec::new(); hi - lo];
    for (id, list) in postings.iter().enumerate() {
        if !list.is_empty() {
            ids_by_barrel[barrel_for_word(id as u32) - lo].push(id as u32);
        }
    }

    let mut unique_terms = 0usize;
    for (k, ids) in ids_by_barrel.iter().enumerate() {
        let mut writer = BarrelWriter::create(barrels_dir, lo + k)?;
        for &id in ids {
            // `take` frees each posting list right after it is written.
            let mut list = std::mem::take(&mut postings[id as usize]);
            writer.write_term(id, &mut list)?;
            unique_terms += 1;
        }
        pending.extend(writer.finish()?);
    }

    Ok((stats, unique_terms))
}

fn main() -> io::Result<()> {
    if !Path::new(FORWARD_INDEX).exists() {
        eprintln!("Forward index not found at {FORWARD_INDEX}. Run the forward index builder first.");
        return Ok(());
    }

    let barrels_dir = Path::new(BARRELS_DIR);
    fs::create_dir_all(barrels_dir)?;

    let mut pending: Vec<PendingFile> = Vec::new();
    let mut corpus = Stats::default();
    let mut unique_terms = 0usize;

    let mut lo = 0;
    while lo < NUM_BARRELS {
        let hi = (lo + BARRELS_PER_PASS).min(NUM_BARRELS);
        let (stats, unique) = run_pass(lo, hi, lo == 0, barrels_dir, &mut pending)?;
        if lo == 0 {
            corpus = stats; // doc counts/lengths are identical in every pass
        }
        unique_terms += unique;
        lo = hi;
    }

    // Corpus-level statistics so rankers don't have to rescan doc_lengths.tsv.
    let stats_tmp = PathBuf::from(format!("{CORPUS_STATS}.tmp"));
    {
        let mut w = File::create(&stats_tmp)?;
        let n = corpus.docs.max(1) as f64;
        writeln!(w, "num_docs\t{}", corpus.docs)?;
        writeln!(w, "avg_url_len\t{:.4}", corpus.url_len as f64 / n)?;
        writeln!(w, "avg_title_len\t{:.4}", corpus.title_len as f64 / n)?;
        writeln!(w, "avg_body_len\t{:.4}", corpus.body_len as f64 / n)?;
        w.sync_all()?;
    }
    pending.push(PendingFile { tmp: stats_tmp, dst: PathBuf::from(CORPUS_STATS) });

    // Everything is durable; publish all files back-to-back to keep the
    // inconsistent window as small as possible. (fs::rename replaces existing files
    // on both Unix and Windows, so no unlink/retry fallback is needed.)
    for p in &pending {
        fs::rename(&p.tmp, &p.dst)?;
    }
    if let Ok(dir) = File::open(barrels_dir) {
        let _ = dir.sync_all(); // best effort; not supported on every platform
    }

    println!(
        "Built {} barrels in '{}': {} docs, {} unique terms, {} malformed lines skipped.",
        NUM_BARRELS, BARRELS_DIR, corpus.docs, unique_terms, corpus.skipped
    );
    Ok(())
}
