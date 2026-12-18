use std::env;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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
    let shutdown_received = Arc::new(AtomicBool::new(false));
    let backend_shutdown = Arc::clone(&shutdown_received);
    let (service, socket) = tower_lsp::LspService::new(move |client| {
        enaml_lsp::ProtocolServer::with_shutdown_state(
            client,
            Arc::clone(&backend_shutdown),
        )
    });
    tower_lsp::Server::new(stdin, stdout, socket)
        .concurrency_level(4)
        .serve(service)
        .await;
    if shutdown_received.load(std::sync::atomic::Ordering::SeqCst) {
        std::process::exit(0);
    }
    std::process::exit(1);
}
