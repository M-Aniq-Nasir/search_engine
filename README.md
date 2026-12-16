# Boogle 
### A Rust-Based Search Engine

Boogle is a custom-built search engine developed primarily in **Rust**. It combines traditional information retrieval techniques with semantic search to retrieve relevant documents efficiently.

The project implements its own tokenizer, lexicon manager, forward and inverted indexing systems, BM25F-style ranking, semantic query expansion, and autocomplete functionality.

---

## Features

- **Custom Indexing Pipeline:** Builds forward and inverted indexes from a document collection.
- **40-Barrel Inverted Index:** Distributes term postings across 40 barrels for efficient retrieval.
- **Field-Aware Search:** Searches document URLs, titles, and body content independently.
- **BM25F-Style Ranking:** Uses term frequency, inverse document frequency, field weights, and document-length normalization.
- **Semantic Search:** Expands queries using 50-dimensional GloVe word embeddings.
- **Query Autocomplete:** Generates suggestions using document vocabulary and previously submitted queries.
- **Incremental Ingestion:** Supports adding documents without rebuilding the entire corpus.
- **Web Interface:** Provides a browser-based search experience powered by Axum.
- **WebAssembly Autocomplete:** Implements browser-side autocomplete functionality using Rust and WebAssembly.

---

## Technology Stack

| Technology | Purpose |
|---|---|
| Rust | Core search engine and indexing |
| Axum | HTTP server |
| Tokio | Asynchronous runtime |
| WebAssembly | Browser-side autocomplete |
| wasm-pack | WebAssembly build tooling |
| GloVe | Semantic word embeddings |
| HTML / CSS / JavaScript | Frontend interface |

---

## Architecture

Boogle follows a multi-stage search architecture:

```text
             DOCUMENT COLLECTION
                     |
                     v
              DOCUMENT INGESTION
                     |
                     v
                 TOKENIZER
                     |
                     v
               LEXICON MANAGER
                     |
                     v
                FORWARD INDEX
                     |
                     v
               INVERTED INDEX
                (40 BARRELS)
                     |
                     v
                QUERY ENGINE
                     |
             +-------+-------+
             |               |
             v               v
        KEYWORD SEARCH   SEMANTIC SEARCH
             |               |
             +-------+-------+
                     |
                     v
               RANKING ENGINE
                     |
                     v
               SEARCH RESULTS
                     |
                     v
                WEB INTERFACE
```

---

## Getting Started

### Prerequisites

Install the following:

- [Rust](https://www.rust-lang.org/tools/install)
- Cargo (included with Rust)
- [wasm-pack](https://rustwasm.github.io/wasm-pack/installer/) (for rebuilding the autocomplete package)

### 1. Clone the Repository

```bash
git clone https://github.com/M-Aniq-Nasir/search_engine.git
cd search_engine
```

### 2. Build the Project

```bash
cargo build --release
```

### 3. Generate the Indexes

First, generate the forward index:

```bash
cargo run --release --bin forward_index
```

Then generate the inverted index:

```bash
cargo run --release --bin inverted_index
```

### 4. Run the Search Engine

Keyword search:

```bash
cargo run --release --bin search
```

Semantic search:

```bash
cargo run --release --bin semantic_search
```

### 5. Start the Web Server

```bash
cargo run --release --bin server
```

The web application is available by default at:

**http://127.0.0.1:3000**

The server address can be overridden using the `BOOGLE_ADDR` environment variable.

### 6. Build WebAssembly Autocomplete

From the `autocomplete-wasm` directory:

```bash
wasm-pack build --target web --out-dir ../static/pkg
```

---

## Indexing System

Boogle uses a two-stage indexing architecture.

### Forward Index

The forward index stores document-level information, including:

- Document ID
- Corpus byte offset
- URL token IDs
- Title token IDs
- Body token IDs

The tokenizer performs Unicode NFC normalization, lowercasing, stop-word filtering, and token extraction.

Hyphenated terms are indexed alongside their individual components.

### Inverted Index

The inverted index maps terms to the documents in which they appear.

Boogle distributes its inverted index across **40 barrels**, using a 64-bit FNV-1a hash of the word ID to determine the appropriate barrel.

Each posting contains:

- Document location information
- URL term frequency
- Title term frequency
- Body term frequency

This structure allows the search engine to retrieve document matches without scanning the entire corpus for every query.

---

## Search and Ranking

Boogle uses a field-aware ranking approach inspired by BM25F.

Different document fields are assigned different weights:

| Field | Weight |
|---|---:|
| URL | 2 |
| Title | 6 |
| Body | 1 |

The ranking model also considers document length and term frequency normalization.

Additional parameters:

| Parameter | Value |
|---|---:|
| URL normalization (b) | 0.50 |
| Title normalization (b) | 0.50 |
| Body normalization (b) | 0.75 |
| k1 | 1.2 |

### Query Processing

1. The user submits a search query.
2. The query is tokenized and mapped to lexicon IDs.
3. The corresponding inverted-index postings are retrieved.
4. The engine initially attempts AND-style matching.
5. If no documents match a multi-term query, it retries using OR-style matching.
6. Matching documents are ranked.
7. The highest-ranked results are returned.

The engine uses optimized posting-list traversal, binary-search-based skipping, and a bounded min-heap to retrieve top results efficiently.

---

## Semantic Search

Boogle supports semantic query expansion using pretrained GloVe word embeddings.

Instead of relying exclusively on exact keyword matches, semantic search identifies related terms and expands the original query.

### How It Works

1. Loads 50-dimensional GloVe word vectors.
2. Finds related terms using cosine similarity.
3. Selects up to five neighboring terms per query token.
4. Filters neighbors using a minimum cosine similarity threshold of 0.6.
5. Keeps only terms present in the existing lexicon.
6. Assigns expansion weights based on similarity.
7. Uses the expanded query for retrieval.

### Required Embedding File

The GloVe file is not included in the repository.

Expected location:

```text
docs/glove.6B.50d.txt
```

If embeddings are unavailable, the web server can fall back to keyword-only search.

---

## Autocomplete

Boogle includes an autocomplete system that provides search suggestions as users type.

Suggestions are generated using:

- Vocabulary extracted from document titles and bodies.
- Document frequency information.
- Previously submitted queries.

The system returns up to five suggestions.

The browser-side autocomplete component is written in Rust and compiled to WebAssembly.

It supports:

- Dynamic suggestion retrieval.
- Keyboard navigation.
- Arrow-key selection.
- Escape-key handling.
- Query submission.
- Handling of asynchronous suggestion requests.

---

## Incremental Document Ingestion

Boogle supports adding new documents without rebuilding the entire corpus.

Supported input formats:

- JSON
- JSONL
- TSV
- TXT

The canonical corpus is stored in:

```text
docs/docstemp.tsv
```

Each corpus record contains four tab-separated fields:

```text
document_id    URL    title    body
```

Successfully processed incoming files are moved into:

```text
docs/processed/
```

Invalid files are retained for inspection.

## Web API

The Axum server exposes the following endpoints:

| Method | Endpoint | Description |
|---|---|---|
| GET | `/` | Displays the search interface |
| GET | `/search?q=...` | Searches indexed documents |
| GET | `/suggest?q=...` | Returns autocomplete suggestions |
| GET | `/static/...` | Serves static frontend assets |

The search endpoint supports pagination through an optional `page` parameter.

The implementation currently supports:

- Maximum query length: 200 Unicode characters.
- Pagination range: 1–20.
- Results per page: 10.


## Future Improvements

Potential areas for further development include:

- Improving ranking relevance and query understanding.
- Expanding semantic search capabilities.
- Supporting additional document formats.
- Improving autocomplete relevance.
- Adding search analytics and performance monitoring.
- Enhancing frontend usability.
- Improving indexing performance for larger datasets.
- Expanding automated testing and error handling.


## Contributors

Project contributors and their individual responsibilities will be documented here.
-Hassaan Ali Khoso
-Ali Rehan 
-Aniq Nasir 


## License

No license has currently been specified for this repository. A license should be added by the project owners before external reuse.


**Boogle** — Built with Rust. Designed for efficient and intelligent information retrieval.

