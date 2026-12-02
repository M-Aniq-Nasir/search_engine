use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

// Forward index line format (written by the main indexer):
//   doc_id \t doc_byte_offset \t url_word_ids \t title_word_ids \t body_word_ids
// Word ids come from the lexicon, so they are already the keys we need here.
//
// Inverted index line format (inverted_index.tsv):
//   word_id \t doc_freq \t doc:url_tf:title_tf:body_tf doc:url_tf:title_tf:body_tf ...
// `doc` is the `doc_byte_offset` in the dataset from the forward index.

const FORWARD_INDEX: &str = "src/docs/forward_index.tsv";
const INVERTED_INDEX: &str = "src/docs/inverted_index.tsv";
const TERM_OFFSETS: &str = "src/docs/inverted_offsets.tsv";
const DOC_LENGTHS: &str = "src/docs/doc_lengths.tsv";

#[derive(Clone, Copy)]
struct Posting {
    // FIX: Changed from `u32` to `u64` because column 2 of `forward_index.tsv` now stores
    // byte offsets, which can exceed `u32::MAX` (~4.29 GB) on large datasets.
    doc: u64,
    url_tf: u32,
    title_tf: u32,
    body_tf: u32,
}

/// Count occurrences of each word id in one field (space separated ids)
/// and add them into the per-document map. `field` is 0=url, 1=title, 2=body.
/// Returns the number of tokens in the field.
fn count_field(text: &str, field: usize, counts: &mut HashMap<u32, [u32; 3]>) -> u32 {
    let mut total: u32 = 0;
    for tok in text.split_whitespace() {
        if let Ok(word_id) = tok.parse::<u32>() {
            // FIX: Use `saturating_add(1)` instead of `+= 1` so malformed or huge counts
            // cannot panic on integer overflow in debug mode or wrap in release mode.
            let entry = counts.entry(word_id).or_insert([0; 3]);
            entry[field] = entry[field].saturating_add(1);
            total = total.saturating_add(1);
        }
    }
    total
}

fn main() -> io::Result<()> {
    if !Path::new(FORWARD_INDEX).exists() {
        eprintln!(
            "Forward index not found at {FORWARD_INDEX}. Run the forward index builder first."
        );
        return Ok(());
    }

    // BTreeMap keeps word ids sorted, so the output file is sorted by word id
    // (which allows binary search / offset lookup later).
    let mut inverted: BTreeMap<u32, Vec<Posting>> = BTreeMap::new();

    let reader = BufReader::new(File::open(FORWARD_INDEX)?);
    let mut lengths_writer = BufWriter::new(File::create(DOC_LENGTHS)?);

    let mut doc_counts: HashMap<u32, [u32; 3]> = HashMap::new();
    let mut docs_indexed: u64 = 0;
    let mut skipped: u64 = 0;

    for line_res in reader.lines() {
        let line = line_res?;
        let parts: Vec<&str> = line.split('\t').collect();
        // Empty fields still produce a part, so a valid line always has 5.
        if parts.len() != 5 {
            skipped += 1;
            continue;
        }
        let doc_id = parts[0];
        // FIX: Parse column 2 as `u64` to match `Posting.doc` and byte offsets in `forward_index.tsv`.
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

        // doc lengths are useful later for ranking (BM25 / TF-IDF normalization)
        writeln!(
            lengths_writer,
            "{}\t{}\t{}\t{}\t{}",
            doc, doc_id, url_len, title_len, body_len
        )?;

        for (&word_id, tf) in doc_counts.iter() {
            let postings = inverted.entry(word_id).or_default();
            // FIX: Merge term frequencies if the same `doc` appears more than once in
            // `forward_index.tsv` (for example after an interrupted append run), preventing
            // duplicate postings for the same document and word.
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
        docs_indexed += 1;
    }

    // FIX: Sync `doc_lengths.tsv` in addition to flushing so lengths are durable on disk.
    lengths_writer.flush()?;
    lengths_writer.get_ref().sync_all()?;

    // Write to a temp file and rename, so a crash never leaves a half-written index.
    let tmp_index_path = format!("{INVERTED_INDEX}.tmp");
    let tmp_offsets_path = format!("{TERM_OFFSETS}.tmp");

    // FIX: Write offsets to a temporary file and rename after `sync_all()` so
    // `inverted_offsets.tsv` and `inverted_index.tsv` stay consistent on crash.
    let mut index_writer = BufWriter::new(File::create(&tmp_index_path)?);
    let mut offsets_writer = BufWriter::new(File::create(&tmp_offsets_path)?);
    let mut byte_offset: u64 = 0;

    for (word_id, postings) in inverted.iter_mut() {
        // Lines arrive in file order so this is normally already sorted; it's cheap insurance.
        postings.sort_unstable_by_key(|p| p.doc);

        // FIX: Stream directly into `index_writer` and compute exact byte length via a
        // byte counter instead of allocating a separate `String` per term with `format!`.
        let mut line_bytes: u64 = 0;

        let header = format!("{}\t{}\t", word_id, postings.len());
        index_writer.write_all(header.as_bytes())?;
        line_bytes += header.len() as u64;

        for (i, p) in postings.iter().enumerate() {
            if i > 0 {
                index_writer.write_all(b" ")?;
                line_bytes += 1;
            }
            let posting_str = format!("{}:{}:{}:{}", p.doc, p.url_tf, p.title_tf, p.body_tf);
            index_writer.write_all(posting_str.as_bytes())?;
            line_bytes += posting_str.len() as u64;
        }

        index_writer.write_all(b"\n")?;
        line_bytes += 1;

        // word_id -> byte offset, so a query can seek straight to a term's postings
        writeln!(offsets_writer, "{}\t{}", word_id, byte_offset)?;
        byte_offset += line_bytes;
    }

    index_writer.flush()?;
    index_writer.get_ref().sync_all()?;

    // FIX: Flush and sync `offsets_writer` before renaming both temp files into place.
    offsets_writer.flush()?;
    offsets_writer.get_ref().sync_all()?;

    fs::rename(&tmp_index_path, INVERTED_INDEX)?;
    if let Err(err) = fs::rename(&tmp_offsets_path, TERM_OFFSETS) {
        // FIX: If renaming offsets fails on a platform that cannot overwrite an open/existing
        // destination directly, remove the old target and retry once.
        let _ = OpenOptions::new().write(true).open(TERM_OFFSETS);
        let _ = fs::remove_file(TERM_OFFSETS);
        fs::rename(&tmp_offsets_path, TERM_OFFSETS).map_err(|_| err)?;
    }

    println!(
        "Inverted index built: {} docs, {} unique terms, {} malformed lines skipped.",
        docs_indexed,
        inverted.len(),
        skipped
    );
    Ok(())
}