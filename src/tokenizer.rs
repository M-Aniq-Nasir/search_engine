use regex::Regex;
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

pub struct Tokenizer {
    pattern: Regex,             // matches words containing letters (including hyphenated/apostrophe terms)
    stopwords: HashSet<String>, // words to exclude from tokens
}

impl Tokenizer {
    pub fn new() -> Self {
        let pattern = Regex::new(
            r"(?u)[\p{L}]+(?:[-'][\p{L}\p{N}]+)*"
        ).unwrap();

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
        let mut tokens = Vec::new();

        for matched in self.pattern.find_iter(&normalized) {
            let token = matched.as_str().to_lowercase();

            // Preserve hyphenated terms with at least 2 letters and index valid parts.
            if token.contains('-') {
                if Self::has_min_letters(&token, 2) {
                    tokens.push(token.clone());
                }

                for part in token.split('-') {
                    self.add_word(part, &mut tokens);
                }

                continue;
            }

            self.add_word(&token, &mut tokens);
        }

        tokens
    }

    fn has_min_letters(text: &str, min_letters: usize) -> bool {
        text.chars().filter(|c| c.is_alphabetic()).count() >= min_letters
    }

    fn add_word(&self, word: &str, tokens: &mut Vec<String>) {
        if word.is_empty()
            || !Self::has_min_letters(word, 2)
            || word.chars().all(|c| c.is_numeric() || matches!(c, '^' | '+' | '-' | '.' | ',' | '×' | 'x'))
            || self.stopwords.contains(word)
        {
            return;
        }

        tokens.push(word.to_string());
    }
}