use crate::tokenizer;
use std::env;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process;

struct Lexicon {
    word: String,
    id: u32,
}

fn addLexicon(docNum:u32){
    let file = File::open("msmarco-docs.tsv").expect("Failed to open lexicon.tsv");
    let reader = BufReader::new(file);
    let mut docid: string;
    let mut url: string;//lexicon is not used currently.
    let mut title: string;
    let mut body: string;

    let tokens = vec![];

    for(line in reader.lines().take(docNum as usize)){
        let line = line.expect("Failed to read line");
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 4 {
            eprintln!("Invalid line format: {}", line);
            continue;
        }
        docid = parts[0].to_string();
        url = parts[1].to_string();//currently url is not used for lexicon
        title = parts[2].to_string();
        body = parts[3].to_string();
        //url is not used for lexicon
        tokens = tokenizer::tokenize(&body);
        tokens.extend(tokenizer::tokenize(&title));
    }
    tokens.sort();//sort in lexicographical order
    tokens.dedup();//remove duplicates
    writeToFile(tokens, docid);
}



fn writeToFile(tokens: Vec<String>, docid: String){
    let mut file = File::create("tokens.tsv").expect("Failed to create tokens.tsv");
    let mut writer = BufWriter::new(file);
    tokens.iter().for_each(|token| {
        writeln!(writer, "{}\t{}", docid, token).expect("Failed to write to tokens.tsv");
    });
}
