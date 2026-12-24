fn main() {
    std::process::exit(sistema::modelos::main(std::env::args().skip(1).collect()));
}
