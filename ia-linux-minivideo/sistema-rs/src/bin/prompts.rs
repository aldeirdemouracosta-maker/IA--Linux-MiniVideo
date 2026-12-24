fn main() {
    std::process::exit(sistema::prompts::main(std::env::args().skip(1).collect()));
}
