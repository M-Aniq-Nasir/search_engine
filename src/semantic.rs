use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};

/// Pre-trained word embeddings (GloVe format) and "which words mean the same thing?" lookup.
///
/// Every word is a list of numbers (a vector). Words used in similar contexts get
/// similar vectors, so cosine similarity between two vectors measures similarity in meaning.
pub struct SemanticSearch {
    words: Vec<String>,
    vectors: Vec<f32>,             // all vectors in one flat list, each scaled to length 1
    dim: usize,                    // numbers per word (50 for glove.6B.50d)
    index: HashMap<String, usize>, // word -> position in `words`
}

impl SemanticSearch {
    /// Loads up to `max_words` lines of a GloVe file ("word v1 v2 ... vN").
    /// GloVe files are sorted by frequency, so the first 50_000 are the common words.
    pub fn load(path: &str, max_words: usize) -> io::Result<Self> {
        let reader = BufReader::new(File::open(path)?);
        let mut words: Vec<String> = Vec::new();
        let mut vectors: Vec<f32> = Vec::new();
        let mut index = HashMap::new();
        let mut dim = 0;

        for line in reader.lines() {
            if words.len() >= max_words {
                break;
            }
            let line = line?;
            let mut parts = line.split(' ');
            let word = match parts.next() {
                Some(w) if !w.is_empty() => w,
                _ => continue,
            };
            let mut vec: Vec<f32> = parts.filter_map(|x| x.parse::<f32>().ok()).collect();
            if vec.is_empty() {
                continue;
            }
            if dim == 0 {
                dim = vec.len();
            }
            if vec.len() != dim {
                continue; // malformed line
            }
            // Scale to length 1: cosine similarity then becomes a plain dot product.
            let norm = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm == 0.0 {
                continue;
            }
            for x in vec.iter_mut() {
                *x /= norm;
            }
            index.insert(word.to_string(), words.len());
            words.push(word.to_string());
            vectors.extend_from_slice(&vec);
        }
        Ok(SemanticSearch { words, vectors, dim, index })
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    fn vector(&self, i: usize) -> &[f32] {
        &self.vectors[i * self.dim..(i + 1) * self.dim]
    }

    /// The `k` words most similar to `word` (similarity >= `min_sim`), best first.
    /// `accept` lets the caller keep only words that exist in its own lexicon.
    pub fn similar<F: Fn(&str) -> bool>(
        &self,
        word: &str,
        k: usize,
        min_sim: f32,
        accept: F,
    ) -> Vec<(String, f32)> {
        let target = match self.index.get(word) {
            Some(&i) => i,
            None => return Vec::new(), // unknown word: nothing to expand
        };
        let t = self.vector(target);
        let mut scored: Vec<(usize, f32)> = Vec::new();
        for i in 0..self.words.len() {
            if i == target {
                continue;
            }
            let sim: f32 = t.iter().zip(self.vector(i)).map(|(a, b)| a * b).sum();
            if sim >= min_sim && accept(&self.words[i]) {
                scored.push((i, sim));
            }
        }
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        scored.truncate(k);
        scored.into_iter().map(|(i, s)| (self.words[i].clone(), s)).collect()
    }
}
