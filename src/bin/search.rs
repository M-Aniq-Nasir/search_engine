use search_engine::lexicon_manager::LexiconManager;
use search_engine::searcher::{fetch_doc, run_query, Index, DOCS_PATH, LEXICON_PATH};
use search_engine::tokenizer::Tokenizer;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::time::Instant;


//Command line check file to see if the search is working.


const TOP_K: usize = 10;

fn main() -> io::Result<()> {
    let mut lex = LexiconManager::new();
    lex.load_from_file(LEXICON_PATH).expect("Failed to load lexicon");
    let tokenizer = Tokenizer::new();

    let t0 = Instant::now();
    let mut idx = Index::load()?;
    println!("Index loaded in {:.1?} ({} docs).", t0.elapsed(), idx.num_docs as u64);

    let mut docs = BufReader::new(File::open(DOCS_PATH)?);
    let mut line = String::new();
    let stdin = io::stdin();

    loop {
        print!("search> ");
        io::stdout().flush()?;
        let mut q = String::new();
        if stdin.lock().read_line(&mut q)? == 0 {
            break;
        }
        let q = q.trim();
        if q.is_empty() {
            continue;
        }
        if q == "quit" || q == "exit" {
            break;
        }

        let t = Instant::now();
        let hits = run_query(&mut idx, &lex, &tokenizer, q, TOP_K)?;
        let elapsed = t.elapsed();

        if hits.is_empty() {
            println!("No results ({elapsed:.1?}).");
            continue;
        }
        for (rank, h) in hits.iter().enumerate() {
            match fetch_doc(&mut docs, h.doc, &mut line) {
                Some([id, url, title, snippet]) => {
                    println!("{:>2}. [{:.3}] {}  (doc {})\n    {}\n    {}", rank + 1, h.score, title, id, url, snippet)
                }
                None => println!("{:>2}. [{:.3}] doc at byte {}", rank + 1, h.score, h.doc),
            }
        }
        println!("({} results in {elapsed:.1?})", hits.len());
    }
    Ok(())
}