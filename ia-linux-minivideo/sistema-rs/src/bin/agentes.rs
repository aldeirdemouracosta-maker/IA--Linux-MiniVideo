fn main() {
    std::process::exit(sistema::agentes_cli::main(std::env::args().skip(1).collect()));
}
