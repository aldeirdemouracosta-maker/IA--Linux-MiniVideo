fn main() {
    std::process::exit(sistema::atualizar::main(std::env::args().skip(1).collect()));
}
