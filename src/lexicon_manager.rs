use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

//contains all lexicon management code
pub struct LexiconManager {
    lexicon: HashMap<String, u32>,
    max_id: u32,
}

impl LexiconManager {
    pub fn new() -> Self {
        LexiconManager {
            lexicon: HashMap::new(),
            max_id: 0,
        }
    }

    // load lexicon from a file. If file doesnt exist, create it and also update max_id
    pub fn load_from_file(&mut self, file_path: &str) -> io::Result<()> {
        
        let file = Self::open_or_create_lexicon(file_path)?;
        let reader = BufReader::new(file);

        // read each line from the file and split it into word and id, then insert it into the lexicon
        for line in reader.lines() {
            let line = line?;
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 2 {
                let word = parts[0].to_string();
                let id = parts[1].parse::<u32>().unwrap_or(0);
                self.max_id = self.max_id.max(id);
                self.lexicon.insert(word, id);
            }
        }
        Ok(())
    }

    //insert the word if it does not exist in lexicon and increment max_id
    pub fn insert_if_not_exists(&mut self,word: &str){
        if !self.lexicon.contains_key(word) {
            self.max_id += 1;
            self.lexicon.insert(word.to_string(), self.max_id);
        }
    }

    //save lexicon to a file.
    fn save_to_file(&self, file_path: &str) -> io::Result<()> {
        let file = Self::open_or_create_lexicon(file_path)?;
        let mut writer = BufWriter::new(file);

        // save all words and their ids to file in format word\tid\n
        for (word, id) in &self.lexicon {
            writeln!(writer, "{}\t{}", word, id)?;
        }

        Ok(())
    }

    //saves the lexicon to a file by first saving it to temp file
    //then renaming the temp file to the original file.
    //this is done to make all lexicons do not get erased in case of a crash during saving.
    pub fn save_lexicon(&self, file_path: &str) -> io::Result<()> {
        let temp_path = Self::add_suffix_to_stem(file_path, "_temp");
        let file = Self::open_or_create_lexicon(temp_path.to_str().unwrap_or(""))?;
        drop(file);

        self.save_to_file(temp_path.to_str().unwrap_or(""))?;
        Self::rename_file(&temp_path, Path::new(file_path))?;
        Ok(())
    }

    //open or create a file for lexicon-Helper function 
    fn open_or_create_lexicon(path: &str) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(path)
    }

    //get the id of the word from lexicon if it exists, Otherwise insert it
    // and return the id.
    pub fn get_or_insert_word(&mut self, word: &str) -> u32 {
        if let Some(&id) = self.lexicon.get(word) {
            id
        } else {
            self.max_id += 1;
            self.lexicon.insert(word.to_string(), self.max_id);
            self.max_id
        }
    }

    // helper function for adding a suffix to file stem.
    // this is used to create a temp file
    fn add_suffix_to_stem(file_path: &str, suffix: &str) -> PathBuf {
        let path = Path::new(file_path);

        // Get the file stem (name without extension) and append the suffix
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        // Get the extension if it exists
        let new_name = match path.extension().and_then(|e| e.to_str()) {
            Some(ext) => format!("{stem}{suffix}.{ext}"),
            None => format!("{stem}{suffix}"),
        };
        // Join the new name with the parent directory if it exists, otherwise just return the new name
        match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(new_name),
            _ => PathBuf::from(new_name),
        }
    }

    //rename the temp file to the original file. If the original file exists, rename it to a backup file first.
    // this is done to make sure that the original file is not lost in case of a crash during renaming.
    fn rename_file(temp_path: &Path, original_path: &Path) -> io::Result<()> {
        if temp_path.exists() {
            if original_path.exists() {
                let backup_path = Self::add_suffix_to_stem(original_path.to_str().unwrap_or(""), "_backup");
                if backup_path.exists() {
                    std::fs::remove_file(&backup_path)?;
                }
                std::fs::rename(original_path, backup_path)?;
            }
            std::fs::rename(temp_path, original_path)?;
        }
        Ok(())
    }
}