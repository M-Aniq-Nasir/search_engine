use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

// Forward index line format (written by the main indexer):
//   doc_id \t line_number \t url_word_ids \t title_word_ids \t body_word_ids
// Word ids come from the lexicon, so they are already the keys we need here.
//
// Inverted index line format (inverted_index.tsv):
//   word_id \t doc_freq \t doc:url_tf:title_tf:body_tf doc:url_tf:title_tf:body_tf ...
// `doc` is the forward index line_number (the document's offset in the dataset).

const FORWARD_INDEX: &str = "src/docs/forward_index.tsv";
const INVERTED_INDEX: &str = "src/docs/inverted_index.tsv";
const TERM_OFFSETS: &str = "src/docs/inverted_offsets.tsv";
const DOC_LENGTHS: &str = "src/docs/doc_lengths.tsv";

#[derive(Clone, Copy)]
struct Posting {
    doc: u32,
    url_tf: u32,
    title_tf: u32,
    body_tf: u32,
}

/// Count occurrences of each word id in one field (space separated ids)
/// and add them into the per-document map. `field` is 0=url, 1=title, 2=body.
/// Returns the number of tokens in the field.
fn count_field(text: &str, field: usize, counts: &mut HashMap<u32, [u32; 3]>) -> u32 {
    let mut total = 0;
    for tok in text.split_whitespace() {
        if let Ok(word_id) = tok.parse::<u32>() {
            counts.entry(word_id).or_insert([0; 3])[field] += 1;
            total += 1;
        }
    }
    total
}

fn main() -> std::io::Result<()> {
    if !Path::new(FORWARD_INDEX).exists() {
        eprintln!("Forward index not found at {FORWARD_INDEX}. Run the forward index builder first.");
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

    for line in reader.lines() {
        let line = line?;
        let parts: Vec<&str> = line.split('\t').collect();
        // Empty fields still produce a part, so a valid line always has 5.
        if parts.len() != 5 {
            skipped += 1;
            continue;
        }
        let doc_id = parts[0];
        let doc: u32 = match parts[1].parse() {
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
        writeln!(lengths_writer, "{}\t{}\t{}\t{}\t{}", doc, doc_id, url_len, title_len, body_len)?;

        for (&word_id, tf) in doc_counts.iter() {
            inverted.entry(word_id).or_default().push(Posting {
                doc,
                url_tf: tf[0],
                title_tf: tf[1],
                body_tf: tf[2],
            });
        }
        docs_indexed += 1;
    }
    lengths_writer.flush()?;

    // Write to a temp file and rename, so a crash never leaves a half-written index.
    let tmp_path = format!("{INVERTED_INDEX}.tmp");
    let mut index_writer = BufWriter::new(File::create(&tmp_path)?);
    let mut offsets_writer = BufWriter::new(File::create(TERM_OFFSETS)?);
    let mut byte_offset: u64 = 0;

    for (word_id, postings) in inverted.iter_mut() {
        // Lines arrive in file order so this is normally already sorted; it's cheap insurance.
        postings.sort_unstable_by_key(|p| p.doc);

        let mut line = format!("{}\t{}\t", word_id, postings.len());
        for (i, p) in postings.iter().enumerate() {
            if i > 0 {
                line.push(' ');
            }
            line.push_str(&format!("{}:{}:{}:{}", p.doc, p.url_tf, p.title_tf, p.body_tf));
        }
        line.push('\n');

        // word_id -> byte offset, so a query can seek straight to a term's postings
        writeln!(offsets_writer, "{}\t{}", word_id, byte_offset)?;
        index_writer.write_all(line.as_bytes())?;
        byte_offset += line.len() as u64;
    }

    index_writer.flush()?;
    index_writer.get_ref().sync_all()?;
    offsets_writer.flush()?;
    fs::rename(&tmp_path, INVERTED_INDEX)?;

    println!(
        "Inverted index built: {} docs, {} unique terms, {} malformed lines skipped.",
        docs_indexed,
        inverted.len(),
        skipped
    );
    Ok(())
}