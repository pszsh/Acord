use std::io::Read;

fn main() {
    let folder = std::env::args().nth(1).expect("the host is given the document's folder");
    let mut source = String::new();
    std::io::stdin().read_to_string(&mut source).expect("the host reads its document");
    match acord_compiler::answered(&folder, &source) {
        Ok(answer) => println!("{answer}"),
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    }
}
