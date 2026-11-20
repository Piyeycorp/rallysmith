//! Answer discovery probes before the SDK chooses a stdio session lifecycle.

use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        ClientJsonRpcMessage, ClientRequest, DiscoverResult, GetMeta, ProtocolVersion,
        RequestMetaObject, ServerJsonRpcMessage, ServerResult,
    },
    transport::{Transport, async_rw::AsyncRwTransport},
};

pub(super) fn transport<S: ServerHandler>(server: &S) -> impl Transport<RoleServer> + use<S> {
    let (reader, writer) = super::mcp_diagnostics::stdio();
    DiscoveryTransport {
        inner: AsyncRwTransport::new_server(reader, writer),
        discovery: Some(DiscoverResult::from_server_info(
            server.supported_protocol_versions().into_owned(),
            server.get_info(),
        )),
    }
}

struct DiscoveryTransport<T> {
    inner: T,
    discovery: Option<DiscoverResult>,
}

impl<T: Transport<RoleServer>> Transport<RoleServer> for DiscoveryTransport<T> {
    type Error = T::Error;

    fn send(
        &mut self,
        message: ServerJsonRpcMessage,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.inner.send(message)
    }

    async fn receive(&mut self) -> Option<ClientJsonRpcMessage> {
        // A client may probe and then initialize, or send its first inline request.
        // RMCP selects the lifecycle from the first message it sees.
        while let Some(discovery) = &self.discovery {
            let message = self.inner.receive().await?;
            if let ClientJsonRpcMessage::Request(request) = &message {
                match &request.request {
                    ClientRequest::DiscoverRequest(_) => {
                        let id = request.id.clone();
                        let response = match discover(discovery, request.request.get_meta()) {
                            Ok(result) => ServerJsonRpcMessage::response(result, id),
                            Err(error) => ServerJsonRpcMessage::error(error, Some(id)),
                        };
                        self.inner.send(response).await.ok()?;
                        continue;
                    }
                    ClientRequest::PingRequest(_) => return Some(message),
                    _ => {}
                }
            }
            self.discovery = None;
            return Some(message);
        }
        self.inner.receive().await
    }

    fn close(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.inner.close()
    }
}

fn discover(
    discovery: &DiscoverResult,
    meta: &RequestMetaObject,
) -> Result<ServerResult, ErrorData> {
    let missing = meta.missing_required_keys(&ProtocolVersion::V_2026_07_28);
    if !missing.is_empty() {
        return Err(ErrorData::invalid_params(
            format!(
                "request _meta is missing or has malformed required fields: {}",
                missing.join(", ")
            ),
            None,
        ));
    }
    if let Some(version) = meta.protocol_version()
        && !discovery.supported_versions.contains(&version)
    {
        return Err(ErrorData::unsupported_protocol_version(
            version,
            &discovery.supported_versions,
        ));
    }
    Ok(ServerResult::DiscoverResult(discovery.clone()))
}
