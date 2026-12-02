use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

// Contains all lexicon management code.
pub struct LexiconManager {
    lexicon: HashMap<String, u32>,
    id_to_word: Vec<String>,
    max_id: u32,
}

impl LexiconManager {
    pub fn new() -> Self {
        LexiconManager {
            lexicon: HashMap::new(),
            id_to_word: vec![String::new()], // Index 0 unused; IDs start at 1
            max_id: 0,
        }
    }

    // Load lexicon from a file. If the file doesn't exist, create it and update max_id.
    pub fn load_from_file(&mut self, file_path: &str) -> io::Result<()> {
        let file = Self::open_or_create_lexicon(file_path)?;
        let reader = BufReader::new(file);

        for line in reader.lines() {
            let line = line?;
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 2 {
                let word = parts[0];
                if word.is_empty() || word.contains('\n') || word.contains('\r') {
                    continue;
                }
                let id = match parts[1].trim().parse::<u32>() {
                    Ok(n) if n > 0 => n,
                    _ => continue, // Skip malformed or zero IDs instead of colliding on 0
                };

                self.max_id = self.max_id.max(id);
                if self.id_to_word.len() <= id as usize {
                    self.id_to_word.resize(id as usize + 1, String::new());
                }
                self.id_to_word[id as usize] = word.to_string();
                self.lexicon.insert(word.to_string(), id);
            }
        }
        Ok(())
    }

    // Insert the word if it does not exist in the lexicon and increment max_id.
    pub fn insert_if_not_exists(&mut self, word: &str) {
        let _ = self.get_or_insert_word(word);
    }

    // Write all words and their IDs to a specific file path in `word\tid\n` format.
    fn save_to_file(&self, file_path: &str) -> io::Result<()> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(file_path)?;
        let mut writer = BufWriter::new(file);

        for (word, id) in &self.lexicon {
            writeln!(writer, "{}\t{}", word, id)?;
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        Ok(())
    }

    // Save the lexicon safely by writing to a temp file, rotating backup if present,
    // and renaming the temp file over the target file.
    pub fn save_lexicon(&self, file_path: &str) -> io::Result<()> {
        let temp_path = Self::add_suffix_to_stem(file_path, "_temp");
        self.save_to_file(temp_path.to_str().unwrap_or(""))?;
        Self::rename_file(&temp_path, Path::new(file_path))?;
        Ok(())
    }

    // Open or create a file for reading/writing.
    fn open_or_create_lexicon(path: &str) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(path)
    }

    // Get the ID of the word from the lexicon if it exists; otherwise insert it and return the ID.
    pub fn get_or_insert_word(&mut self, word: &str) -> u32 {
        match self.lexicon.entry(word.to_string()) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                self.max_id += 1;
                let new_id = self.max_id;
                entry.insert(new_id);
                if self.id_to_word.len() <= new_id as usize {
                    self.id_to_word.resize(new_id as usize + 1, String::new());
                }
                self.id_to_word[new_id as usize] = word.to_string();
                new_id
            }
        }
    }

    // Look up a word by its ID in O(1) time.
    pub fn get_word(&self, id: u32) -> Option<&str> {
        self.id_to_word
            .get(id as usize)
            .filter(|s| !s.is_empty())
            .map(|s| s.as_str())
    }

    // Helper function for adding a suffix before the file extension.
    fn add_suffix_to_stem(file_path: &str, suffix: &str) -> PathBuf {
        let path = Path::new(file_path);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let new_name = match path.extension().and_then(|e| e.to_str()) {
            Some(ext) => format!("{stem}{suffix}.{ext}"),
            None => format!("{stem}{suffix}"),
        };
        match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(new_name),
            _ => PathBuf::from(new_name),
        }
    }

    // Rotate existing file to `_backup` and move `temp_path` into `original_path`.
    fn rename_file(temp_path: &Path, original_path: &Path) -> io::Result<()> {
        if temp_path.exists() {
            if original_path.exists() {
                let backup_path = Self::add_suffix_to_stem(
                    original_path.to_str().unwrap_or(""),
                    "_backup",
                );
                if backup_path.exists() {
                    fs::remove_file(&backup_path)?;
                }
                fs::rename(original_path, &backup_path)?;
            }
            fs::rename(temp_path, original_path)?;
        }
        Ok(())
    }
}