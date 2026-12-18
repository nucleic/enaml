use std::env;

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [arg] if arg == "--version" || arg == "-V") {
        println!("enaml-lsp {}", enaml_lsp::version());
        return;
    }

    if args.is_empty() {
        return;
    }

    eprintln!("unsupported arguments");
    std::process::exit(2);
}
