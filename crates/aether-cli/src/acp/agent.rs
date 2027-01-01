use super::state::AcpState;
use agent_client_protocol::util::MatchDispatchFrom;
use agent_client_protocol::v2::schema::{
    AuthStatusRequest, CancelSessionNotification, CloseSessionRequest, InitializeRequest, ListSessionsRequest,
    LoginAuthRequest, LogoutAuthRequest, NewSessionRequest, PromptRequest, ResumeSessionRequest,
    SetSessionConfigOptionRequest, SetSessionTitleRequest,
};
use agent_client_protocol::{
    self as acp, Agent, Client, ConnectionTo, Dispatch, HandleDispatchFrom, Handled, NullRun, Responder, v2,
};
use foxfire_acp::aether::{
    McpRequest, PromptSearchParams, SessionPreviewParams, WorkspaceListParams, WorkspaceMoveParams,
};
use std::future::Future;
use std::sync::Arc;

pub(crate) fn acp_agent_builder(state: Arc<AcpState>) -> v2::Builder<Agent, impl HandleDispatchFrom<Client>, NullRun> {
    Agent.v2().name("aether-acp").with_handler(AcpHandlers(state))
}

struct AcpHandlers(Arc<AcpState>);

impl HandleDispatchFrom<Client> for AcpHandlers {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        cx: ConnectionTo<Client>,
    ) -> Result<Handled<Dispatch>, acp::Error> {
        let state = &self.0;
        let requests = Requests { state, cx: &cx };
        MatchDispatchFrom::new(message, &cx)
            .if_request(async |req: InitializeRequest, responder| {
                requests.spawn(responder, async move |state, _| state.initialize(req).await)
            })
            .await
            .if_request(async |req: LoginAuthRequest, responder| {
                requests.spawn(responder, async move |state, cx| state.login(req, &cx).await)
            })
            .await
            .if_request(async |req: NewSessionRequest, responder| {
                requests.spawn(responder, async move |state, cx| state.new_session(req, &cx).await)
            })
            .await
            .if_request(async |req: ListSessionsRequest, responder| {
                requests.spawn(responder, async move |state, _| state.list_sessions(&req))
            })
            .await
            .if_request(async |req: SetSessionTitleRequest, responder| {
                requests.spawn(responder, async move |state, _| state.set_session_title(&req))
            })
            .await
            .if_request(async |_: AuthStatusRequest, responder| {
                requests.spawn(responder, async move |state, _| Ok(state.auth_status()))
            })
            .await
            .if_request(async |req: LogoutAuthRequest, responder| {
                requests.spawn(responder, async move |state, cx| state.logout(req, &cx).await)
            })
            .await
            .if_request(async |req: ResumeSessionRequest, responder| {
                let state = Arc::clone(state);
                let client = cx.clone();
                cx.spawn(async move {
                    state.resume_session(req, &client, responder).await;
                    Ok(())
                })
            })
            .await
            .if_request(async |req: CloseSessionRequest, responder| {
                requests.spawn(responder, async move |state, _| state.close_session(req).await)
            })
            .await
            .if_request(async |req: PromptRequest, responder| {
                state.route_prompt(req, responder).await;
                Ok(())
            })
            .await
            .if_request(async |req: SetSessionConfigOptionRequest, responder| {
                let state = Arc::clone(state);
                cx.spawn(async move {
                    state.set_session_config_option(req, responder).await;
                    Ok(())
                })
            })
            .await
            .if_notification(async |notification: CancelSessionNotification| {
                let _ = state.cancel(notification).await;
                Ok(())
            })
            .await
            .if_request(async |req: PromptSearchParams, responder| {
                requests.spawn(responder, async move |state, _| state.search_prompts(&req))
            })
            .await
            .if_request(async |req: SessionPreviewParams, responder| {
                requests.spawn(responder, async move |state, _| state.session_preview(&req))
            })
            .await
            .if_request(async |req: WorkspaceListParams, responder| {
                requests.spawn(responder, async move |state, _| state.workspace_list(&req).await)
            })
            .await
            .if_request(async |req: WorkspaceMoveParams, responder| {
                requests.spawn(responder, async move |state, _| state.workspace_move(&req).await)
            })
            .await
            .if_notification(async |notification: McpRequest| {
                let _ = state.on_mcp_request(notification).await;
                Ok(())
            })
            .await
            .done()
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "AcpHandlers"
    }
}

struct Requests<'a> {
    state: &'a Arc<AcpState>,
    cx: &'a ConnectionTo<Client>,
}

impl Requests<'_> {
    fn spawn<T: acp::JsonRpcResponse + Send + 'static, U: Future<Output = Result<T, acp::Error>> + Send + 'static>(
        &self,
        responder: Responder<T>,
        handler: impl FnOnce(Arc<AcpState>, ConnectionTo<Client>) -> U,
    ) -> Result<(), acp::Error> {
        let future = handler(self.state.clone(), self.cx.clone());
        self.cx.spawn(async move {
            if let Err(error) = responder.respond_with_result(future.await) {
                tracing::warn!(?error, "failed to send ACP response");
            }
            Ok(())
        })
    }
}
