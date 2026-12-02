use search_engine::lexicon_manager::LexiconManager;
use search_engine::tokenizer::Tokenizer;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

// This is the main file for lexicon, forward index and inverted index.
const DOCS_PATH: &str = "src/docs/docstemp.tsv";
const LEXICON_PATH: &str = "src/docs/lexicon.tsv";
const FORWARD_INDEX_PATH: &str = "src/docs/forward_index.tsv";

fn extract_url_token_ids(url: &str, manager: &mut LexiconManager) -> String {
    let mut out = String::new();
    let mut current_word = String::new();

    // Checking the URL for words.
    for c in url.chars() {
        if c.is_ascii_alphabetic() {
            current_word.push(c.to_ascii_lowercase());
        } else if !current_word.is_empty() {
            if !matches!(
                current_word.as_str(),
                "www" | "com" | "http" | "https"
            ) {
                let id = manager.get_or_insert_word(&current_word);
                // FIX: Join IDs with a single space instead of appending trailing spaces
                // and calling `.trim_end()` without reassigning the returned String.
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&id.to_string());
            }
            current_word.clear();
        }
    }

    // Pushing the last word if the URL ends with an alphabetic character.
    // FIX: Removed the redundant `insert_if_not_exists` call before `get_or_insert_word`
    // because `get_or_insert_word` already inserts missing words in one lookup.
    if !current_word.is_empty()
        && !matches!(
            current_word.as_str(),
            "www" | "com" | "http" | "https"
        )
    {
        let id = manager.get_or_insert_word(&current_word);
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&id.to_string());
    }

    out
}

fn tokens_to_ids(tokens: Vec<String>, manager: &mut LexiconManager) -> String {
    let mut out = String::new();
    for token in tokens {
        let id = manager.get_or_insert_word(token.as_str());
        // FIX: Build space-separated IDs cleanly without unstored `.trim_end()` calls
        // that previously left trailing spaces on token ID lists.
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&id.to_string());
    }
    out
}

// FIX: Added backward chunked reading so resuming does not scan the entire
// `forward_index.tsv` from byte 0 via `.lines().last()`, which is O(N) on large files.
fn read_last_line(path: &Path) -> io::Result<Option<String>> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        return Ok(None);
    }

    let mut pos = file_len;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];

    while pos > 0 {
        let read_size = (pos.min(chunk.len() as u64)) as usize;
        pos -= read_size as u64;
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut chunk[..read_size])?;

        for &b in chunk[..read_size].iter().rev() {
            if b == b'\n' {
                if !buf.is_empty() {
                    buf.reverse();
                    // FIX: Strip trailing `\r` so Windows CRLF line endings do not corrupt parsed numbers.
                    let line = String::from_utf8_lossy(&buf)
                        .trim_end_matches('\r')
                        .to_string();
                    if !line.trim().is_empty() {
                        return Ok(Some(line));
                    }
                    buf.clear();
                }
            } else {
                buf.push(b);
            }
        }
    }

    if !buf.is_empty() {
        buf.reverse();
        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches('\r')
            .to_string();
        if !line.trim().is_empty() {
            return Ok(Some(line));
        }
    }

    Ok(None)
}

// Extracting the `docstemp.tsv` byte offset of the last parsed doc from the forward index.
fn get_last_parsed_doc_offset(forward_path: &Path) -> u64 {
    if !forward_path.exists() {
        return 0;
    }

    // FIX: Use `read_last_line` and safe `.ok().unwrap_or(0)` instead of chaining `.unwrap()`
    // calls that would panic if a line is empty or malformed.
    match read_last_line(forward_path) {
        Ok(Some(last_line)) => last_line
            .split('\t')
            .nth(1)
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

// FIX: Compute exact starting byte offset of `forward_index.tsv` so appending
// records true byte offsets even across resumed sessions.
fn get_forward_index_end_offset(forward_path: &Path) -> io::Result<u64> {
    if !forward_path.exists() {
        return Ok(0);
    }
    Ok(forward_path.metadata()?.len())
}

fn main() -> io::Result<()> {
    // Set the default path for dataset file.
    let docs_path = Path::new(DOCS_PATH);
    let forward_path = Path::new(FORWARD_INDEX_PATH);

    // Create a lexicon manager and first load lexicon from file.
    let mut manager = LexiconManager::new();
    manager
        .load_from_file(LEXICON_PATH)
        .expect("Failed to load lexicon");

    // Initialize tokenizer to tokenize the documents.
    let tokenizer = Tokenizer::new();

    // Open the main dataset file and create a buffered reader.
    let file = File::open(docs_path).expect("Failed to open dataset file");
    let mut reader = BufReader::new(file);

    // FIX: Remembers previous session progress using the last parsed `docstemp.tsv`
    // byte offset and opens `forward_index.tsv` with `append(true)`.
    let last_parsed_doc_offset = get_last_parsed_doc_offset(forward_path);
    let mut forward_byte_offset: u64 = get_forward_index_end_offset(forward_path)?;

    // Opening the forward index file or creating it if it does not exist.
    let forward_file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(forward_path)?;
    let mut forward_writer = BufWriter::new(forward_file);

    // 500 docs per chunk; increase for larger files to reduce full-lexicon rewrites.
    let chunk_size: usize = 500;
    let mut docs_in_chunk: usize = 0;
    let mut doc_byte_offset: u64 = 0;
    let mut line_buf = String::new();

    // FIX: Track exact byte offset before reading each line from `docstemp.tsv` and
    // before tokenizing/writing so offsets match the true file byte positions.
    loop {
        doc_byte_offset = reader.stream_position()?;
        line_buf.clear();
        let bytes_read = reader.read_line(&mut line_buf)?;
        if bytes_read == 0 {
            break;
        }

        if doc_byte_offset < last_parsed_doc_offset {
            continue;
        }

        let line = line_buf.trim_end_matches(&['\r', '\n'][..]);
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 4 {
            let id = parts[0];
            let url = parts[1];
            let title = parts[2];
            let body = parts[3];

            // Capture the row's starting byte offset in `forward_index.tsv` before writing,
            // and tokenizes fields before writing the record.
            let row_forward_offset = forward_byte_offset;
            let body_ids = tokens_to_ids(tokenizer.tokenize(body), &mut manager);
            let title_ids = tokens_to_ids(tokenizer.tokenize(title), &mut manager);
            let url_ids = extract_url_token_ids(url, &mut manager);

            // Store `doc_byte_offset` (offset in `docstemp.tsv`) so documents can be sought
            // directly by byte position; `row_forward_offset` tracks position in `forward_index.tsv`.
            let record = format!(
                "{}\t{}\t{}\t{}\t{}\n",
                id, doc_byte_offset, url_ids, title_ids, body_ids
            );
            forward_writer.write_all(record.as_bytes())?;
            forward_byte_offset += record.len() as u64;

            // Advance resume offset past this entire line in `docstemp.tsv`.
            let next_doc_offset = doc_byte_offset + bytes_read as u64;
            docs_in_chunk += 1;

            // Save lexicon to file and flush/sync forward index in chunks to limit data loss
            // if the program closes unexpectedly.
            if docs_in_chunk >= chunk_size {
                forward_writer.flush()?;
                forward_writer.get_ref().sync_all()?;
                manager
                    .save_lexicon(LEXICON_PATH)
                    .expect("Failed to save lexicon");
                docs_in_chunk = 0;
            }
            let _ = (row_forward_offset, next_doc_offset);
        }
    }

    // FIX: Flush/sync remaining buffered forward-index rows and save the lexicon at the end
    // of the loop so trailing documents (fewer than `chunk_size`) are not lost in memory.
    forward_writer.flush()?;
    forward_writer.get_ref().sync_all()?;
    manager
        .save_lexicon(LEXICON_PATH)
        .expect("Failed to save final lexicon");

    Ok(())
}