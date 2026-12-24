fn main() {
    std::process::exit(sistema::wifi::main(std::env::args().skip(1).collect()));
}
