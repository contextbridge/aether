use super::protocol::mcp_transport::{ClientLink, invokes_skills};
use super::state::AcpState;
use agent_client_protocol::util::MatchDispatchFrom;
use agent_client_protocol::v2::schema::{
    AuthStatusRequest, CancelSessionNotification, CloseSessionRequest, InitializeRequest, ListSessionsRequest,
    LoginAuthRequest, LogoutAuthRequest, NewSessionRequest, PromptRequest, ResumeSessionRequest, SessionOptionsRequest,
    SetSessionConfigOptionRequest, SetSessionTitleRequest,
};
use agent_client_protocol::{
    self as acp, Agent, Client, ConnectionTo, Dispatch, HandleDispatchFrom, Handled, JsonRpcResponse, NullRun,
    Responder, v2,
};
use foxfire_acp::aether::{
    GitDiffClosePayload, GitDiffCommandPayload, McpRequest, PromptSearchParams, SessionPreviewParams,
    WorkspaceListParams, WorkspaceMoveParams, WorkspaceStatusPayload,
};
use std::future::Future;
use std::sync::Arc;

pub(crate) fn acp_agent_builder(state: Arc<AcpState>) -> v2::Builder<Agent, impl HandleDispatchFrom<Client>, NullRun> {
    Agent.v2().name("aether-acp").with_handler(AcpHandlers { state, skills: false })
}

struct AcpHandlers {
    state: Arc<AcpState>,
    skills: bool,
}

impl HandleDispatchFrom<Client> for AcpHandlers {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        cx: ConnectionTo<Client>,
    ) -> Result<Handled<Dispatch>, acp::Error> {
        let state = &self.state;
        let matcher = MatchDispatchFrom::new(message, &cx)
            .if_request(async |req: InitializeRequest, responder| {
                self.skills = invokes_skills(&req.capabilities);
                spawn_response(&cx, state, responder, move |state, _| async move { state.initialize(req).await })
            })
            .await
            .if_request(async |req: LoginAuthRequest, responder| {
                spawn_response(&cx, state, responder, move |state, cx| async move { state.login(req, &cx).await })
            })
            .await
            .if_request(async |mut req: NewSessionRequest, responder| {
                let link = ClientLink::new(cx.clone(), std::mem::take(&mut req.mcp_servers), self.skills);
                spawn_response(&cx, state, responder, move |state, _| async move { state.new_session(req, link).await })
            })
            .await
            .if_request(async |req: ListSessionsRequest, responder| {
                spawn_response(&cx, state, responder, move |state, _| async move { state.list_sessions(&req) })
            })
            .await
            .if_request(async |req: SetSessionTitleRequest, responder| {
                spawn_response(&cx, state, responder, move |state, _| async move { state.set_session_title(&req) })
            })
            .await
            .if_request(async |_: AuthStatusRequest, responder| {
                spawn_response(&cx, state, responder, move |state, _| async move { Ok(state.auth_status()) })
            })
            .await
            .if_request(async |req: LogoutAuthRequest, responder| {
                spawn_response(&cx, state, responder, move |state, cx| async move { state.logout(req, &cx).await })
            })
            .await
            .if_request(async |mut req: ResumeSessionRequest, responder| {
                let link = ClientLink::new(cx.clone(), std::mem::take(&mut req.mcp_servers), self.skills);
                spawn_response(
                    &cx,
                    state,
                    responder,
                    move |state, _| async move { state.resume_session(req, link).await },
                )
            })
            .await
            .if_request(async |req: SessionOptionsRequest, responder| {
                spawn_response(&cx, state, responder, move |state, _| async move { state.session_options(req).await })
            })
            .await
            .if_request(async |req: CloseSessionRequest, responder| {
                spawn_response(&cx, state, responder, move |state, _| async move { state.close_session(req).await })
            })
            .await
            .if_request(async |req: PromptRequest, responder| {
                state.route_prompt(req, responder).await;
                Ok(())
            })
            .await
            .if_request(async |req: SetSessionConfigOptionRequest, responder| {
                let state = state.clone();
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
            .await;
        self.handle_extensions(matcher, &cx).await
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "AcpHandlers"
    }
}

impl AcpHandlers {
    async fn handle_extensions(
        &self,
        matcher: MatchDispatchFrom<Client>,
        cx: &ConnectionTo<Client>,
    ) -> Result<Handled<Dispatch>, acp::Error> {
        let state = &self.state;
        matcher
            .if_request(async |req: PromptSearchParams, responder| {
                spawn_response(cx, state, responder, move |state, _| async move { state.search_prompts(&req) })
            })
            .await
            .if_request(async |req: SessionPreviewParams, responder| {
                spawn_response(cx, state, responder, move |state, _| async move { state.session_preview(&req) })
            })
            .await
            .if_request(async |req: WorkspaceListParams, responder| {
                spawn_response(cx, state, responder, move |state, _| async move { state.workspace_list(&req).await })
            })
            .await
            .if_request(async |req: WorkspaceMoveParams, responder| {
                spawn_response(cx, state, responder, move |state, _| async move { state.workspace_move(&req).await })
            })
            .await
            .if_request(async |req: WorkspaceStatusPayload, responder| {
                spawn_response(cx, state, responder, move |state, _| async move { state.workspace_status(&req).await })
            })
            .await
            .if_notification(async |params: GitDiffCommandPayload| {
                state.git_diff(params).await;
                Ok(())
            })
            .await
            .if_notification(async |params: GitDiffClosePayload| {
                state.git_diff_close(&params).await;
                Ok(())
            })
            .await
            .if_notification(async |notification: McpRequest| {
                let _ = state.on_mcp_request(notification).await;
                Ok(())
            })
            .await
            .done()
    }
}

fn spawn_response<T, F, U>(
    cx: &ConnectionTo<Client>,
    state: &Arc<AcpState>,
    responder: Responder<T>,
    handler: F,
) -> Result<(), acp::Error>
where
    T: JsonRpcResponse + Send + 'static,
    F: FnOnce(Arc<AcpState>, ConnectionTo<Client>) -> U,
    U: Future<Output = Result<T, acp::Error>> + Send + 'static,
{
    let future = handler(Arc::clone(state), cx.clone());
    cx.spawn(async move {
        if let Err(e) = responder.respond_with_result(future.await) {
            tracing::warn!("failed to send ACP response: {e:?}");
        }
        Ok(())
    })
}
