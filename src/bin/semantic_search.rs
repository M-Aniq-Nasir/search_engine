use search_engine::lexicon_manager::LexiconManager;
use search_engine::searcher::{fetch_doc, run_query_semantic, Index, DOCS_PATH, LEXICON_PATH};
use search_engine::semantic::SemanticSearch;
use search_engine::tokenizer::Tokenizer;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::time::Instant;

//to test if the semantic search is working.

const TOP_K: usize = 10;
const EMBEDDINGS_PATH: &str = "docs/glove.6B.50d.txt";
const MAX_EMBEDDING_WORDS: usize = 50_000;

fn main() -> io::Result<()> {
    let mut lex = LexiconManager::new();
    lex.load_from_file(LEXICON_PATH).expect("Failed to load lexicon");
    let tokenizer = Tokenizer::new();
    let mut idx = Index::load()?;

    let t0 = Instant::now();
    let sem = SemanticSearch::load(EMBEDDINGS_PATH, MAX_EMBEDDING_WORDS)?;
    println!("Loaded {} word vectors in {:.1?}.", sem.len(), t0.elapsed());

    let mut docs = BufReader::new(File::open(DOCS_PATH)?);
    let mut line = String::new();
    let stdin = io::stdin();
    loop {
        print!("semantic> ");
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
        let (hits, added) = run_query_semantic(&mut idx, &lex, &tokenizer, &sem, q, TOP_K)?;
        let elapsed = t.elapsed();
        println!("Also searched for similar words: {}", if added.is_empty() { "(none)".to_string() } else { added.join(", ") });
        for (rank, h) in hits.iter().enumerate() {
            if let Some([id, _url, title, _body]) = fetch_doc(&mut docs, h.doc, &mut line) {
                println!("{:>2}. [{:.3}] {} (doc {})", rank + 1, h.score, title, id);
            }
        }
        println!("({} results in {elapsed:.1?})", hits.len());
    }
    Ok(())
}
