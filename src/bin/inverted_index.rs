use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

// Forward index line format (written by the main indexer):
//   doc_id \t doc_byte_offset \t url_word_ids \t title_word_ids \t body_word_ids
//
// Barrel inverted index line format (docs/barrels/barrel_XX.tsv):
//   word_id \t doc_freq \t doc:url_tf:title_tf:body_tf doc:url_tf:title_tf:body_tf ...
//
// Per-barrel offset line format (docs/barrels/barrel_XX.offsets):
//   word_id \t byte_offset \t byte_len

const NUM_BARRELS: usize = 40;
const FORWARD_INDEX: &str = "docs/forward_index.tsv";
const BARRELS_DIR: &str = "docs/barrels";
const DOC_LENGTHS: &str = "docs/doc_lengths.tsv";

#[derive(Clone, Copy)]
struct Posting {
    // Byte offset of the document in the dataset (can exceed u32::MAX on large corpora).
    doc: u64,
    url_tf: u32,
    title_tf: u32,
    body_tf: u32,
}

/// Holds the temporary and final writers for a single barrel (`00..39`).
struct BarrelWriter {
    barrel_id: usize,
    tmp_index_path: PathBuf,
    final_index_path: PathBuf,
    tmp_offsets_path: PathBuf,
    final_offsets_path: PathBuf,
    index_writer: BufWriter<File>,
    offsets_writer: BufWriter<File>,
    byte_offset: u64,
}

impl BarrelWriter {
    /// Creates a barrel's temporary index and offset files under `barrels_dir`.
    fn create(barrels_dir: &Path, barrel_id: usize) -> io::Result<Self> {
        let stem = format!("barrel_{:02}", barrel_id);
        let final_index_path = barrels_dir.join(format!("{stem}.tsv"));
        let final_offsets_path = barrels_dir.join(format!("{stem}.offsets"));
        let tmp_index_path = barrels_dir.join(format!("{stem}.tsv.tmp"));
        let tmp_offsets_path = barrels_dir.join(format!("{stem}.offsets.tmp"));

        let index_writer = BufWriter::new(File::create(&tmp_index_path)?);
        let offsets_writer = BufWriter::new(File::create(&tmp_offsets_path)?);

        Ok(Self {
            barrel_id,
            tmp_index_path,
            final_index_path,
            tmp_offsets_path,
            final_offsets_path,
            index_writer,
            offsets_writer,
            byte_offset: 0,
        })
    }

    /// Writes a single term's sorted posting list to the barrel and records its byte span.
    fn write_term(&mut self, word_id: u32, postings: &mut [Posting]) -> io::Result<()> {
        // Ensure postings for a term are ordered by document byte offset.
        postings.sort_unstable_by_key(|p| p.doc);

        let mut line_bytes: u64 = 0;

        // Write `word_id \t doc_freq \t` header.
        let header = format!("{}\t{}\t", word_id, postings.len());
        self.index_writer.write_all(header.as_bytes())?;
        line_bytes += header.len() as u64;

        // Write space-separated `doc:url_tf:title_tf:body_tf` entries.
        for (i, p) in postings.iter().enumerate() {
            if i > 0 {
                self.index_writer.write_all(b" ")?;
                line_bytes += 1;
            }
            let posting_str = format!("{}:{}:{}:{}", p.doc, p.url_tf, p.title_tf, p.body_tf);
            self.index_writer.write_all(posting_str.as_bytes())?;
            line_bytes += posting_str.len() as u64;
        }

        self.index_writer.write_all(b"\n")?;
        line_bytes += 1;

        // Record start offset and exact byte length so a reader can seek and read one line.
        writeln!(
            self.offsets_writer,
            "{}\t{}\t{}",
            word_id, self.byte_offset, line_bytes
        )?;
        self.byte_offset += line_bytes;

        Ok(())
    }

    /// Flushes and fsyncs both temporary files before atomic rename.
    fn flush_and_sync(&mut self) -> io::Result<()> {
        self.index_writer.flush()?;
        self.index_writer.get_ref().sync_all()?;

        self.offsets_writer.flush()?;
        self.offsets_writer.get_ref().sync_all()?;
        Ok(())
    }

    /// Atomically moves temporary index and offset files into their final paths.
    fn commit(self) -> io::Result<()> {
        atomic_rename(&self.tmp_index_path, &self.final_index_path)?;
        atomic_rename(&self.tmp_offsets_path, &self.final_offsets_path)?;
        Ok(())
    }
}

/// Deterministic 64-bit FNV-1a hash so barrel routing stays identical across runs and processes.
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

/// Maps a `word_id` to one of the `NUM_BARRELS` (`0..40`) barrels.
fn barrel_for_word(word_id: u32) -> usize {
    (hash_word_id(word_id) % (NUM_BARRELS as u64)) as usize
}

/// Renames `src` to `dst`, with a fallback unlink/retry for platforms where `rename`
/// cannot overwrite an existing destination file directly.
fn atomic_rename(src: &Path, dst: &Path) -> io::Result<()> {
    if let Err(err) = fs::rename(src, dst) {
        let _ = OpenOptions::new().write(true).open(dst);
        let _ = fs::remove_file(dst);
        fs::rename(src, dst).map_err(|_| err)?;
    }
    Ok(())
}

/// Counts occurrences of each word id in a single field (`0=url`, `1=title`, `2=body`)
/// and returns the total token count for that field.
fn count_field(text: &str, field: usize, counts: &mut HashMap<u32, [u32; 3]>) -> u32 {
    let mut total: u32 = 0;
    for tok in text.split_whitespace() {
        if let Ok(word_id) = tok.parse::<u32>() {
            let entry = counts.entry(word_id).or_insert([0; 3]);
            entry[field] = entry[field].saturating_add(1);
            total = total.saturating_add(1);
        }
    }
    total
}

/// Inserts or merges a document's term frequencies into the in-memory barrel structure.
fn add_doc_postings(
    barrels: &mut [BTreeMap<u32, Vec<Posting>>; NUM_BARRELS],
    doc: u64,
    doc_counts: &HashMap<u32, [u32; 3]>,
) {
    for (&word_id, tf) in doc_counts.iter() {
        let barrel_idx = barrel_for_word(word_id);
        let postings = barrels[barrel_idx].entry(word_id).or_default();

        // Merge frequencies if the same `doc` appears more than once in the forward index.
        if let Some(existing) = postings.iter_mut().find(|p| p.doc == doc) {
            existing.url_tf = existing.url_tf.saturating_add(tf[0]);
            existing.title_tf = existing.title_tf.saturating_add(tf[1]);
            existing.body_tf = existing.body_tf.saturating_add(tf[2]);
        } else {
            postings.push(Posting {
                doc,
                url_tf: tf[0],
                title_tf: tf[1],
                body_tf: tf[2],
            });
        }
    }
}

/// Reads `forward_index.tsv`, writes per-document lengths, and groups postings by barrel.
fn build_in_memory_barrels(
    forward_index_path: &str,
    doc_lengths_path: &str,
) -> io::Result<([BTreeMap<u32, Vec<Posting>>; NUM_BARRELS], u64, u64)> {
    let reader = BufReader::new(File::open(forward_index_path)?);
    let mut lengths_writer = BufWriter::new(File::create(doc_lengths_path)?);

    // Each barrel uses a BTreeMap so terms inside every barrel are sorted by `word_id`.
    let mut barrels: [BTreeMap<u32, Vec<Posting>>; NUM_BARRELS] =
        std::array::from_fn(|_| BTreeMap::new());
    let mut doc_counts: HashMap<u32, [u32; 3]> = HashMap::new();
    let mut docs_indexed: u64 = 0;
    let mut skipped: u64 = 0;

    for line_res in reader.lines() {
        let line = line_res?;
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 5 {
            skipped += 1;
            continue;
        }

        let doc_id = parts[0];
        let doc: u64 = match parts[1].trim().parse() {
            Ok(n) => n,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };

        doc_counts.clear();
        let url_len = count_field(parts[2], 0, &mut doc_counts);
        let title_len = count_field(parts[3], 1, &mut doc_counts);
        let body_len = count_field(parts[4], 2, &mut doc_counts);

        // Save field lengths per document for downstream ranking (e.g., BM25 / TF-IDF).
        writeln!(
            lengths_writer,
            "{}\t{}\t{}\t{}\t{}",
            doc, doc_id, url_len, title_len, body_len
        )?;

        add_doc_postings(&mut barrels, doc, &doc_counts);
        docs_indexed += 1;
    }

    lengths_writer.flush()?;
    lengths_writer.get_ref().sync_all()?;

    Ok((barrels, docs_indexed, skipped))
}

/// Persists all 40 barrels and their corresponding offset tables atomically.
fn write_all_barrels(
    barrels_dir: &Path,
    barrels: &mut [BTreeMap<u32, Vec<Posting>>; NUM_BARRELS],
) -> io::Result<usize> {
    fs::create_dir_all(barrels_dir)?;

    let mut writers: Vec<BarrelWriter> = Vec::with_capacity(NUM_BARRELS);
    let mut unique_terms: usize = 0;

    // Create all 40 writers first so any directory/file error fails cleanly up front.
    for barrel_id in 0..NUM_BARRELS {
        writers.push(BarrelWriter::create(barrels_dir, barrel_id)?);
    }

    // Write each barrel's sorted terms and flush/sync before committing any renames.
    for (barrel_id, writer) in writers.iter_mut().enumerate() {
        let term_map = &mut barrels[barrel_id];
        unique_terms += term_map.len();

        for (&word_id, postings) in term_map.iter_mut() {
            writer.write_term(word_id, postings)?;
        }
        writer.flush_and_sync()?;
    }

    // Commit all barrels into place once all temp files are durably synced.
    for writer in writers {
        writer.commit()?;
    }

    Ok(unique_terms)
}

fn main() -> io::Result<()> {
    if !Path::new(FORWARD_INDEX).exists() {
        eprintln!(
            "Forward index not found at {FORWARD_INDEX}. Run the forward index builder first."
        );
        return Ok(());
    }

    let (mut barrels, docs_indexed, skipped) =
        build_in_memory_barrels(FORWARD_INDEX, DOC_LENGTHS)?;
    let unique_terms = write_all_barrels(Path::new(BARRELS_DIR), &mut barrels)?;

    println!(
        "Built {} barrels in '{}': {} docs, {} unique terms, {} malformed lines skipped.",
        NUM_BARRELS, BARRELS_DIR, docs_indexed, unique_terms, skipped
    );
    Ok(())
}