fn main() {
    std::process::exit(sistema::diagnostico::main(std::env::args().skip(1).collect()));
}
