use std::env;

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [arg] if arg == "--version" || arg == "-V") {
        println!("enaml-lsp {}", enaml_lsp::version());
        return;
    }

    if args.is_empty() {
        let exit_code =
            enaml_lsp::transport::serve(std::io::stdin(), std::io::stdout(), std::io::stderr());
        std::process::exit(exit_code);
    }

    eprintln!("unsupported arguments");
    std::process::exit(2);
}
