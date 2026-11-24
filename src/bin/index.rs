use crate::lexicon_manager::LexiconManager;
use crate::tokenizer::Tokenizer;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;


fn main(){
    let path = Path::new("docs/docstemp.tsv");
    let manager = LexiconManager::new();
    manager.load_from_file("docs/lexicon.tsv").expect("Failed to load lexicon");
    let t = crate::tokenizer::Tokenizer::new();
    let file = std::fs::File::open("docs.tsv").expect("Failed to open file");
    let reader = std::io::BufReader::new(file);
    let id: String;
    let url: String;
    let title: String;
    let body: String;
    for line in reader.lines() {
        let line = line.expect("Failed to read line");
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 4 {
            id = parts[0].to_string();
            url = parts[1].to_string();
            title = parts[2].to_string();
            body = parts[3].to_string();
            doc = crate::document::Document::new(id, url, title, body);
            println!("Document ID: {}", doc.get_id());
            println!("URL: {}", doc.get_url());
            println!("Title: {}", doc.get_title());
            println!("Body: {}", doc.get_body());
            let tokens = t.tokenize(&doc.get_body());
            println!("Tokens: {:?}", tokens);
        }
    }
}