use std::env;

#[tokio::main]
async fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [arg] if arg == "--version" || arg == "-V") {
        println!("enaml-lsp {}", enaml_lsp::version());
        return;
    }
    if !args.is_empty() {
        eprintln!("unsupported arguments");
        std::process::exit(2);
    }

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = tower_lsp::LspService::new(enaml_lsp::ProtocolServer::new);
    tower_lsp::Server::new(stdin, stdout, socket)
        .concurrency_level(4)
        .serve(service)
        .await;
}
