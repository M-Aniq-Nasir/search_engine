
use regex::Regex;
use rust_stemmers::{Algorithm, Stemmer};
use unicode_normalization::UnicodeNormalization;

pub struct Tokenizer {
    pattern: Regex,//for pattern matching of words, numbers, and scientific notation
    stemmer: Stemmer,//for stemming English words only
}

impl Tokenizer {
    pub fn new() -> Self {
        let pattern = Regex::new(
            r"(?u)(?:\d+(?:[.,]\d+)?(?:\s*[×x]\s*10(?:\^[+-]?\d+|[⁰¹²³⁴⁵⁶⁷⁸⁹]+)|\^[+-]?\d+)?|[\p{L}\p{N}]+(?:[-'][\p{L}\p{N}]+)*|[⁰¹²³⁴⁵⁶⁷⁸⁹]+)"
        ).unwrap();

        Self {
            pattern,
            stemmer: Stemmer::create(Algorithm::English),
        }
    }

    pub fn tokenize(&self, text: &str) -> Vec<String> {
        let normalized: String = text.nfc().collect();
        let mut tokens = Vec::new();

        for matched in self.pattern.find_iter(&normalized) {
            let token = matched.as_str().to_lowercase();

            // Normalize scientific notation.
            if token.chars().any(|c| c.is_ascii_digit())
                && (token.contains('x') || token.contains('×'))
            {
                let number = token
                    .split_whitespace()
                    .collect::<String>()
                    .replace('×', "x");

                tokens.push(number);
                continue;
            }

            // Preserve hyphenated terms and index their components.
            if token.contains('-') {
                tokens.push(token.clone());

                for part in token.split('-') {
                    self.add_word(part, &mut tokens);
                }

                continue;
            }

            self.add_word(&token, &mut tokens);
        }

        tokens
    }

    fn add_word(&self, word: &str, tokens: &mut Vec<String>) {
        if word.is_empty() {
            return;
        }

        // Stem ordinary English words only.
        if word.chars().all(|c| c.is_ascii_alphabetic()) {
            if word.len() > 2 {
                tokens.push(self.stemmer.stem(word).to_string());
            } else {
                tokens.push(word.to_string());
            }
        } else {
            // Preserve numbers, Unicode terms and scientific notation.
            tokens.push(word.to_string());
        }
    }


}
