use search_engine::lexicon_manager::LexiconManager;
use search_engine::tokenizer::Tokenizer;
use std::io::{BufRead};
use std::path::Path;


fn main(){
    let path = Path::new("src/docs/docstemp.tsv");
    let mut manager = LexiconManager::new();
    manager.load_from_file("src/docs/lexicon.tsv").expect("Failed to load lexicon");
    let t = Tokenizer::new();
    let file = std::fs::File::open(path).expect("Failed to open file");
    let reader = std::io::BufReader::new(file);
    let mut id: String;
    let mut url: String;
    let mut title: String;
    let mut body: String;
    let mut tokens: Vec<String>;
    //opening the forward index file or creating it if it does not exist. 
    let forward_index = OpenOptions::new().append(true).create(true).open("src/docs/forward_index.tsv")?;
    let mut forward_index_writer = BufWriter::new(forward_index);

    //To keep track of how many lines we have traversed and record offsets for the documents in terms of line number.
    let mut line_number = 1;
    for line in reader.lines() {
        let line = line.expect("Failed to read line");
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 4 {
            id = parts[0].to_string();
            url = parts[1].to_string();
            title = parts[2].to_string();
            body = parts[3].to_string();
            tokens = t.tokenize(&body);
            tokens.extend(t.tokenize(&title));
            for token in tokens{
                manager.insert_if_not_exists(token.as_str());
            }
        }
        manager.save_lexicon("src/docs/lexicon.tsv").expect("Failed to save lexicon");
        line_number = line_number+1;

        //pushing all the data to the physical storage to prevent losing large amount of 
        //data or file corruption incase of unexpected program closure.
        forward_index_writer.flush()?;
        forward_index_writer.get_ref().sync_all()?; 
    }
}