use search_engine::lexicon_manager::LexiconManager;
use search_engine::tokenizer::Tokenizer;
use std::io::{BufRead};
use std::path::Path;

// this is the main file for lexicon, forward index and inverteds index.
fn main(){
    //set the default path for dataset file
    let path = Path::new("src/docs/docstemp.tsv");
    // create a lexicon manager
    let mut manager = LexiconManager::new();
    //first load lexicon from file
    manager.load_from_file("src/docs/lexicon.tsv").expect("Failed to load lexicon");
    //initialize tokenizer to tokenize the documents
    let t = Tokenizer::new();
    //open the main dataset file.
    let file = std::fs::File::open(path).expect("Failed to open file");

    //create a buffered reader for the file
    let reader = std::io::BufReader::new(file);
    // defining variables.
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

    //iterate each line for extracting tokens from title and body currently.
    for line in reader.lines() {
        let line = line.expect("Failed to read line");
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 4 {
            id = parts[0].to_string();
            url = parts[1].to_string();
            title = parts[2].to_string();
            body = parts[3].to_string();
            //tokenize body
            tokens = t.tokenize(&body);
            //tokenize body
            tokens.extend(t.tokenize(&title));
            for token in tokens{
                manager.insert_if_not_exists(token.as_str());// delete this after using get_or_insert
                // use get_or_insert to insert the token into the lexicon if it doesn't exist 
                // use the id you get for creating forward Index and inverted index
            }
        }

        // save lexicon to files it is better to process this whole loop 
        // for the dataset in chunks.
        manager.save_lexicon("src/docs/lexicon.tsv").expect("Failed to save lexicon");
        line_number = line_number+1;

        //pushing all the data to the physical storage to prevent losing large amount of 
        //data or file corruption incase of unexpected program closure.
        forward_index_writer.flush()?;
        forward_index_writer.get_ref().sync_all()?; 
    }
}