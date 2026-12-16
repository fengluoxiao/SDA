use sda_headphone::{document_from_json, encode, read, Result};
use std::{io::Read, path::Path};
fn run() -> Result<serde_json::Value> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let command = args.first().map(String::as_str).unwrap_or("");
    match command {
        "new"=>{
            let document=sda_headphone::blank_document("My headphones")?;
            if let Some(i)=args.iter().position(|s|s=="--output"){
                let path=args.get(i+1).ok_or("missing output path")?;
                std::fs::write(path,serde_json::to_vec_pretty(&document).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
                Ok(serde_json::json!({"path":path,"profileId":document.profile_id}))
            }else{serde_json::to_value(document).map_err(|e|e.to_string())}
        },
        "import-eq"=>{
            let source=args.get(1).ok_or("missing parameter text")?;let mut bytes=Vec::new();
            std::fs::File::open(source).map_err(|e|e.to_string())?.take(sda_headphone::MAX_BYTES as u64+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
            let name=Path::new(source).file_stem().and_then(|s|s.to_str()).unwrap_or("User EQ");
            let document=sda_headphone::import_equalizer(&bytes,name)?;let bytes=encode(&document)?;
            let i=args.iter().position(|s|s=="--output").ok_or("missing --output")?;let output=args.get(i+1).ok_or("missing output path")?;
            std::fs::write(output,&bytes).map_err(|e|e.to_string())?;Ok(sda_headphone::decode(&bytes)?.inspect())
        },
        "inspect"|"verify"=>{let path=args.get(1).ok_or("missing profile path")?;let p=read(Path::new(path))?;Ok(p.inspect())},
        "build"=>{
            let mut input=Vec::new();
            if args.get(1).is_some_and(|s|s=="-"){std::io::stdin().take(sda_headphone::MAX_BYTES as u64+1).read_to_end(&mut input).map_err(|e|e.to_string())?;}
            else {let path=args.get(1).ok_or("missing JSON input")?;std::fs::File::open(path).map_err(|e|e.to_string())?.take(sda_headphone::MAX_BYTES as u64+1).read_to_end(&mut input).map_err(|e|e.to_string())?;}
            let d=document_from_json(&input)?;let bytes=encode(&d)?;
            let i=args.iter().position(|s|s=="--output").ok_or("missing --output")?;let output=args.get(i+1).ok_or("missing output path")?;
            std::fs::write(output,&bytes).map_err(|e|e.to_string())?;Ok(sda_headphone::decode(&bytes)?.inspect())
        },
        "new-id"=>Ok(serde_json::json!({"profileId":sda_headphone::new_id()?})),
        _=>Err("usage: sdaheadphone new | build <JSON|-> --output <file> | import-eq <TXT> --output <file> | inspect <file> | verify <file> | new-id".into())
    }
}
fn main() {
    match run() {
        Ok(value) => println!("{value}"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
