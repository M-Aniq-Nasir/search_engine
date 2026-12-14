use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

// Forward index line (input):
//   doc_id \t doc_byte_offset \t url_word_ids \t title_word_ids \t body_word_ids
//
// docs/barrels/barrel_XX.tsv      : word_id \t doc_freq \t doc:url_tf:title_tf:body_tf ...
// docs/barrels/barrel_XX.offsets  : word_id \t byte_offset \t byte_len
// docs/doc_lengths.tsv            : doc_byte_offset \t doc_id \t url_len \t title_len \t body_len
// docs/corpus_stats.tsv           : num_docs and average field lengths (for BM25)
// docs/inverted_index.checkpoint  : how much of the forward index is already in the barrels
//
// Incremental: only forward index rows added since the last run are parsed. New documents
// always have larger offsets than old ones, so their postings go at the end of each list.
// The checkpoint is written last. If a run is interrupted, the next one first strips any
// postings it had already merged, so nothing is counted twice.
// To force a full rebuild, delete the checkpoint.

const NUM_BARRELS: usize = 40;
// Lower this (e.g. 10 => 4 passes) to cut peak RAM of a full build at the cost of
// re-reading the forward index once per pass.
const BARRELS_PER_PASS: usize = 40;

const FORWARD_INDEX: &str = "docs/forward_index.tsv";
const FORWARD_CHECKPOINT: &str = "docs/forward_index.checkpoint";
const BARRELS_DIR: &str = "docs/barrels";
const DOC_LENGTHS: &str = "docs/doc_lengths.tsv";
const CORPUS_STATS: &str = "docs/corpus_stats.tsv";
const CHECKPOINT: &str = "docs/inverted_index.checkpoint";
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

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// A finished temp file waiting to be renamed to its final name.
struct PendingFile {
    tmp: PathBuf,
    dst: PathBuf,
}

fn barrel_path(barrel_id: usize, ext: &str) -> PathBuf {
    Path::new(BARRELS_DIR).join(format!("barrel_{barrel_id:02}.{ext}"))
}

struct BarrelWriter {
    barrel_id: usize,
    index_writer: BufWriter<File>,
    offsets_writer: BufWriter<File>,
    line: Vec<u8>, // reused line buffer
    byte_offset: u64,
}

impl BarrelWriter {
    fn create(barrel_id: usize) -> io::Result<Self> {
        Ok(Self {
            barrel_id,
            index_writer: BufWriter::with_capacity(
                IO_BUF,
                File::create(barrel_path(barrel_id, "tsv.tmp"))?,
            ),
            offsets_writer: BufWriter::with_capacity(
                IO_BUF / 4,
                File::create(barrel_path(barrel_id, "offsets.tmp"))?,
            ),
            line: Vec::with_capacity(64 * 1024),
            byte_offset: 0,
        })
    }

    /// Writes one term: the already formatted old postings followed by the new ones.
    fn write_term(
        &mut self,
        word_id: u32,
        old_df: u64,
        old: &str,
        new: &[Posting],
    ) -> io::Result<()> {
        self.line.clear();
        write!(self.line, "{}\t{}\t{}", word_id, old_df + new.len() as u64, old)?;
        for (i, p) in new.iter().enumerate() {
            if i > 0 || !old.is_empty() {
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
        let id = self.barrel_id;
        Ok([
            PendingFile { tmp: barrel_path(id, "tsv.tmp"), dst: barrel_path(id, "tsv") },
            PendingFile { tmp: barrel_path(id, "offsets.tmp"), dst: barrel_path(id, "offsets") },
        ])
    }
}

/// Merges new postings (word ids ascending) into a barrel. With `full`, the old file is ignored.
fn merge_barrel(
    barrel_id: usize,
    ids: &[u32],
    postings: &mut [Vec<Posting>],
    first_new_doc: u64,
    full: bool,
) -> io::Result<[PendingFile; 2]> {
    let mut writer = BarrelWriter::create(barrel_id)?;
    let mut old = if full {
        None
    } else {
        Some(BufReader::with_capacity(IO_BUF, File::open(barrel_path(barrel_id, "tsv"))?))
    };
    let mut line = String::new();
    let mut new_ids = ids.iter().copied().peekable();

    if let Some(reader) = old.as_mut() {
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            let mut parts = line.trim_end().splitn(3, '\t');
            let (Some(word), Some(df), Some(mut list)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(invalid("corrupt barrel line; delete the checkpoint to rebuild"));
            };
            let word: u32 = word.parse().map_err(|_| invalid("bad word id in barrel"))?;
            let mut df: u64 = df.parse().map_err(|_| invalid("bad doc_freq in barrel"))?;

            // Brand-new words that sort before this one.
            while let Some(id) = new_ids.next_if(|&id| id < word) {
                writer.write_term(id, 0, "", &std::mem::take(&mut postings[id as usize]))?;
            }

            // Strip leftovers from an interrupted run (normally zero iterations).
            while !list.is_empty() {
                let (head, last) = list.rsplit_once(' ').unwrap_or(("", list));
                let doc: u64 = last
                    .split(':')
                    .next()
                    .and_then(|d| d.parse().ok())
                    .ok_or_else(|| invalid("bad posting in barrel"))?;
                if doc < first_new_doc {
                    break;
                }
                list = head;
                df -= 1;
            }

            let added = match new_ids.next_if_eq(&word) {
                Some(id) => std::mem::take(&mut postings[id as usize]),
                None => Vec::new(),
            };
            if df > 0 || !added.is_empty() {
                writer.write_term(word, df, list, &added)?;
            }
        }
    }

    for id in new_ids {
        writer.write_term(id, 0, "", &std::mem::take(&mut postings[id as usize]))?;
    }
    writer.finish()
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

/// Totals for everything in the barrels, saved between runs.
#[derive(Default, Clone, Copy)]
struct State {
    forward_len: u64,
    lengths_len: u64,
    docs: u64,
    url_len: u64,
    title_len: u64,
    body_len: u64,
}

/// Returns an empty State (= full build) if there is no usable previous build.
fn load_state() -> io::Result<State> {
    let text = match fs::read_to_string(CHECKPOINT) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
        Err(e) => return Err(e),
    };
    let v: Vec<u64> = text.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    let [forward_len, lengths_len, docs, url_len, title_len, body_len] = v[..] else {
        return Err(invalid("corrupt inverted_index.checkpoint; delete it to rebuild"));
    };
    let files_ok = fs::metadata(DOC_LENGTHS).is_ok_and(|m| m.len() >= lengths_len)
        && (0..NUM_BARRELS).all(|b| barrel_path(b, "tsv").exists());
    Ok(if files_ok {
        State { forward_len, lengths_len, docs, url_len, title_len, body_len }
    } else {
        State::default()
    })
}

/// Atomically replaces `path` with `contents`.
fn write_atomic(path: &str, contents: &str) -> io::Result<()> {
    let tmp = format!("{path}.tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(contents.as_bytes())?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

/// Scans forward index bytes `start..end`, building postings only for barrels `lo..hi`.
/// If `lengths` is given, also appends doc lengths and adds to `state`'s totals.
/// Returns the unique terms touched.
fn run_pass(
    lo: usize,
    hi: usize,
    start: u64,
    end: u64,
    mut lengths: Option<&mut BufWriter<File>>,
    state: &mut State,
    skipped: &mut u64,
    pending: &mut Vec<PendingFile>,
) -> io::Result<usize> {
    let mut file = File::open(FORWARD_INDEX)?;
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::with_capacity(IO_BUF, file.take(end - start));

    // Indexed directly by word_id: no hashing or tree walking on insert.
    let mut postings: Vec<Vec<Posting>> = Vec::new();
    let mut toks: Vec<u64> = Vec::new();
    let mut first_new_doc = u64::MAX;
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
            *skipped += 1;
            continue;
        };
        let Ok(doc) = off.trim().parse::<u64>() else {
            *skipped += 1;
            continue;
        };
        first_new_doc = first_new_doc.min(doc);

        toks.clear();
        let url_len = collect_field(url, 0, &mut toks);
        let title_len = collect_field(title, 1, &mut toks);
        let body_len = collect_field(body, 2, &mut toks);

        if let Some(w) = lengths.as_mut() {
            writeln!(w, "{}\t{}\t{}\t{}\t{}", doc, doc_id, url_len, title_len, body_len)?;
            state.docs += 1;
            state.url_len += url_len as u64;
            state.title_len += title_len as u64;
            state.body_len += body_len as u64;
        }

        // Sorting the doc's tokens groups equal words together.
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
            // Input is in increasing doc order, so lists stay sorted.
            postings[idx].push(Posting {
                doc,
                url_tf: clamp16(tf[0]),
                title_tf: clamp16(tf[1]),
                body_tf: tf[2],
            });
        }
    }

    // Bucket non-empty words by barrel. Ascending iteration => ids already sorted.
    let mut ids_by_barrel: Vec<Vec<u32>> = vec![Vec::new(); hi - lo];
    for (id, list) in postings.iter().enumerate() {
        if !list.is_empty() {
            ids_by_barrel[barrel_for_word(id as u32) - lo].push(id as u32);
        }
    }

    let full = start == 0;
    let mut unique_terms = 0;
    for (k, ids) in ids_by_barrel.iter().enumerate() {
        // Untouched barrels don't need rewriting.
        if !full && ids.is_empty() {
            continue;
        }
        unique_terms += ids.len();
        pending.extend(merge_barrel(lo + k, ids, &mut postings, first_new_doc, full)?);
    }
    Ok(unique_terms)
}

fn main() -> io::Result<()> {
    // Only read rows the forward indexer has committed.
    let end: u64 = fs::read_to_string(FORWARD_CHECKPOINT)?
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("corrupt forward_index.checkpoint"))?;

    let mut state = load_state()?;
    if state.forward_len > end {
        state = State::default(); // forward index was rebuilt
    }
    let start = state.forward_len;
    if start == end && start > 0 {
        println!("Inverted index is already up to date.");
        return Ok(());
    }

    fs::create_dir_all(BARRELS_DIR)?;

    // Drop rows left by an interrupted run, then append.
    let mut lengths_file = OpenOptions::new().write(true).create(true).open(DOC_LENGTHS)?;
    lengths_file.set_len(state.lengths_len)?;
    lengths_file.seek(SeekFrom::Start(state.lengths_len))?;
    let mut lengths = BufWriter::with_capacity(IO_BUF, lengths_file);

    let old_docs = state.docs;
    let mut pending: Vec<PendingFile> = Vec::new();
    let mut unique_terms = 0;
    let mut skipped = 0;

    let mut lo = 0;
    while lo < NUM_BARRELS {
        let hi = (lo + BARRELS_PER_PASS).min(NUM_BARRELS);
        let mut pass_skipped = 0;
        unique_terms += run_pass(
            lo,
            hi,
            start,
            end,
            if lo == 0 { Some(&mut lengths) } else { None },
            &mut state,
            &mut pass_skipped,
            &mut pending,
        )?;
        skipped = pass_skipped; // identical in every pass
        lo = hi;
    }

    lengths.flush()?;
    lengths.get_ref().sync_all()?;
    state.lengths_len = lengths.stream_position()?;
    state.forward_len = end;

    for p in &pending {
        fs::rename(&p.tmp, &p.dst)?;
    }
    if let Ok(dir) = File::open(BARRELS_DIR) {
        let _ = dir.sync_all(); // best effort; not supported on every platform
    }

    let n = state.docs.max(1) as f64;
    write_atomic(
        CORPUS_STATS,
        &format!(
            "num_docs\t{}\navg_url_len\t{:.4}\navg_title_len\t{:.4}\navg_body_len\t{:.4}\n",
            state.docs,
            state.url_len as f64 / n,
            state.title_len as f64 / n,
            state.body_len as f64 / n
        ),
    )?;

    // Checkpoint last: this commits the run.
    write_atomic(
        CHECKPOINT,
        &format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            state.forward_len,
            state.lengths_len,
            state.docs,
            state.url_len,
            state.title_len,
            state.body_len
        ),
    )?;

    println!(
        "Added {} docs ({} total), {} terms updated, {} malformed lines skipped.",
        state.docs - old_docs,
        state.docs,
        unique_terms,
        skipped
    );
    Ok(())
}