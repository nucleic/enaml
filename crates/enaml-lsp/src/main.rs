use std::env;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn supported_server_arguments(arguments: &[String]) -> bool {
    arguments.is_empty() || matches!(arguments, [argument] if argument == "--stdio")
}

#[tokio::main]
async fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [arg] if arg == "--version" || arg == "-V") {
        println!("enaml-lsp {}", enaml_lsp::version());
        return;
    }
    if !supported_server_arguments(&args) {
        eprintln!("unsupported arguments");
        std::process::exit(2);
    }

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let shutdown_received = Arc::new(AtomicBool::new(false));
    let backend_shutdown = Arc::clone(&shutdown_received);
    let (service, socket) = tower_lsp::LspService::new(move |client| {
        enaml_lsp::ProtocolServer::with_shutdown_state(client, Arc::clone(&backend_shutdown))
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

#[cfg(test)]
mod tests {
    use super::supported_server_arguments;

    #[test]
    fn accepts_vscode_languageclient_stdio_argument() {
        assert!(supported_server_arguments(&[]));
        assert!(supported_server_arguments(&["--stdio".to_string()]));
        assert!(!supported_server_arguments(&["--unexpected".to_string()]));
        assert!(!supported_server_arguments(&[
            "--stdio".to_string(),
            "--unexpected".to_string()
        ]));
    }
}
