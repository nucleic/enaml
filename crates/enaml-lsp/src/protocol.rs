use lsp_types::{
    InitializeParams, InitializeResult, InitializedParams, ServerCapabilities, ServerInfo,
};

pub const INVALID_REQUEST: i32 = -32600;
pub const SERVER_NOT_INITIALIZED: i32 = -32002;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError {
    pub code: i32,
    pub message: String,
}

impl ProtocolError {
    fn invalid_request(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_REQUEST,
            message: message.into(),
        }
    }

    fn server_not_initialized() -> Self {
        Self {
            code: SERVER_NOT_INITIALIZED,
            message: "Server not initialized".to_string(),
        }
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for ProtocolError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolRequest {
    Initialize,
    Initialized,
    Shutdown,
    Exit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProtocolResponse {
    Initialize(InitializeResult),
    Initialized,
    Shutdown,
    Exit(i32),
    Error(ProtocolError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Lifecycle {
    #[default]
    Created,
    InitializeReceived,
    Initialized,
    ShuttingDown,
    Exited,
}

#[derive(Debug, Clone)]
pub struct ProtocolServer {
    lifecycle: Lifecycle,
}

impl Default for ProtocolServer {
    fn default() -> Self {
        Self {
            lifecycle: Lifecycle::Created,
        }
    }
}

impl ProtocolServer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        _params: InitializeParams,
    ) -> Result<InitializeResult, ProtocolError> {
        match self.lifecycle {
            Lifecycle::Created => {
                self.lifecycle = Lifecycle::InitializeReceived;
                Ok(InitializeResult {
                    capabilities: ServerCapabilities::default(),
                    server_info: Some(ServerInfo {
                        name: "enaml-lsp".to_string(),
                        version: Some(env!("CARGO_PKG_VERSION").to_string()),
                    }),
                })
            }
            Lifecycle::InitializeReceived => Err(ProtocolError::invalid_request(
                "initialize received more than once",
            )),
            Lifecycle::Initialized
            | Lifecycle::ShuttingDown
            | Lifecycle::Exited => Err(ProtocolError::invalid_request(
                "initialize received after initialization",
            )),
        }
    }

    pub fn initialized(
        &mut self,
        _params: InitializedParams,
    ) -> Result<(), ProtocolError> {
        match self.lifecycle {
            Lifecycle::InitializeReceived => {
                self.lifecycle = Lifecycle::Initialized;
                Ok(())
            }
            Lifecycle::Created => Err(ProtocolError::server_not_initialized()),
            Lifecycle::Initialized => Err(ProtocolError::invalid_request(
                "initialized received more than once",
            )),
            Lifecycle::ShuttingDown | Lifecycle::Exited => Err(ProtocolError::invalid_request(
                "initialized received after shutdown",
            )),
        }
    }

    pub fn shutdown(&mut self) -> Result<(), ProtocolError> {
        match self.lifecycle {
            Lifecycle::Initialized => {
                self.lifecycle = Lifecycle::ShuttingDown;
                Ok(())
            }
            Lifecycle::Created | Lifecycle::InitializeReceived => {
                Err(ProtocolError::server_not_initialized())
            }
            Lifecycle::ShuttingDown => Err(ProtocolError::invalid_request(
                "shutdown received more than once",
            )),
            Lifecycle::Exited => Err(ProtocolError::invalid_request(
                "shutdown received after exit",
            )),
        }
    }

    pub fn exit(&mut self) -> i32 {
        let exit_code = if self.lifecycle == Lifecycle::ShuttingDown {
            0
        } else {
            1
        };
        self.lifecycle = Lifecycle::Exited;
        exit_code
    }

    pub fn dispatch(&mut self, request: ProtocolRequest) -> ProtocolResponse {
        match request {
            ProtocolRequest::Initialize => {
                match self.initialize(InitializeParams::default()) {
                    Ok(result) => ProtocolResponse::Initialize(result),
                    Err(error) => ProtocolResponse::Error(error),
                }
            }
            ProtocolRequest::Initialized => {
                match self.initialized(InitializedParams {}) {
                    Ok(_) => ProtocolResponse::Initialized,
                    Err(error) => ProtocolResponse::Error(error),
                }
            }
            ProtocolRequest::Shutdown => match self.shutdown() {
                Ok(_) => ProtocolResponse::Shutdown,
                Err(error) => ProtocolResponse::Error(error),
            },
            ProtocolRequest::Exit => ProtocolResponse::Exit(self.exit()),
        }
    }
}

pub type InProcessProtocolServer = ProtocolServer;

#[cfg(test)]
mod tests {
    use super::{
        Lifecycle, ProtocolRequest, ProtocolResponse, ProtocolServer, SERVER_NOT_INITIALIZED,
    };
    use lsp_types::{InitializeParams, InitializedParams};

    #[test]
    fn successful_handshake_advertises_no_unimplemented_capabilities() {
        let mut server = ProtocolServer::new();

        let result = server.initialize(InitializeParams::default()).unwrap();
        assert_eq!(result.server_info.unwrap().name, "enaml-lsp");
        assert_eq!(result.capabilities, Default::default());

        server.initialized(InitializedParams {}).unwrap();
        assert_eq!(server.lifecycle, Lifecycle::Initialized);
        server.shutdown().unwrap();
        assert_eq!(server.exit(), 0);
    }

    #[test]
    fn scripted_handshake_dispatches_typed_responses() {
        let mut server = ProtocolServer::new();

        assert!(matches!(
            server.dispatch(ProtocolRequest::Initialize),
            ProtocolResponse::Initialize(_)
        ));
        assert_eq!(
            server.dispatch(ProtocolRequest::Initialized),
            ProtocolResponse::Initialized
        );
        assert_eq!(
            server.dispatch(ProtocolRequest::Shutdown),
            ProtocolResponse::Shutdown
        );
        assert_eq!(server.dispatch(ProtocolRequest::Exit), ProtocolResponse::Exit(0));
    }

    #[test]
    fn premature_and_repeated_shutdown_requests_are_rejected() {
        let mut server = ProtocolServer::new();

        let premature = server.shutdown().unwrap_err();
        assert_eq!(premature.code, SERVER_NOT_INITIALIZED);

        server.initialize(InitializeParams::default()).unwrap();
        server.initialized(InitializedParams {}).unwrap();
        server.shutdown().unwrap();

        let repeated = server.shutdown().unwrap_err();
        assert_eq!(repeated.code, super::INVALID_REQUEST);
    }

    #[test]
    fn exit_without_shutdown_returns_failure_code() {
        let mut server = ProtocolServer::new();
        server.initialize(InitializeParams::default()).unwrap();
        server.initialized(InitializedParams {}).unwrap();
        assert_eq!(server.exit(), 1);
    }

    #[test]
    fn repeated_initialize_is_rejected() {
        let mut server = ProtocolServer::new();
        server.initialize(InitializeParams::default()).unwrap();

        let repeated = server.initialize(InitializeParams::default()).unwrap_err();
        assert_eq!(repeated.code, super::INVALID_REQUEST);
    }
}
