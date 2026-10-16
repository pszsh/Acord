fn main() {
    sapling_cli::cli::run(std::env::args().skip(1).collect());
}
