use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

pub struct LexiconManager {
    lexicon: HashMap<Box<str>, u32>,
    id_to_word: Vec<Box<str>>,
    max_id: u32,
}

impl Default for LexiconManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LexiconManager {
    pub fn new() -> Self {
        LexiconManager {
            lexicon: HashMap::new(),
            id_to_word: vec![Box::from("")], // Index 0 unused; IDs start at 1
            max_id: 0,
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        let mut id_to_word = Vec::with_capacity(cap + 1);
        id_to_word.push(Box::from(""));
        LexiconManager {
            lexicon: HashMap::with_capacity(cap),
            id_to_word,
            max_id: 0,
        }
    }

    pub fn load_from_file<P: AsRef<Path>>(&mut self, file_path: P) -> io::Result<()> {
        let path = file_path.as_ref();
        let file = Self::open_or_create_lexicon(path)?;

        if let Ok(meta) = file.metadata() {
            let est_entries = (meta.len() / 16) as usize;
            if est_entries > 0 {
                self.lexicon.reserve(est_entries);
                self.id_to_word.reserve(est_entries + 1);
            }
        }

        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut line = String::new();

        while reader.read_line(&mut line)? > 0 {
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if let Some((word, id_str)) = trimmed.split_once('\t') {
                if !word.is_empty() {
                    if let Ok(id) = id_str.trim().parse::<u32>() {
                        if id > 0 {
                            self.max_id = self.max_id.max(id);
                            let idx = id as usize;
                            if self.id_to_word.len() <= idx {
                                self.id_to_word.resize_with(idx + 1, || Box::from(""));
                            }
                            let boxed: Box<str> = Box::from(word);
                            self.id_to_word[idx] = boxed.clone();
                            self.lexicon.insert(boxed, id);
                        }
                    }
                }
            }
            line.clear();
        }

        Ok(())
    }

    pub fn insert_if_not_exists(&mut self, word: &str) {
        let _ = self.get_or_insert_word(word);
    }

    fn save_to_file(&self, file_path: &Path) -> io::Result<()> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(file_path)?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);

        for (word, id) in &self.lexicon {
            writeln!(writer, "{}\t{}", word, id)?;
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        Ok(())
    }

    pub fn save_lexicon<P: AsRef<Path>>(&self, file_path: P) -> io::Result<()> {
        let path = file_path.as_ref();
        let temp_path = Self::add_suffix_to_stem(path, "_temp");
        self.save_to_file(&temp_path)?;
        Self::rename_file(&temp_path, path)?;
        Ok(())
    }

    fn open_or_create_lexicon(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(path)
    }

    pub fn get_or_insert_word(&mut self, word: &str) -> u32 {
        if let Some(&id) = self.lexicon.get(word) {
            return id;
        }

        self.max_id += 1;
        let new_id = self.max_id;
        let idx = new_id as usize;
        let boxed: Box<str> = Box::from(word);

        if self.id_to_word.len() <= idx {
            self.id_to_word.resize_with(idx + 1, || Box::from(""));
        }
        self.id_to_word[idx] = boxed.clone();
        self.lexicon.insert(boxed, new_id);
        new_id
    }

    pub fn get_word_id(&self, word: &str) -> Option<u32> {
        self.lexicon.get(word).copied()
    }

    pub fn get_word(&self, id: u32) -> Option<&str> {
        self.id_to_word
            .get(id as usize)
            .filter(|s| !s.is_empty())
            .map(|s| s.as_ref())
    }

    fn add_suffix_to_stem(file_path: &Path, suffix: &str) -> PathBuf {
        let stem = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let new_name = match file_path.extension().and_then(|e| e.to_str()) {
            Some(ext) => format!("{stem}{suffix}.{ext}"),
            None => format!("{stem}{suffix}"),
        };
        match file_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(new_name),
            _ => PathBuf::from(new_name),
        }
    }

    fn rename_file(temp_path: &Path, original_path: &Path) -> io::Result<()> {
        if temp_path.exists() {
            if original_path.exists() {
                let backup_path = Self::add_suffix_to_stem(original_path, "_backup");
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