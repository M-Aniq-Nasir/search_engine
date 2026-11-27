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

    //variables to build the format of the forward_index
    let mut title_id = String;
    let mut url_id = String;
    let mut body_id = String;
    let mut word_in_url = String;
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
            //putting the body words in the lexicon and preparing to put their ids in the forward index.
            for token in tokens{
                manager.insert_if_not_exists(token.as_str());// delete this after using get_or_insert
                body_id += manager.get_or_insert_word(token.as_str()).to_string() ;
                body_id += " ";
            }
            body_id = body_id.trim_end();

            //putting the title words in the lexicon and prepping to put their ids in the forward index. 
            tokens = t.tokenize(&title);
            for token in tokens{
                manager.insert_if_not_exists(token.as_str());// delete this after using get_or_insert
                title_id += manager.get_or_insert_word(token.as_str()).to_string();
                title_id += " ";
            }
            title_id = title_id.trim_end();
            
            //checking the url for words. 
            for c in url.chars() {
            if c.is_ascii_alphabetic() {
                word_in_url.push(c.to_ascii_lowercase());
            } else {
                if !word_in_url.is_empty() {
                    if word_in_url != "www" && word_in_url != "com" && word_in_url != "http" && word_in_url != "https" {
                    manager.insert_if_not_exists(&word_in_url);
                    url_id += manager.get_or_insert_word(&word_in_url).to_string();
                    url_id += " "; 
                    }
                    word_in_url.clear();
                }
            }
            }
            //pushing the last word in
            if !word_in_url.is_empty() && word_in_url != "www" && word_in_url != "com" && word_in_url != "http" && word_in_url != "https"{
                manager.insert_if_not_exists(&word_in_url);
                url_id += manager.get_or_insert_word(&word_in_url).to_string();
            }


        }
        //line number is basically the offset here
        writeln(forward_index_writer , "{}\t{}\t{}\t{}\t{}" , id , line_number , url_id , title_id , body_id  );
        url_id.clear();
        title_id.clear();
        body_id.clear();
        // save lexicon to files it is better to process this whole loop 
        // for the dataset in chunks.
        manager.save_lexicon("src/docs/lexicon.tsv").expect("Failed to save lexicon");

        line_number = line_number+1;

        //pushing all the data to the physical storage to prevent losing large amount of 
        //data or file corruption incase of unexpected program closure. **ADD A TIMER HERE**
        forward_index_writer.flush()?;
        forward_index_writer.get_ref().sync_all()?; 
    }
}