# Boogle web UI

```
src/
  lib.rs            now also declares searcher, suggest, pages
  searcher.rs       engine, moved out of bin/search.rs
  suggest.rs        autocomplete
  pages.rs          HTML
  bin/search.rs     CLI, now uses searcher
  bin/server.rs     web server
autocomplete-wasm/  browser-side autocomplete
static/             style.css, pkg/ (generated)
```

Run from the repo root:
```sh
cargo run --release --bin inverted_index   # once: creates docs/corpus_stats.tsv
cargo install wasm-pack
wasm-pack build autocomplete-wasm --target web --out-dir ../static/pkg
cargo run --release --bin server           # http://127.0.0.1:3000
```
Before going public, raise `MIN_QUERY_COUNT` in `src/suggest.rs`.
