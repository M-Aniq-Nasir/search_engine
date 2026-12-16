//! Appends new documents from docs/incoming/ to the end of docs/docstemp.tsv.
//!
//! Supported files:
//!   .json   one object, or an array of objects: {"id", "url"?, "title"?, "body"}
//!   .jsonl  one such object per line
//!   .tsv    id \t url \t title \t body
//!   .txt    required "id:" and optional "url:", "title:" lines at the top
//!
//! Each file is added completely or not at all, then moved to docs/processed/.

use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const DOCS_PATH: &str = "docs/docstemp.tsv";
const INCOMING_DIR: &str = "docs/incoming";
const PROCESSED_DIR: &str = "docs/processed";
const JOURNAL_PATH: &str = "docs/ingest.journal";

struct Doc {
    id: String,
    url: String,
    title: String,
    body: String,
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Tabs and newlines would break the one-document-per-line TSV format.
fn clean(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ").trim().to_string()
}

fn from_json(value: &Value) -> io::Result<Doc> {
    let obj = value
        .as_object()
        .ok_or_else(|| invalid("expected a JSON object"))?;
    let field = |key: &str| match obj.get(key) {
        Some(Value::String(s)) => clean(s),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    Ok(Doc {
        id: field("id"),
        url: field("url"),
        title: field("title"),
        body: field("body"),
    })
}

fn from_tsv(line: &str) -> io::Result<Doc> {
    let f: Vec<&str> = line.split('\t').collect();
    let (id, url, title, body) = match f[..] {
        [id, url, title, body] => (id, url, title, body),
        _ => return Err(invalid("TSV lines need exactly 4 fields, including an ID")),
    };
    Ok(Doc {
        id: clean(id),
        url: clean(url),
        title: clean(title),
        body: clean(body),
    })
}

fn from_txt(path: &Path, text: &str) -> Doc {
    let (mut id, mut url, mut title) = (String::new(), String::new(), String::new());
    let mut lines = text.lines().peekable();

    while let Some(line) = lines.peek() {
        let Some((key, value)) = line.split_once(':') else {
            break;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "id" => id = clean(value),
            "url" => url = clean(value),
            "title" => title = clean(value),
            _ => break,
        }
        lines.next();
    }

    let body = clean(&lines.collect::<Vec<_>>().join(" "));
    if title.is_empty() {
        title = path
            .file_stem()
            .map(|s| clean(&s.to_string_lossy()))
            .unwrap_or_default();
    }
    Doc { id, url, title, body }
}

fn parse_file(path: &Path) -> io::Result<Vec<Doc>> {
    let raw = fs::read_to_string(path)?;
    let text = raw.trim_start_matches('\u{feff}'); // Windows editors may add a BOM
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let docs: Vec<Doc> = match ext.as_str() {
        "json" => match serde_json::from_str(text)? {
            Value::Array(items) => items.iter().map(from_json).collect::<io::Result<_>>()?,
            value => vec![from_json(&value)?],
        },
        "jsonl" => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| from_json(&serde_json::from_str(l)?))
            .collect::<io::Result<_>>()?,
        "tsv" => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(from_tsv)
            .collect::<io::Result<_>>()?,
        "txt" => vec![from_txt(path, text)],
        _ => return Err(invalid("unsupported file type")),
    };

    if docs.is_empty() || docs.iter().any(|d| d.body.is_empty()) {
        return Err(invalid("no documents, or a document has an empty body"));
    }
    if docs.iter().any(|d| d.id.is_empty()) {
        return Err(invalid("every document must have a non-empty ID"));
    }
    Ok(docs)
}

/// Undoes an append that was interrupted before its source file was moved.
fn recover() -> io::Result<()> {
    let journal = match fs::read_to_string(JOURNAL_PATH) {
        Ok(j) => j,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let (len, source) = journal
        .split_once('\t')
        .ok_or_else(|| invalid("corrupt ingest.journal"))?;
    let len: u64 = len.parse().map_err(|_| invalid("corrupt ingest.journal"))?;

    // Source still in incoming/ means the append was never committed.
    if Path::new(source).exists() {
        let file = OpenOptions::new().write(true).open(DOCS_PATH)?;
        if file.metadata()?.len() > len {
            file.set_len(len)?;
            file.sync_all()?;
        }
    }
    fs::remove_file(JOURNAL_PATH)
}

fn append_file(source: &Path, docs: &[Doc]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(DOCS_PATH)?;
    let old_len = file.seek(SeekFrom::End(0))?;

    let mut block: Vec<u8> = Vec::new();
    // Make sure the first new row doesn't get glued onto the last old one.
    if old_len > 0 {
        let mut last = [0u8; 1];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            block.push(b'\n');
        }
    }

    for d in docs {
        writeln!(block, "{}\t{}\t{}\t{}", d.id, d.url, d.title, d.body)?;
    }

    // Journal first, so a crash from here on can be rolled back.
    let tmp = format!("{JOURNAL_PATH}.tmp");
    let mut journal = fs::File::create(&tmp)?;
    write!(journal, "{}\t{}", old_len, source.display())?;
    journal.sync_all()?;
    drop(journal);
    fs::rename(&tmp, JOURNAL_PATH)?;

    file.seek(SeekFrom::End(0))?;
    file.write_all(&block)?;
    file.sync_all()?;

    // Moving the source file is the commit point.
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    fs::rename(source, Path::new(PROCESSED_DIR).join(format!("{old_len}_{name}")))?;
    fs::remove_file(JOURNAL_PATH)
}

/// Adds every file in docs/incoming/ to docstemp.tsv. Returns the number of documents added.
/// Bad files are reported and left where they are.
pub fn ingest_new_docs() -> io::Result<usize> {
    fs::create_dir_all(INCOMING_DIR)?;
    fs::create_dir_all(PROCESSED_DIR)?;
    recover()?;

    let mut files: Vec<PathBuf> = fs::read_dir(INCOMING_DIR)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<_>>()?;
    files.retain(|p| {
        p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
    });
    files.sort();

    let mut added = 0;
    for path in files {
        match parse_file(&path) {
            Ok(docs) => {
                append_file(&path, &docs)?;
                added += docs.len();
            }
            Err(e) => eprintln!("Skipping {}: {e}", path.display()),
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(extension: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "search_engine_ingest_{}_{}.{}",
            std::process::id(),
            stamp,
            extension
        ))
    }

    #[test]
    fn requires_and_preserves_ids_for_supported_input_formats() {
        let json_path = temp_path("json");
        fs::write(
            &json_path,
            r#"{"id":"DOC193812","url":"https://example.test","title":"Title","body":"Body"}"#,
        )
        .unwrap();
        assert_eq!(parse_file(&json_path).unwrap()[0].id, "DOC193812");
        fs::write(&json_path, r#"{"title":"Title","body":"Body"}"#).unwrap();
        assert!(parse_file(&json_path).is_err());
        fs::remove_file(json_path).unwrap();

        let tsv_path = temp_path("tsv");
        fs::write(&tsv_path, "DOC193812\thttps://example.test\tTitle\tBody\n").unwrap();
        assert_eq!(parse_file(&tsv_path).unwrap()[0].id, "DOC193812");
        fs::write(&tsv_path, "https://example.test\tTitle\tBody\n").unwrap();
        assert!(parse_file(&tsv_path).is_err());
        fs::remove_file(tsv_path).unwrap();

        let txt_path = temp_path("txt");
        fs::write(
            &txt_path,
            "id: DOC193812\nurl: https://example.test\ntitle: Title\n\nBody\n",
        )
        .unwrap();
        assert_eq!(parse_file(&txt_path).unwrap()[0].id, "DOC193812");
        fs::write(&txt_path, "title: Title\n\nBody\n").unwrap();
        assert!(parse_file(&txt_path).is_err());
        fs::remove_file(txt_path).unwrap();
    }
}