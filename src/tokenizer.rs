use regex::Regex;
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

pub struct Tokenizer {
    pattern: Regex,             // matches words containing letters (including hyphenated/apostrophe terms)
    stopwords: HashSet<String>, // words to exclude from tokens
}

impl Default for Tokenizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Tokenizer {
    pub fn new() -> Self {
        let pattern = Regex::new(r"(?u)[\p{L}]+(?:[-'][\p{L}\p{N}]+)*").unwrap();

        let stopwords: HashSet<String> = [
            "a", "an", "the", "and", "or", "but", "if", "in", "on", "at", "to", "for",
            "of", "with", "by", "from", "as", "is", "am", "are", "was", "were", "be",
            "been", "being", "have", "has", "had", "do", "does", "did", "it", "its",
            "this", "that", "these", "those", "he", "she", "they", "we", "you", "i",
        ]
        .into_iter()
        .map(str::to_lowercase)
        .collect();

        Self {
            pattern,
            stopwords,
        }
    }

    pub fn tokenize(&self, text: &str) -> Vec<String> {
        let normalized: String = text.nfc().collect();
        let mut tokens = Vec::with_capacity(normalized.len() / 8);

        for matched in self.pattern.find_iter(&normalized) {
            let token = matched.as_str().to_lowercase();

            // Preserve hyphenated terms with at least 2 letters and index valid parts.
            if token.contains('-') {
                if Self::has_min_letters(&token, 2) {
                    tokens.push(token.clone());
                }

                for part in token.split('-') {
                    if Self::is_valid_word(part, &self.stopwords) {
                        tokens.push(part.to_string());
                    }
                }
            } else if Self::is_valid_word(&token, &self.stopwords) {
                tokens.push(token);
            }
        }

        tokens
    }

    fn has_min_letters(text: &str, min_letters: usize) -> bool {
        text.chars()
            .filter(|c| c.is_alphabetic())
            .take(min_letters)
            .count()
            >= min_letters
    }

    fn is_valid_word(word: &str, stopwords: &HashSet<String>) -> bool {
        !word.is_empty()
            && Self::has_min_letters(word, 2)
            && !word
                .chars()
                .all(|c| c.is_numeric() || matches!(c, '^' | '+' | '-' | '.' | ',' | '×' | 'x'))
            && !stopwords.contains(word)
    }
}