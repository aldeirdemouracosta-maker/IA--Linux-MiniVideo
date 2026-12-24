fn main() {
    std::process::exit(sistema::audit::main(std::env::args().skip(1).collect()));
}
