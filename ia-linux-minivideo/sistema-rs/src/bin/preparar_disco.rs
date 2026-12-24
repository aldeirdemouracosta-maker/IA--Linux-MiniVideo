fn main() {
    std::process::exit(sistema::disco::main(std::env::args().skip(1).collect()));
}
