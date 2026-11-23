use crate::tokenizer;
use std::env;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::process;

struct Lexicon {
    word: String,
    id: u32,
}

fn addLexicon(docNum:u32){
    let file = File::open("msmarco-docs.tsv").expect("Failed to open lexicon.tsv");
    let reader = BufReader::new(file);
    let mut title: string;
    let mut body: string;

    let tokens = vec![];
    //
    for(line in reader.lines().take(docNum as usize)){
        let line = line.expect("Failed to read line");
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 4 {
            eprintln!("Invalid line format: {}", line);
            continue;
        }
        title = parts[2].to_string();
        body = parts[3].to_string();
        //url and doc_id is not used for lexicon
        tokens.extend(tokenizer::tokenize(&body));
        tokens.extend(tokenizer::tokenize(&title));
    }
    tokens.sort();//sort in lexicographical order
    tokens.dedup();//remove duplicates
    writeToFile(tokens, docid);
}

fn writeToFile(tokens: Vec<String>, docid: String){
    let path = "lexicon.tsv";
    let mut file: File;
    let max_id : u32;
    if(path.exists()){
        file = File::open(path).expect("Failed to open lexicon.tsv");
        let mut reader = BufReader::new(file);
        max_id = get_last_id(&mut file).expect("Failed to get last ID from lexicon.tsv");
    }
    else{
        file = File::create(path).expect("Failed to create lexicon.tsv");
        max_id = 0;
    }
    let mut writer = BufWriter::new(file);
    let id: u32;
    
    // Write the new tokens to the file with incremented IDs
    for (index, token) in tokens.iter().enumerate() {
        let id = max_id + index as u32 + 1;
        writeln!(writer, "{}\t{}", token, id).expect("Failed to write to lexicon.tsv");
    }
    writer.flush().expect("Failed to flush lexicon.tsv");
}

//get the last id from the lexicon.tsv file
//in this case, the last id is the maximum id in the file
fn get_last_id(file: &mut File) -> io::Result<u32> {
    let file_len = file.seek(SeekFrom::End(0))?;
    if file_len == 0 {
        return Ok(0); // Empty file
    }

    let mut pos = file_len;
    let mut buf = [0u8; 1];
    let mut line_bytes = Vec::new();

    // Walk backward from the end of the file
    while pos > 0 {
        pos -= 1;
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut buf)?;

        if buf[0] == b'\n' {
            // If we haven't collected any characters yet, skip trailing newlines
            if line_bytes.is_empty() {
                continue;
            }
            break; // Found the start of the last line
        }
        line_bytes.push(buf[0]);
    }

    // Reverse the collected bytes since we read them backward
    line_bytes.reverse();

    // Parse the second tab-separated column
    let last_line = String::from_utf8_lossy(&line_bytes);
    let max_id = last_line
        .trim_end_matches('\r') // Handle Windows CRLF line endings
        .split('\t')
        .nth(1)
        .and_then(|id_str| id_str.parse::<u32>().ok())
        .unwrap_or(0);

    Ok(max_id)
}
