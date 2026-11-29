use std::collections::HashMap;
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};

#[derive(Default, Clone, Copy)]
struct Counts {
    url: u32,
    title: u32,
    body: u32,
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = env::args().collect();
    let input = args.get(1).map(|s| s.as_str()).unwrap_or("src/docs/forward_index.tsv");
    let output = args.get(2).map(|s| s.as_str()).unwrap_or("src/docs/inverted_index.tsv");

    let reader = BufReader::new(File::open(input)?);
   
   
    let mut index: HashMap<u32, Vec<(String, Counts)>> = HashMap::new();

    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        // {id}\t{offset}\t{url_ids}\t{title_ids}\t{body_ids}
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 5 {
            eprintln!("Skipping malformed line: {}", &line[..line.len().min(50)]);
            continue;
        }
        let doc_id = parts[0];

        
        let mut per_doc: HashMap<u32, Counts> = HashMap::new();
        for (field, text) in [(0, parts[2]), (1, parts[3]), (2, parts[4])] {
            for tok in text.split_whitespace() {
                if let Ok(word_id) = tok.parse::<u32>() {
                    let c = per_doc.entry(word_id).or_default();
                    match field {
                        0 => c.url += 1,
                        1 => c.title += 1,
                        _ => c.body += 1,
                    }
                }
            }
        }

        
        for (word_id, counts) in per_doc {
            index.entry(word_id).or_default().push((doc_id.to_string(), counts));
        }
    }

    let mut word_ids: Vec<&u32> = index.keys().collect();
    word_ids.sort();
    let mut out = BufWriter::new(File::create(output)?);
    for wid in word_ids {
        let postings: Vec<String> = index[wid]
            .iter()
            .map(|(d, c)| format!("{}:{}:{}:{}", d, c.url, c.title, c.body))
            .collect();
        writeln!(out, "{}\t{}", wid, postings.join(","))?;
    }
    println!("Inverted index written to {}", output);
    Ok(())
}