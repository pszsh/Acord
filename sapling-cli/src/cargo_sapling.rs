fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "sapling") {
        args.remove(0);
    }
    sapling_cli::cli::run(args);
}
