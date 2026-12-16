use search_engine::ingest;
use search_engine::lexicon_manager::LexiconManager;
use search_engine::suggest::{update_autocomplete_cache, AUTOCOMPLETE_TERMS_PATH};
use search_engine::tokenizer::Tokenizer;
use std::fmt::{Display, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::Path;

// Builds the lexicon (word -> id) and the forward index (doc -> word ids).
//
// Input  docs/docstemp.tsv        : id \t url \t title \t body
// Output docs/lexicon.tsv         : word <-> word_id (format owned by LexiconManager)
// Output docs/forward_index.tsv   : doc_id \t doc_byte_offset \t url_ids \t title_ids \t body_ids
// Output docs/forward_index.checkpoint : next_docstemp_offset \t forward_index_len
//
// Crash safety: each chunk is committed in this order:
//   1. save lexicon          (so every word id used by the chunk is already durable)
//   2. append chunk to forward index + fsync
//   3. atomically write the checkpoint
// On restart, the forward index is truncated back to the checkpointed length, so a
// half-written chunk can never leave duplicate/partial rows or ids missing from the lexicon.

const DOCS_PATH: &str = "docs/docstemp.tsv";
const LEXICON_PATH: &str = "docs/lexicon.tsv";
const FORWARD_INDEX_PATH: &str = "docs/forward_index.tsv";
const CHECKPOINT_PATH: &str = "docs/forward_index.checkpoint";

// Larger chunks = fewer full-lexicon rewrites; smaller = less work redone after a crash.
const CHUNK_DOCS: usize = 50_000;
const CHUNK_BYTES: usize = 128 << 20;
const IO_BUF: usize = 1 << 20;

/// Appends `id` to `out`, space-separated.
fn push_id(out: &mut String, id: impl Display) {
    if !out.is_empty() {
        out.push(' ');
    }
    let _ = write!(out, "{}", id);
}

/// Splits the URL into ASCII-alphabetic words, lowercases them, drops boilerplate,
/// and appends their ids to `out`.
fn extract_url_token_ids(
    url: &str,
    manager: &mut LexiconManager,
    scratch: &mut String,
    out: &mut String,
) {
    for word in url
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
    {
        scratch.clear();
        scratch.push_str(word);
        scratch.make_ascii_lowercase();
        if matches!(scratch.as_str(), "www" | "com" | "http" | "https") {
            continue;
        }
        push_id(out, manager.get_or_insert_word(scratch.as_str()));
    }
}

fn tokens_to_ids(tokens: Vec<String>, manager: &mut LexiconManager, out: &mut String) {
    for token in &tokens {
        push_id(out, manager.get_or_insert_word(token.as_str()));
    }
}

/// Returns (next_docstemp_offset, forward_index_len) if a checkpoint exists.
fn load_checkpoint() -> io::Result<Option<(u64, u64)>> {
    let text = match fs::read_to_string(CHECKPOINT_PATH) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut it = text.trim().split('\t');
    let a = it.next().and_then(|s| s.parse::<u64>().ok());
    let b = it.next().and_then(|s| s.parse::<u64>().ok());
    match (a, b) {
        (Some(a), Some(b)) => Ok(Some((a, b))),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "corrupt forward_index.checkpoint",
        )),
    }
}

fn save_checkpoint(docs_offset: u64, forward_len: u64) -> io::Result<()> {
    let tmp = format!("{CHECKPOINT_PATH}.tmp");
    let mut f = File::create(&tmp)?;
    writeln!(f, "{}\t{}", docs_offset, forward_len)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, CHECKPOINT_PATH)
}

fn commit_chunk(
    manager: &mut LexiconManager,
    forward_file: &mut File,
    chunk: &mut Vec<u8>,
    forward_len: &mut u64,
    docs_next_offset: u64,
) -> io::Result<()> {
    // 1. Lexicon first: every id referenced by `chunk` must be durable before the rows are.
    manager
        .save_lexicon(LEXICON_PATH)
        .expect("Failed to save lexicon");
    // 2. Rows.
    forward_file.write_all(chunk)?;
    forward_file.sync_all()?;
    *forward_len += chunk.len() as u64;
    chunk.clear();
    // 3. Checkpoint.
    save_checkpoint(docs_next_offset, *forward_len)
}

fn main() -> io::Result<()> {
    let forward_path = Path::new(FORWARD_INDEX_PATH);
    let added = ingest::ingest_new_docs()?;
    println!("Added {added} new documents to docstemp.tsv");


    // Resume point: where to continue in docstemp.tsv and how long forward_index.tsv
    // was at that moment.
    let (mut docs_offset, mut forward_len) = match load_checkpoint()? {
        Some(cp) => cp,
        None => {
            if forward_path.metadata().map(|m| m.len() > 0).unwrap_or(false) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{FORWARD_INDEX_PATH} exists but has no checkpoint; delete it and re-run"),
                ));
            }
            (0, 0)
        }
    };

    let mut manager = LexiconManager::new();
    manager
        .load_from_file(LEXICON_PATH)
        .expect("Failed to load lexicon");
    let tokenizer = Tokenizer::new();

    // Drop anything written after the last checkpoint (partial / uncommitted rows).
    let mut forward_file = OpenOptions::new()
        .write(true)
        .create(true)
        .open(forward_path)?;
    forward_file.set_len(forward_len)?;
    forward_file.seek(SeekFrom::Start(forward_len))?;

    let mut reader = BufReader::with_capacity(IO_BUF, File::open(DOCS_PATH)?);
    reader.seek(SeekFrom::Start(docs_offset))?; // jump straight to unprocessed docs

    // Reused buffers: no per-document allocations except what the tokenizer returns.
    let mut line: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut chunk: Vec<u8> = Vec::with_capacity(IO_BUF);
    let mut body_ids = String::new();
    let mut title_ids = String::new();
    let mut url_ids = String::new();
    let mut scratch = String::new();

    let mut docs_in_chunk: usize = 0;
    let mut indexed: u64 = 0;
    let mut skipped: u64 = 0;

    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        // Track offsets ourselves: no lseek syscall per line.
        let doc_offset = docs_offset;
        docs_offset += n as u64;

        let text = match std::str::from_utf8(&line) {
            Ok(t) => t.trim_end_matches(&['\r', '\n'][..]),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };

        // Exactly 4 tab-separated fields, parsed without allocating a Vec.
        let mut f = text.split('\t');
        let (Some(id), Some(url), Some(title), Some(body), None) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            skipped += 1;
            continue;
        };

        body_ids.clear();
        title_ids.clear();
        url_ids.clear();
        tokens_to_ids(tokenizer.tokenize(body), &mut manager, &mut body_ids);
        tokens_to_ids(tokenizer.tokenize(title), &mut manager, &mut title_ids);
        extract_url_token_ids(url, &mut manager, &mut scratch, &mut url_ids);

        writeln!(
            chunk,
            "{}\t{}\t{}\t{}\t{}",
            id, doc_offset, url_ids, title_ids, body_ids
        )?;
        docs_in_chunk += 1;
        indexed += 1;

        if docs_in_chunk >= CHUNK_DOCS || chunk.len() >= CHUNK_BYTES {
            commit_chunk(
                &mut manager,
                &mut forward_file,
                &mut chunk,
                &mut forward_len,
                docs_offset,
            )?;
            docs_in_chunk = 0;
        }
    }

    if !chunk.is_empty() {
        commit_chunk(
            &mut manager,
            &mut forward_file,
            &mut chunk,
            &mut forward_len,
            docs_offset,
        )?;
    }

    update_autocomplete_cache(DOCS_PATH, AUTOCOMPLETE_TERMS_PATH)?;

    println!("Indexed {indexed} docs this run, {skipped} malformed lines skipped.");
    Ok(())
}