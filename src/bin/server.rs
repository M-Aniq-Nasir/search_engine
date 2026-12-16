use axum::{extract::{Query, State}, http::StatusCode, response::Html, routing::get, Json, Router};
use search_engine::lexicon_manager::LexiconManager;
use search_engine::searcher::{fetch_doc, run_query, run_query_semantic, Index, DOCS_PATH, LEXICON_PATH};
use search_engine::semantic::SemanticSearch;
use search_engine::tokenizer::Tokenizer;
use search_engine::{
    pages,
    suggest::{Suggester, AUTOCOMPLETE_TERMS_PATH},
};
use serde::Deserialize;
use std::{fs::File, io::{self, BufReader}, sync::{Arc, Mutex}, time::Instant};
use tower_http::services::ServeDir;

const PER_PAGE: usize = 10;
const MAX_PAGE: usize = 20;

struct Engine {
    index: Index,
    lex: LexiconManager,
    tok: Tokenizer,
    docs: BufReader<File>,
    sem: Option<SemanticSearch>, // None = keyword search only
}

impl Engine {
    /// Top `k` documents as [id, url, title, body].
    fn search(&mut self, query: &str, k: usize) -> io::Result<Vec<[String; 4]>> {
        let hits = match &self.sem {
            Some(sem) => run_query_semantic(&mut self.index, &self.lex, &self.tok, sem, query, k)?.0,
            None => run_query(&mut self.index, &self.lex, &self.tok, query, k)?,
        };
        let mut line = String::new();
        Ok(hits.iter().filter_map(|h| fetch_doc(&mut self.docs, h.doc, &mut line)).collect())
    }
}

struct App {
    engine: Mutex<Engine>,
    suggester: Suggester, // separate, so typing never waits for a search
}

#[derive(Deserialize)]
struct Params {
    #[serde(default)]
    q: String,
    page: Option<usize>,
}

async fn search(State(app): State<Arc<App>>, Query(p): Query<Params>) -> Result<Html<String>, StatusCode> {
    let q: String = p.q.trim().chars().take(200).collect();
    if q.is_empty() {
        return Ok(Html(pages::home()));
    }
    let page = p.page.unwrap_or(1).clamp(1, MAX_PAGE);
    let fail = StatusCode::INTERNAL_SERVER_ERROR;
    tokio::task::spawn_blocking(move || -> Result<Html<String>, StatusCode> {
        let t = Instant::now();
        let docs = app
            .engine
            .lock()
            .map_err(|_| fail)?
            .search(&q, page * PER_PAGE + 1)
            .map_err(|_| fail)?;
        let more = page < MAX_PAGE && docs.len() > page * PER_PAGE;
        let start = ((page - 1) * PER_PAGE).min(docs.len());
        let end = (start + PER_PAGE).min(docs.len());
        if page == 1 && !docs.is_empty() {
            app.suggester.record(&q);
        }
        Ok(Html(pages::results(&q, &docs[start..end], page, more, t.elapsed().as_secs_f32())))
    })
    .await
    .map_err(|_| fail)?
}

async fn suggest(State(app): State<Arc<App>>, Query(p): Query<Params>) -> Json<Vec<String>> {
    Json(app.suggester.suggest(&p.q))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut lex = LexiconManager::new();
    lex.load_from_file(LEXICON_PATH)?;
    let tok = Tokenizer::new();
    let suggester = Suggester::build(AUTOCOMPLETE_TERMS_PATH, &lex, &tok)?;
    let docs = BufReader::new(File::open(DOCS_PATH)?);
    let sem = match SemanticSearch::load("docs/glove.6B.50d.txt", 50_000) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("Semantic search disabled (could not load embeddings): {e}");
            None
        }
    };
    let engine = Engine { index: Index::load()?, lex, tok, docs, sem };
    let app = Arc::new(App { engine: Mutex::new(engine), suggester });
    let router = Router::new()
        .route("/", get(|| async { Html(pages::home()) }))
        .route("/search", get(search))
        .route("/suggest", get(suggest))
        .nest_service("/static", ServeDir::new("static"))
        .with_state(app);
    let addr = std::env::var("BOOGLE_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("Boogle running at http://{addr}");
    axum::serve(listener, router).await?;
    Ok(())
}
