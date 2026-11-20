//! Project-scoped stdio routing for owner-registered native Desktop chats.
use super::*;
use rmcp::{
    RoleServer, ServerHandler,
    handler::server::tool::{InputResponses, RequestState, ToolCallContext},
    model::{CallToolRequestParams, CallToolResponse, RequestMetaObject},
    service::RequestContext,
    tool_handler,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

const REGISTRY: &str = "CREATE TABLE IF NOT EXISTS desktop_chat_bindings (
    binding_id TEXT PRIMARY KEY REFERENCES chat_bindings(binding_id) ON DELETE CASCADE,
    host_identity TEXT NOT NULL
)";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateTeamInput {
    /// Approved project display name.
    project: String,
    setup: team_setup::JoinedSetup,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct JoinTeamInput {
    code: String,
    setup: team_setup::JoinedSetup,
}

pub(super) fn register_host_identity(
    tx: &Transaction<'_>,
    binding: &str,
    host: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO desktop_chat_bindings VALUES (?1,?2)",
        params![binding, host],
    )?;
    Ok(())
}

pub(crate) fn workspace(path: &str) -> Result<String, Failure> {
    let path = Path::new(path).canonicalize()?;
    if !path.is_dir() {
        return Err("workspace must be an existing directory".into());
    }
    path.into_os_string()
        .into_string()
        .map_err(|_| "workspace must be Unicode".into())
}

fn desktop_client_name(context: &RequestContext<RoleServer>) -> Option<String> {
    // Keep the negotiated identity on initialized sessions. Newer MCP clients
    // can open a stateless connection and carry identity with each request.
    if let Some(peer) = context.peer.peer_info() {
        return Some(peer.client_info.name.clone());
    }
    context.meta.client_info().map(|info| info.name)
}

pub(crate) fn is_claude_review_client(context: &RequestContext<RoleServer>) -> bool {
    desktop_client_name(context).as_deref() == Some("claude-code")
}

fn advertises_forms(context: &RequestContext<RoleServer>) -> bool {
    let capabilities = if let Some(peer) = context.peer.peer_info() {
        Some(peer.capabilities.clone())
    } else {
        context.meta.client_capabilities()
    };
    capabilities
        .and_then(|c| c.elicitation)
        .is_some_and(|c| c.form.is_some() || c.url.is_none())
}

#[derive(Clone)]
pub(crate) struct DesktopJoin {
    provider: String,
    cwd: String,
    claude_session: Option<String>,
}

impl DesktopJoin {
    pub(crate) fn new(provider: &str, cwd: &str) -> Result<Self, Failure> {
        if !matches!(provider, "codex" | "claude") {
            return Err("invalid desktop provider".into());
        }
        Ok(Self {
            provider: provider.into(),
            cwd: workspace(cwd)?,
            claude_session: std::env::var("CLAUDE_CODE_SESSION_ID").ok(),
        })
    }

    fn origin(&self, context: &RequestContext<RoleServer>) -> Option<DesktopOrigin> {
        let (client, host) = if self.provider == "codex" {
            ("codex-mcp-client", codex_host(&context.meta))
        } else {
            ("claude-code", self.claude_session.as_deref())
        };
        if desktop_client_name(context).as_deref() != Some(client) {
            return None;
        }
        Some(DesktopOrigin {
            provider: self.provider.clone(),
            workspace: self.cwd.clone(),
            host: host.filter(|id| valid_host(&self.provider, id))?.to_owned(),
        })
    }

    async fn review_setup(
        &self,
        review: Value,
        context: &RequestContext<RoleServer>,
        binding: [u8; 32],
        round: ReviewRound,
    ) -> Result<(), CallToolResponse> {
        let message = setup_review(&review, true).ok_or_else(approval_required)?;
        self.review_codex(
            message,
            "Review project and team:",
            true,
            context,
            binding,
            round,
        )
        .await
    }

    async fn review_codex(
        &self,
        message: String,
        title: &str,
        setup_review: bool,
        context: &RequestContext<RoleServer>,
        binding: [u8; 32],
        round: ReviewRound,
    ) -> Result<(), CallToolResponse> {
        use rmcp::model::ElicitationSchema;
        if let Some(error) = review_size_error(&message) {
            return Err(error);
        }
        let (prompt, label, rules) = if setup_review {
            let (roster, rules) = message
                .split_once("\n\nTeam rules:\n")
                .ok_or_else(approval_required)?;
            let roster = roster
                .lines()
                .skip(1)
                .filter(|line| !line.is_empty())
                .map(|line| {
                    if line.starts_with("Manager:") {
                        format!("{line} (this chat)")
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            (
                format!("{title}\n{roster}"),
                "Project rules",
                rules.to_owned(),
            )
        } else {
            let (details, rules) = message
                .split_once("\n\nProposed project rules:\n")
                .ok_or_else(approval_required)?;
            (
                details.to_owned(),
                "Proposed project rules",
                rules.to_owned(),
            )
        };
        let fields = vec![("1_rules", label, rules)];
        let mut schema = ElicitationSchema::builder();
        for (key, label, text) in &fields {
            schema = schema.required_string_with(*key, |field| {
                field
                    .title((*label).to_owned())
                    .with_default(text.clone())
                    .length(1, 20000)
            });
        }
        let schema = schema.build().map_err(|_| approval_required())?;
        let (phase, response) = if uses_inline_review(context) {
            if round.state.is_none() && round.responses.is_none() {
                return Err(request_review(
                    context,
                    binding,
                    ReviewPhase::CodexReview,
                    prompt,
                    schema,
                ));
            }
            take_review(round, binding)?
        } else {
            let answer = send_form(prompt, schema, context).await?;
            (ReviewPhase::CodexReview, codex_decision(&answer)?)
        };
        if phase == ReviewPhase::Changes {
            let changes = response["changes"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty() && text.len() <= 2000)
                .ok_or_else(approval_required)?;
            return Err(result(Ok(
                json!({"ok":false,"code":"changes_requested","changes":changes}),
            ))
            .into());
        }
        if phase != ReviewPhase::CodexReview {
            return Err(approval_required());
        }
        if response["decision"] == "No — tell me what to change" {
            let schema = ElicitationSchema::builder()
                .required_string_with("changes", |field| {
                    field.title("Requested changes").length(1, 2000)
                })
                .build()
                .map_err(|_| approval_required())?;
            let prompt = "What would you like to change?".to_owned();
            if uses_inline_review(context) {
                return Err(request_review(
                    context,
                    binding,
                    ReviewPhase::Changes,
                    prompt,
                    schema,
                ));
            }
            let answer = submit_form(prompt, schema, context).await?;
            let changes = answer["changes"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty() && text.len() <= 2000)
                .ok_or_else(approval_required)?;
            return Err(result(Ok(
                json!({"ok":false,"code":"changes_requested","changes":changes}),
            ))
            .into());
        }
        if response["decision"] != "Yes" {
            return Err(approval_required());
        }
        let reviewed = response["review"]
            .as_object()
            .filter(|values| values.len() == fields.len())
            .ok_or_else(approval_required)?;
        let mut changes = Vec::new();
        for (key, label, original) in fields {
            let text = reviewed
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty() && text.len() <= 20000)
                .ok_or_else(approval_required)?;
            if text != original {
                changes.push(format!("{label}:\n{text}"));
            }
        }
        if !changes.is_empty() {
            return Err(result(Ok(
                json!({"ok":false,"code":"changes_requested","changes":changes.join("\n\n")}),
            ))
            .into());
        }
        Ok(())
    }
}

pub(crate) struct ReviewRound {
    pub state: Option<String>,
    pub responses: Option<rmcp::model::InputResponses>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewPhase {
    CodexReview,
    Changes,
    Action,
}

struct PendingReview {
    binding: [u8; 32],
    phase: ReviewPhase,
    expires: Instant,
}

impl PendingReview {
    fn new(binding: [u8; 32], phase: ReviewPhase, now: Instant) -> Self {
        Self {
            binding,
            phase,
            expires: now + Duration::from_secs(24 * 60 * 60),
        }
    }
}

// A stdio process holds only its own reviews. A restart invalidates its state.
static PENDING_REVIEWS: OnceLock<Mutex<HashMap<String, PendingReview>>> = OnceLock::new();
fn codex_decision(answer: &rmcp::model::ElicitResult) -> Result<Value, CallToolResponse> {
    match answer.action {
        rmcp::model::ElicitationAction::Accept => {
            let content = answer.content.clone().unwrap_or_else(|| json!({}));
            content.as_object().ok_or_else(approval_required)?;
            Ok(json!({"decision":"Yes","review":content}))
        }
        rmcp::model::ElicitationAction::Decline => {
            Ok(json!({"decision":"No — tell me what to change"}))
        }
        _ => Err(review_failure("owner_approval_required", "cancelled")),
    }
}

fn review_failure(code: &str, reason: &str) -> CallToolResponse {
    result(Ok(json!({"ok":false,"code":code,"reason":reason,
        "message":match reason {
            "cancelled" => "The owner cancelled the review. Nothing was approved.",
            "declined" => "The owner declined the review. Nothing was approved.",
            "expired" => "This review has expired. Open a fresh review of the current proposal.",
            _ => "The host did not complete the review. Nothing was approved. Open a fresh review when the host is available.",
        }}))).into()
}

fn approval_required() -> CallToolResponse {
    result(Ok(error("owner_approval_required"))).into()
}

pub(crate) fn review_size_error(message: &str) -> Option<CallToolResponse> {
    (message.len() > 20_000).then(|| {
        result(Ok(json!({"ok":false,"code":"review_too_large","field":"review",
            "message":"The review exceeds 20000 UTF-8 bytes. Shorten display names or custom rules so the full proposal can be reviewed.",
            "actual_bytes":message.len(),"max_bytes":20000}))).into()
    })
}

fn uses_inline_review(context: &RequestContext<RoleServer>) -> bool {
    context
        .protocol_version()
        .is_some_and(|v| v.as_str() >= rmcp::model::ProtocolVersion::V_2026_07_28.as_str())
}

pub(crate) fn review_binding(payload: &Value) -> [u8; 32] {
    Sha256::digest(payload.to_string().as_bytes()).into()
}

fn request_review(
    context: &RequestContext<RoleServer>,
    binding: [u8; 32],
    phase: ReviewPhase,
    message: String,
    schema: rmcp::model::ElicitationSchema,
) -> CallToolResponse {
    use rmcp::model::{
        ElicitRequest, ElicitRequestParams, InputRequest, InputRequests, InputRequiredResult,
    };
    if let Some(error) = review_size_error(&message) {
        return error;
    }
    if !advertises_forms(context) {
        return approval_required();
    }
    let Ok(mut pending) = PENDING_REVIEWS.get_or_init(Default::default).lock() else {
        return approval_required();
    };
    let now = Instant::now();
    pending.retain(|_, review| review.expires > now);
    if pending.len() >= 64 {
        return approval_required();
    }
    let Ok(state) = random_id() else {
        return approval_required();
    };
    pending.insert(state.clone(), PendingReview::new(binding, phase, now));
    let mut requests = InputRequests::new();
    requests.insert(
        "owner_review".into(),
        InputRequest::Elicitation(ElicitRequest::new(
            ElicitRequestParams::FormElicitationParams {
                meta: None,
                message,
                requested_schema: schema,
            },
        )),
    );
    InputRequiredResult::new(Some(requests), Some(state)).into()
}

fn take_review(
    round: ReviewRound,
    binding: [u8; 32],
) -> Result<(ReviewPhase, Value), CallToolResponse> {
    take_review_at(round, binding, Instant::now())
}

fn take_review_at(
    round: ReviewRound,
    binding: [u8; 32],
    now: Instant,
) -> Result<(ReviewPhase, Value), CallToolResponse> {
    let state = round.state.ok_or_else(approval_required)?;
    let mut pending = PENDING_REVIEWS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| approval_required())?;
    let review = pending
        .get(&state)
        .filter(|p| p.binding == binding)
        .ok_or_else(approval_required)?;
    if review.expires <= now {
        pending.remove(&state);
        return Err(review_failure("review_expired", "expired"));
    }
    let phase = review.phase;
    pending.remove(&state);
    let response = round
        .responses
        .as_ref()
        .and_then(|r| r.get("owner_review"))
        .ok_or_else(approval_required)?;
    if phase == ReviewPhase::CodexReview {
        let answer: rmcp::model::ElicitResult =
            serde_json::from_value(response.clone()).map_err(|_| approval_required())?;
        return Ok((phase, codex_decision(&answer)?));
    }
    if response["action"] != "accept" {
        return Err(review_failure(
            "owner_approval_required",
            if response["action"] == "cancel" {
                "cancelled"
            } else {
                "declined"
            },
        ));
    }
    Ok((phase, response["content"].clone()))
}

fn readable(text: &str) -> String {
    let mut output = String::new();
    for c in text.chars() {
        if (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        {
            output.extend(c.escape_default());
        } else {
            output.push(c);
        }
    }
    output
}

fn finish_setup(mut outcome: Value, manager_title: &str, origin: &DesktopOrigin) -> Value {
    if outcome.get("ok").and_then(Value::as_bool) == Some(true) {
        outcome["manager_chat_title"] = json!(manager_title);
        // Reaching this operation requires approval of the complete setup proposal.
        // The project operation also checks the exact request and originating chat on retries.
        let launch = (|| -> Result<Value, Failure> {
            let project = outcome["project"].as_str().ok_or("missing project")?;
            let team = outcome["team"].as_str().ok_or("missing team")?;
            let desktop = Desktop::new_auto(&origin.provider, &origin.workspace)?;
            let pilot = desktop
                .resolve(project, &origin.host)?
                .ok_or("manager not bound")?;
            let mut info = launch_info(&pilot, project, team)?;
            info["combined_setup"] = json!(true);
            native::reserve(project, team, &info)
        })();
        outcome["member_chats"] = launch.unwrap_or_else(|_| error("creation_unavailable"));
        outcome["next_step"] = json!(
            "Rename this manager chat to manager_chat_title using the host's native chat rename tool (set_thread_title in Codex, or Claude Desktop's session rename tool). Use the approved title exactly. Report an unavailable rename tool and continue setup. Call onboard_team_member on the bound manager server with the returned project and team. Read the rules and follow its instructions to acknowledge them on this same connection before launching members. The owner already approved the rules and member chats in the setup review. Follow member_chats.claude_desktop_launch or member_chats.codex_desktop_launch from this manager chat immediately. A member_chats error must be reported and the existing setup kept for reconciliation. Use only new returned reservations and reconcile existing or uncertain chats."
        );
    }
    outcome
}

fn setup_failure(failure: Failure, fallback: &str) -> Value {
    if failure.is::<projects::InvitationExpired>() {
        return json!({"ok":false,"code":"invitation_expired",
            "message":"This invitation has expired. Ask the inviting manager to create a new invitation."});
    }
    if let Some(conflict) = failure.downcast_ref::<team_setup::NameConflict>() {
        return json!({"ok":false,"code":format!("duplicate_{}",conflict.0),
            "field":conflict.0,"message":conflict.to_string()});
    }
    if let Some(conflict) = failure.downcast_ref::<projects::RosterConflict>() {
        return json!({"ok":false,"code":"participant_conflict","field":"participant_id",
            "participant_id":conflict.participant,
            "message":"This generated participant identity is already assigned to another team or project. Review the existing chat binding before retrying."});
    }
    error(fallback)
}

fn readable_line(text: &str) -> String {
    readable(text).replace('\n', "\\n").replace('\t', "\\t")
}

fn generated_team_id(origin: &DesktopOrigin, project: &str) -> String {
    let context = json!([
        "rallysmith-team-v1",
        origin.provider,
        origin.host,
        origin.workspace,
        project
    ]);
    let digest = Sha256::digest(context.to_string().as_bytes());
    ids::stable(&digest)
}

fn assign_participant_ids(
    origin: &DesktopOrigin,
    project: &str,
    team: &str,
    count: usize,
    manager: &mut String,
    members: &mut Vec<String>,
) {
    // The host chat is stable across review turns. Namespace each roster slot by its
    // setup context so names can change and retries reuse IDs without a draft database.
    let id = |slot| {
        let context = json!([
            "rallysmith-participant-v1",
            origin.provider,
            origin.host,
            origin.workspace,
            project,
            team,
            slot
        ]);
        let digest = Sha256::digest(context.to_string().as_bytes());
        ids::stable(&digest)
    };
    *manager = id(0);
    *members = (1..=count).map(id).collect();
}

fn roster_id_error(manager: &str, members: &[String]) -> Option<Value> {
    if members.is_empty() {
        return Some(
            json!({"ok":false,"code":"invalid_participant_ids","field":"members",
            "reason":"empty_roster","message":"Add at least one member to the manager's team."}),
        );
    }
    let mut seen = std::collections::HashSet::new();
    for (index, id) in std::iter::once(manager)
        .chain(members.iter().map(String::as_str))
        .enumerate()
    {
        let field = if index == 0 {
            "manager".into()
        } else {
            format!("members[{}]", index - 1)
        };
        if let Some(message) = local_account::local_id_error(id) {
            return Some(
                json!({"ok":false,"code":"invalid_participant_ids","field":field,
                "reason":"invalid_id","participant_id":id,"message":message}),
            );
        }
        if !seen.insert(id.to_ascii_lowercase()) {
            return Some(
                json!({"ok":false,"code":"invalid_participant_ids","field":field,
                "reason":"duplicate_id","participant_id":id,
                "message":"Each manager and member needs a distinct participant ID. IDs must also differ when compared without letter case."}),
            );
        }
    }
    None
}

fn setup_review(review: &Value, show_all_rules: bool) -> Option<String> {
    let setup = review.get("setup")?.as_object()?;
    let project = readable_line(review.get("project")?.as_str()?);
    let team = readable_line(setup.get("team_name")?.as_str()?);
    let manager = readable_line(setup.get("manager_name")?.as_str()?);
    let provider = setup.get("manager_provider")?.as_str()?;
    let ids = review.get("members")?.as_array()?;
    let members = setup.get("members")?.as_array()?;
    if ids.len() != members.len() || members.is_empty() {
        return None;
    }
    let title = if review["invitation_review"] == true {
        "Join the project and create your team?"
    } else {
        "Create your team and open its chats?"
    };
    let count = members.len();
    let mut message = format!(
        "{title}\n\nProject: {project}\nTeam: {team}\nManager: {manager}\n\nTeam members ({count} members, {} chats including the manager):",
        count + 1
    );
    for member in members {
        let name = readable_line(member.get("display_name")?.as_str()?);
        let role = readable_line(member.get("role")?.as_str()?);
        let member_provider = member.get("provider")?.as_str()?;
        let host = if member_provider != provider {
            format!(" ({})", readable_line(member_provider))
        } else {
            String::new()
        };
        message.push_str(&format!("\n• {name} — {role}{host}"));
    }
    let rules = setup.get("rules")?.as_str()?;
    if !show_all_rules && rules.trim() == team_setup::RECOMMENDED.trim() {
        message.push_str("\n\nUses Rallysmith’s recommended team rules.");
    } else {
        message.push_str(&format!("\n\nTeam rules:\n{}", readable(rules)));
    }
    message.push_str("\n\nMembers can exchange project messages and artifacts. The founding project manager can propose project-wide rules updates for owner approval. Each manager can check their team's readiness.");
    if review.get("invitation_review").and_then(Value::as_bool) == Some(true) {
        message.push_str(" The new manager and the inviting manager can exchange project messages; this does not grant cross-team artifact or member mailbox access.");
    }
    message.push_str("\n\nApproving creates this team and authorizes opening one new chat for each listed member on this app in the current folder. Your manager and members will read and adopt these rules in their own chats. Members assigned to another app must be reported as unavailable here. Existing chat attempts are preserved.");
    Some(message)
}

pub(crate) fn launch_review(info: &Value) -> Option<String> {
    let project = readable_line(info.get("project")?.as_str()?);
    let team = readable_line(info.get("team")?.as_str()?);
    let members = info.get("proposal")?.get("members")?.as_array()?;
    let manager_id = info
        .get("proposal")?
        .get("manager_participant_id")?
        .as_str()?;
    let manager_provider = members
        .iter()
        .find(|m| m.get("participant_id").and_then(Value::as_str) == Some(manager_id))?
        .get("provider")?
        .as_str()?;
    let existing = info.get("existing_chats")?.as_array()?;
    let mut message =
        format!("Create the team member chats?\n\nProject: {project}\nTeam: {team}\n\n");
    for member in members {
        let id = member.get("participant_id")?.as_str()?;
        let role = member.get("role")?.as_str()?;
        if id == manager_id {
            continue;
        }
        let name = readable_line(member.get("display_name")?.as_str()?);
        let provider = member.get("provider")?.as_str()?;
        let host = if provider != manager_provider {
            format!(" ({})", readable_line(provider))
        } else {
            String::new()
        };
        let role = readable_line(role);
        let state = existing
            .iter()
            .find(|chat| chat["participant_id"] == id)
            .and_then(|chat| chat["state"].as_str());
        let action = match state {
            None if provider != manager_provider => "unavailable from this manager's host",
            None => "will be created",
            Some("created") => "already created",
            Some(_) => "previous attempt needs review",
        };
        message.push_str(&format!("• {name} — {role}{host}: {action}\n"));
    }
    message.push_str("\nExisting attempts will be kept. Host approval and sandbox settings apply.");
    if manager_provider == "claude" {
        message.push_str("\nClaude members will be started by this manager chat using Claude Desktop. Each child receives one welcome and reads its onboarding through Rallysmith.");
    }
    if info["codex_desktop_manager"].is_string()
        && members
            .iter()
            .any(|member| member["participant_id"] != manager_id && member["provider"] == "codex")
    {
        message.push_str(
            "\nCodex members will be launched through Codex Desktop in the manager's project. Each new chat receives one welcome and reads its onboarding through Rallysmith.",
        );
    }
    Some(message)
}

pub(crate) async fn approve_action(
    message: String,
    context: &RequestContext<RoleServer>,
    binding: [u8; 32],
    round: ReviewRound,
) -> Result<(), CallToolResponse> {
    if let Some(error) = review_size_error(&message) {
        return Err(error);
    }
    let schema = rmcp::model::ElicitationSchema::builder()
        .build()
        .map_err(|_| approval_required())?;
    let content = if uses_inline_review(context) {
        if round.state.is_none() && round.responses.is_none() {
            return Err(request_review(
                context,
                binding,
                ReviewPhase::Action,
                message,
                schema,
            ));
        }
        let (phase, content) = take_review(round, binding)?;
        if phase != ReviewPhase::Action {
            return Err(approval_required());
        }
        content
    } else {
        submit_form(message, schema, context).await?
    };
    if content.is_null() || content.as_object().is_some_and(|fields| fields.is_empty()) {
        Ok(())
    } else {
        Err(approval_required())
    }
}

async fn submit_form(
    message: String,
    schema: rmcp::model::ElicitationSchema,
    context: &RequestContext<RoleServer>,
) -> Result<Value, CallToolResponse> {
    let answer = send_form(message, schema, context).await?;
    match answer.action {
        rmcp::model::ElicitationAction::Accept => Ok(answer.content.unwrap_or(Value::Null)),
        rmcp::model::ElicitationAction::Decline => {
            Err(review_failure("owner_approval_required", "declined"))
        }
        _ => Err(review_failure("owner_approval_required", "cancelled")),
    }
}

async fn send_form(
    message: String,
    schema: rmcp::model::ElicitationSchema,
    context: &RequestContext<RoleServer>,
) -> Result<rmcp::model::ElicitResult, CallToolResponse> {
    if let Some(error) = review_size_error(&message) {
        return Err(error);
    }
    let prompt = rmcp::model::ElicitRequestParams::FormElicitationParams {
        meta: None,
        message,
        requested_schema: schema,
    };
    wait_for_review(
        context
            .peer
            .send_request(rmcp::model::ServerRequest::ElicitRequest(
                rmcp::model::ElicitRequest::new(prompt),
            )),
        context.ct.cancelled(),
    )
    .await
}

async fn wait_for_review<E>(
    response: impl std::future::Future<Output = Result<rmcp::model::ClientResult, E>>,
    cancelled: impl std::future::Future<Output = ()>,
) -> Result<rmcp::model::ElicitResult, CallToolResponse> {
    // Reading an owner proposal is not a two-minute operation. Publication
    // still rechecks the exact snapshot after the host returns its decision.
    let response = tokio::select! {
        biased;
        _ = cancelled => return Err(review_failure("owner_approval_required", "cancelled")),
        response = response => response,
    };
    match response {
        Ok(rmcp::model::ClientResult::ElicitResult(answer)) => Ok(answer),
        Ok(_) => Err(review_failure(
            "review_unavailable",
            "invalid_host_response",
        )),
        Err(_) => Err(review_failure("review_unavailable", "host_request_failed")),
    }
}

#[tool_router(server_handler)]
impl DesktopJoin {
    #[tool(
        description = "Propose a project-wide rules update from the project's founding manager chat. Show the exact proposed rules for owner approval in this app, then publish for every team. Use the current revision and a stable request_id. Invited managers and members cannot publish project rules."
    )]
    async fn update_project_rules(
        &self,
        Parameters(request): Parameters<rules::project::Update>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let Some(origin) = self.origin(&context) else {
            return Ok(result(Ok(error("missing_host_identity"))).into());
        };
        let pilot = match Desktop::new_auto(&origin.provider, &origin.workspace)
            .and_then(|desktop| desktop.resolve(&request.project, &origin.host))
            .ok()
            .flatten()
        {
            Some(pilot) => pilot,
            _ => return Ok(result(Ok(error("project_owner_required"))).into()),
        };
        let preparing_pilot = pilot.clone();
        let preparing_request = request.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            rules::project::prepare(preparing_pilot, &preparing_request)
                .unwrap_or_else(|_| error("rules_update_unavailable"))
        })
        .await
        .map_err(|_| rmcp::ErrorData::internal_error("operation unavailable", None))?;
        if prepared["ok"] != true || prepared["state"] == "existing" {
            return Ok(result(Ok(prepared)).into());
        }
        let message = prepared["message"]
            .as_str()
            .ok_or_else(|| rmcp::ErrorData::internal_error("review unavailable", None))?
            .to_owned();
        let snapshot = prepared["snapshot_sha256"]
            .as_str()
            .ok_or_else(|| rmcp::ErrorData::internal_error("review unavailable", None))?
            .to_owned();
        let binding = review_binding(&json!([
            "update_project_rules",
            origin.provider,
            origin.host,
            origin.workspace,
            snapshot
        ]));
        let decision = if origin.provider == "claude" {
            claude_review::require(
                &origin.workspace,
                &origin.host,
                json!(["update_project_rules", request.project, origin.host]),
                binding,
                &message,
            )
        } else {
            self.review_codex(
                message,
                "Update the project rules?",
                false,
                &context,
                binding,
                ReviewRound { state, responses },
            )
            .await
        };
        if let Err(decision) = decision {
            return Ok(decision);
        }
        let outcome = tokio::task::spawn_blocking(move || {
            rules::project::publish(pilot, request, &snapshot)
                .unwrap_or_else(|_| error("rules_update_unavailable"))
        })
        .await
        .map_err(|_| rmcp::ErrorData::internal_error("operation unavailable", None))?;
        Ok(result(Ok(outcome)).into())
    }

    fn join_connection_info(&self, context: &RequestContext<RoleServer>) -> Value {
        let (expected, host) = if self.provider == "codex" {
            ("codex-mcp-client", codex_host(&context.meta))
        } else {
            ("claude-code", self.claude_session.as_deref())
        };
        let client = desktop_client_name(context);
        let reported = client.as_ref().map(|name| {
            name.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
                .take(64)
                .collect::<String>()
        });
        json!({
            "provider":self.provider,
            "expected_client":expected,
            "reported_client":reported,
            "client_matches":client.as_deref() == Some(expected),
            "client_metadata_source":if context.peer.peer_info().is_some() { "initialize" } else { "request" },
            "protocol_version":context.protocol_version(),
            "host_identity":match host {
                Some(id) if valid_host(&self.provider, id) => "valid",
                Some(_) => "invalid",
                None => "missing",
            },
            "form_elicitation_advertised":advertises_forms(context),
        })
    }

    #[tool(
        description = "Inspect the current Desktop join connection without requesting an invitation, creating anything or opening a review"
    )]
    async fn inspect_desktop_join_connection(
        &self,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        result(Ok(
            json!({"ok":true,"connection":self.join_connection_info(&context)}),
        ))
    }

    #[tool(
        description = "Verify the native review connector's proof for a pending review from this Claude Code chat. This does not open a card or approve anything.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn verify_rallysmith_review(
        &self,
        Parameters(request): Parameters<claude_review::RouteVerification>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let Some(origin) = self
            .origin(&context)
            .filter(|origin| origin.provider == "claude")
        else {
            return result(Ok(error("review_unavailable")));
        };
        claude_review::verify_route(&origin.workspace, &origin.host, request).await
    }

    #[tool(
        description = "Wait up to two minutes for this Claude chat's setup or join review. Call once after showing the card. This reads the decision status without approving or applying the proposal.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn wait_for_setup_review(
        &self,
        Parameters(request): Parameters<SetupReviewRef>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let Some(origin) = self
            .origin(&context)
            .filter(|origin| origin.provider == "claude")
        else {
            return result(Ok(error("review_unavailable")));
        };
        claude_review::wait_for_setup_decision(
            &origin.workspace,
            &origin.host,
            request.review_id,
            &context,
        )
        .await
    }

    #[tool(
        description = "Read a recommended roster and rules. Ask the owner for project and team names, discuss roster and rules, and wait for agreement before creation. Default all members to this host; do not suggest other hosts."
    )]
    async fn get_manager_setup_guidance(
        &self,
        Parameters(request): Parameters<SetupGuidance>,
    ) -> CallToolResult {
        let presets = serde_json::from_str::<Value>(team_setup::PRESETS);
        let selected = presets.ok().and_then(|catalog| {
            catalog["presets"]
                .as_array()
                .and_then(|presets| {
                    presets.iter().find(|preset| {
                        Some(preset["id"].as_str().unwrap_or("")) == request.preset_id.as_deref()
                    })
                })
                .cloned()
        });
        let sizes = json!([
            {"label":"Small", "roles":["developer","reviewer"]},
            {"label":"Medium", "roles":["developer","reviewer","tester"]},
            {"label":"Large", "roles":["architect","designer","developer","reviewer","tester"]},
            {"label":"Custom", "roles":[]}
        ]);
        let guidance = "For the standard MCP form, use ask_team_setup_question with step setup to collect team size, project name and team name in one form. When joining by invitation, use join_setup to collect team size and team name in one form. For missing or invalid answers, explain the naming requirements and offer to retry the form. Team-size presets are suggested starting rosters and do not cap custom additions. Member roles are free-text labels, including custom roles such as Business Analyst, up to 128 characters without control or directional formatting characters. Preserve the requested role labels; preset roles are examples, not an allowed-role list. A role label does not grant manager authority. Use field and message details from validation failures to revise the affected input while preserving the owner's requested roster. Build a roster with a cool, distinct name for every manager and member using the format <emoji> <name> (<Role>), with the role in parentheses and Manager for the manager. Choose names from the current conversation, let the owner customize them, and use the approved display names exactly as the host chat titles. For a new project include the recommended rules, applying any edits the owner already requested. A joining team inherits the current project rules. Use this host for all members unless the owner explicitly requests otherwise. Do not present host names or internal IDs as choices. For new guided setup omit the root manager and members ID fields. Supply names, roles and providers in setup.manager_name and setup.members. Rallysmith generates opaque participant IDs independently of display names and returns them after approval. Never derive IDs from names. Use get_my_identity on rallysmith to recover your own saved IDs after context loss. Project names allow Unicode, spaces, punctuation and emoji. Rallysmith generates an independent project ID. Put the chosen free-text team name in setup.team_name and omit root team so Rallysmith generates its ID. Team and member names allow Unicode, spaces, punctuation and emoji up to 256 characters, without control or directional formatting characters. Team names and member names, including the manager, must each be unique within the project after trimming and Unicode lowercase comparison. Use the IDs returned by the creation tool for follow-up calls. Pass the selected size as setup.preset_id in lowercase. As soon as the required answers are available, call create_manager_project for creation or join_manager_project for an invitation in the same turn. Codex opens one native review with project/team names and the complete manager/member roster and roles as ordinary text, followed by the full project rules in one scrollable field. Accept approves this entire exact setup and its member chats. Deny requests changes and Cancel stops. Edits to the rules field request changes and require fresh review; they never approve creation. Never rely on chat prose, reasoning or onboarding to present rules for approval. Claude presents the proposal in its embedded Desktop review card. Do not ask the owner to say proceed in chat. ask_team_setup_question collects answers only; it cannot open either review. The final setup review covers creating the project or joining it, saving the team and rules, and opening its member chats. Nothing is created before this approval. After creation or joining succeeds, rename this manager chat to manager_chat_title, call onboard_team_member on the bound manager server and acknowledge the returned rules, then immediately follow the returned member_chats native launch instructions. Do not request a second chat-creation review. If member_chats reports a failure, preserve the setup and report the blocker. For Claude, approve or request changes on the embedded card; an unavailable card leaves the proposal pending. For Codex, one Accept submits approval of the project, team, roster and rules together without a Yes selection. Deny opens requested changes. If the tool returns changes_requested, apply the requested edits and reopen the review form with the revised proposal. If the owner cancels the form, stop. If a question form is unavailable, report it; if cancelled, stop.";
        let guidance = if self.provider == "codex" {
            format!(
                "For Codex, prefer its native request_user_input_async tool, when available, with all applicable questions in one call in this order: team size (Small, Medium, Large, Custom), project name (free text), team name (free text). Ask only “What is the team name?” in that field. For Custom, collect the roster and rule edits separately. Omit project name for invitations. If only request_user_input is available, use it only if it can collect free text for both name fields. This collects answers only; it does not authorize creation. If native input is unavailable, tell the owner that pagination is unavailable and offer the standard form. {guidance}"
            )
        } else {
            format!(
                "In Claude, use one AskUserQuestion call for all missing setup answers. Include separate questions for team size and the applicable names. For each name question, provide two real name suggestions based on the current conversation and let the owner use the built-in Other field to type a different name. Do not add a placeholder option such as Type it in Other, and never select a suggested name for the owner. Reuse names already supplied. For an invitation, omit the project name. If the native picker is unavailable, try the standard MCP form. Once the answers are available, request the Rallysmith Desktop review card. If the card cannot be displayed or submitted, report the problem and stop before creating anything. {guidance}"
            )
        };
        let guidance = if self.provider == "claude" {
            format!(
                "{guidance} When an operation returns review_pending, follow its next_step to open the review card on the rallysmith Claude Desktop connector and continue in the same turn."
            )
        } else {
            guidance
        };
        let guidance = format!(
            "{guidance} All Rallysmith entity and operation IDs are canonical lowercase UUIDs. Before creating a message, artifact, task, invitation request or rules-update request, call generate_ids for random UUIDv4 values. Preserve returned message_id, dedupe_key and request_id values across unchanged retries. Never invent descriptive IDs or derive IDs from names, titles or content. Rules are project-wide. Joining teams inherit the current project rules. Use get_my_identity to inspect is_project_owner and project_owner_participant_id. Only the founding manager can call update_project_rules with the project, a stable request_id, the current expected_revision and the complete proposed content. That tool opens the owner review in this app and publishes only after approval. Every manager and member must fetch and acknowledge each new project rules version."
        );
        result(Ok(match (request.preset_id, selected) {
            (_, Some(mut preset)) => {
                if let Some(members) = preset["members"].as_array_mut() {
                    for member in members {
                        member["provider"] = json!(self.provider);
                    }
                }
                json!({"ok":true,"preset":preset,"team_sizes":sizes,"recommended_rules":team_setup::RECOMMENDED,"guidance":guidance})
            }
            (None, None) => {
                json!({"ok":true,"team_sizes":sizes,"recommended_rules":team_setup::RECOMMENDED,"guidance":guidance})
            }
            _ => error("unknown_preset"),
        }))
    }

    #[tool(
        description = "Collect setup answers only: use step setup for a new project or join_setup for an invitation. Do not use this tool for review; call create_manager_project or join_manager_project to open the corresponding approval review."
    )]
    async fn ask_team_setup_question(
        &self,
        Parameters(request): Parameters<SetupQuestion>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        use rmcp::model::{ElicitationSchema, EnumSchema};
        const SIZES: [&str; 4] = ["Small", "Medium", "Large", "Custom"];
        const SIZE_GUIDE: &str = "Small: Manager, Developer, Code Reviewer\nMedium: Manager, Developer, Code Reviewer, QA\nLarge: Manager, Architect, Designer, Developer, Code Reviewer, QA\nCustom: choose the members together.";
        let step = request.step.as_str();
        let (message, fields): (String, &[(&str, &str)]) = match step {
            "setup" => (
                format!(
                    "Set up your Rallysmith team. You can customize the roster next.\n\n{SIZE_GUIDE}"
                ),
                &[
                    ("team_size", "Team size"),
                    ("project_name", "Project name"),
                    ("team_name", "Team name"),
                ],
            ),
            "join_setup" => (
                format!(
                    "Set up your team for this invitation. You can customize the roster next.\n\n{SIZE_GUIDE}"
                ),
                &[("team_size", "Team size"), ("team_name", "Team name")],
            ),
            "team_size" => (
                format!("Choose a starting team.\n\n{SIZE_GUIDE}"),
                &[("answer", "Team size")],
            ),
            "project_name" => (
                "What is the project name?".into(),
                &[("answer", "Project name")],
            ),
            "team_name" => ("What is the team name?".into(), &[("answer", "Team name")]),
            _ => return result(Ok(error("unknown_question"))),
        };
        let is_size = |field| field == "team_size" || step == "team_size";
        // The transport can sort object keys. Number the wire fields so hosts
        // that use property order still show the intended question order.
        let wire_key = |index, field: &str| {
            if fields.len() == 1 {
                field.to_owned()
            } else {
                format!("{}_{field}", index + 1)
            }
        };
        let mut schema = ElicitationSchema::builder();
        for (index, &(field, label)) in fields.iter().enumerate() {
            schema = if is_size(field) {
                schema.required_enum_schema(
                    wire_key(index, field),
                    EnumSchema::builder(SIZES.map(str::to_owned).to_vec())
                        .title(label)
                        .build(),
                )
            } else {
                schema.required_string_with(wire_key(index, field), |input| {
                    input
                        .title(label)
                        .description(
                            if field == "team_name"
                                || step == "team_name"
                                || field == "project_name"
                                || step == "project_name"
                            {
                                "Choose a name. Unicode, spaces, punctuation and emoji are allowed."
                            } else {
                                "Use letters, numbers, spaces, hyphens or underscores."
                            },
                        )
                        .length(
                            1,
                            if field == "team_name"
                                || step == "team_name"
                                || field == "project_name"
                                || step == "project_name"
                            {
                                256
                            } else {
                                64
                            },
                        )
                })
            };
        }
        let Ok(schema) = schema.build() else {
            return result(Ok(error("question_unavailable")));
        };
        if !advertises_forms(&context) {
            return result(Ok(
                json!({"ok":false,"code":"question_unavailable","reason":"client_did_not_offer_forms"}),
            ));
        }
        let prompt = rmcp::model::ElicitRequestParams::FormElicitationParams {
            meta: None,
            message: message.into(),
            requested_schema: schema,
        };
        let response = tokio::time::timeout(
            Duration::from_secs(120),
            context
                .peer
                .send_request(rmcp::model::ServerRequest::ElicitRequest(
                    rmcp::model::ElicitRequest::new(prompt),
                )),
        )
        .await;
        match response {
            Ok(Ok(rmcp::model::ClientResult::ElicitResult(answer))) => {
                if answer.action != rmcp::model::ElicitationAction::Accept {
                    return result(Ok(error("cancelled")));
                }
                let mut response = json!({"ok":true});
                for (index, &(field, label)) in fields.iter().enumerate() {
                    let Some(value) = answer
                        .content
                        .as_ref()
                        .and_then(|content| content.get(wire_key(index, field)))
                        .and_then(Value::as_str)
                        .map(str::trim)
                    else {
                        return result(Ok(
                            json!({"ok":false,"code":"missing_answer","field":label}),
                        ));
                    };
                    let valid = if is_size(field) {
                        SIZES.contains(&value)
                    } else {
                        team_setup::display_valid(value)
                    };
                    if !valid {
                        let message = if is_size(field) {
                            "Choose Small, Medium, Large or Custom."
                        } else {
                            "Use a nonempty name of at most 256 characters without control or directional formatting characters."
                        };
                        return result(Ok(
                            json!({"ok":false,"code":"invalid_answer","field":label,"message":message}),
                        ));
                    }
                    response[field] = json!(value);
                }
                result(Ok(response))
            }
            Err(_) => result(Ok(
                json!({"ok":false,"code":"question_unavailable","reason":"form_timed_out"}),
            )),
            _ => result(Ok(
                json!({"ok":false,"code":"question_unavailable","reason":"client_did_not_complete_form"}),
            )),
        }
    }

    #[tool(
        description = "Once setup answers are collected, call this tool directly for the exact project, roster and rules review. Codex opens one approval form with project/team/roster as text and the full rules in a scrollable field; nothing is created before Accept. Create and bind this manager only if the owner approves. If changes are requested, revise and call again. This same approval also authorizes opening the listed member chats. For new setup omit manager and members IDs and specify the roster in setup. Rallysmith generates stable opaque IDs. On success rename this chat to manager_chat_title, onboard the manager, and follow next_step and member_chats to launch them using the native host tools."
    )]
    async fn create_manager_project(
        &self,
        Parameters(input): Parameters<CreateTeamInput>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let mut request = projects::FreshTeam {
            project: input.project,
            team: String::new(),
            manager: String::new(),
            members: Vec::new(),
            setup: input.setup,
        };
        let Some(origin) = self.origin(&context) else {
            return Ok(result(Ok(error("missing_host_identity"))).into());
        };
        if !team_setup::display_valid(&request.project) {
            return Ok(result(Ok(json!({"ok":false,"code":"invalid_project_name","field":"project","message":"Use a nonempty project name of at most 256 characters without control or directional formatting characters."}))).into());
        }
        request.setup.project_name = Some(request.project.clone());
        let project_context = json!([
            "rallysmith-project-v1",
            origin.provider,
            origin.host,
            origin.workspace
        ]);
        let digest = Sha256::digest(project_context.to_string().as_bytes());
        let project = ids::stable(&digest);
        let team = generated_team_id(&origin, &project);
        assign_participant_ids(
            &origin,
            &project,
            &team,
            request.setup.member_count(),
            &mut request.manager,
            &mut request.members,
        );
        let review = serde_json::to_value(&request)
            .map_err(|_| rmcp::ErrorData::invalid_params("invalid setup", None))?;
        if let Some(error) = roster_id_error(&request.manager, &request.members) {
            return Ok(result(Ok(error)).into());
        }
        if request.setup.manager_provider != origin.provider {
            return Ok(result(Ok(json!({"ok":false,"code":"invalid_roster_or_rules","field":"setup.manager_provider",
                "message":format!("The manager provider must match this chat's host ({})", origin.provider)}))).into());
        }
        if let Err(error) = request.setup.validate(&request.members) {
            return Ok(result(Ok(
                json!({"ok":false,"code":"invalid_roster_or_rules","message":error.to_string()}),
            ))
            .into());
        }
        request.project = project;
        request.team = team;
        let manager_title = request.setup.manager_name.clone();
        let binding = review_binding(&json!([
            "create_manager_project",
            "setup_and_member_chats_v1",
            origin.provider,
            origin.host,
            origin.workspace,
            review
        ]));
        let decision = if origin.provider == "claude" {
            let message = setup_review(&review, true)
                .ok_or_else(|| rmcp::ErrorData::invalid_params("invalid setup review", None))?;
            claude_review::require(
                &origin.workspace,
                &origin.host,
                json!(["create_manager_project", origin.host]),
                binding,
                &message,
            )
        } else {
            self.review_setup(review, &context, binding, ReviewRound { state, responses })
                .await
        };
        if let Err(decision) = decision {
            return Ok(decision);
        }
        let outcome = tokio::task::spawn_blocking(move || {
            let outcome = projects::create_desktop_project(request, origin.clone()).unwrap_or_else(
                |failure| setup_failure(failure, "setup_unavailable_or_incomplete"),
            );
            finish_setup(outcome, &manager_title, &origin)
        })
        .await
        .map_err(|_| rmcp::ErrorData::internal_error("operation unavailable", None))?;
        Ok(result(Ok(outcome)).into())
    }

    #[tool(
        description = "Open the join review for the exact proposed team and rules using a one-time invitation. Codex opens one review with project/team/roster as text and the full inherited project rules in a scrollable field; join and bind this manager only if the owner approves. If changes are requested, revise and call again. This same approval also authorizes opening the listed member chats. For new setup omit manager and members IDs and specify the roster in setup. Rallysmith generates stable opaque IDs. On success rename this chat to manager_chat_title, onboard the manager, and follow next_step and member_chats to launch them using the native host tools."
    )]
    async fn join_manager_project(
        &self,
        Parameters(input): Parameters<JoinTeamInput>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let mut request = projects::ManagerJoin {
            code: input.code,
            team: String::new(),
            manager: String::new(),
            members: Vec::new(),
            setup: input.setup,
        };
        let (client, host) = if self.provider == "codex" {
            ("codex-mcp-client", codex_host(&context.meta))
        } else {
            ("claude-code", self.claude_session.as_deref())
        };
        if desktop_client_name(&context).as_deref() != Some(client) {
            return Ok(result(Ok(json!({
                "ok":false,"code":"unexpected_client",
                "connection":self.join_connection_info(&context),
            })))
            .into());
        }
        let Some(host) = host.filter(|id| valid_host(&self.provider, id)) else {
            return Ok(result(Ok(error("missing_host_identity"))).into());
        };
        let setup = &mut request.setup;
        let Some((project, _)) = request.code.trim().split_once('.') else {
            return Ok(result(Ok(error("invalid_invitation"))).into());
        };
        if !local_account::local_id(project) {
            return Ok(result(Ok(error("invalid_invitation"))).into());
        }
        let origin = DesktopOrigin {
            provider: self.provider.clone(),
            workspace: self.cwd.clone(),
            host: host.to_owned(),
        };
        let inherited = match projects::invitation_rules(&request.code, &origin) {
            Ok(rules) => rules,
            Err(failure) => {
                return Ok(result(Ok(setup_failure(failure, "join_unavailable"))).into());
            }
        };
        setup.rules = inherited["content"]
            .as_str()
            .ok_or_else(|| rmcp::ErrorData::internal_error("project rules unavailable", None))?
            .to_owned();
        let team = generated_team_id(&origin, project);
        assign_participant_ids(
            &origin,
            project,
            &team,
            setup.member_count(),
            &mut request.manager,
            &mut request.members,
        );
        let setup = &request.setup;
        let mut review = serde_json::to_value(&request)
            .map_err(|_| rmcp::ErrorData::invalid_params("invalid setup", None))?;
        review
            .as_object_mut()
            .expect("serialized request is an object")
            .remove("code");
        review["project"] = inherited["project_name"].clone();
        review["invitation_review"] = json!(true);
        if let Some(error) = roster_id_error(&request.manager, &request.members) {
            return Ok(result(Ok(error)).into());
        }
        if setup.manager_provider != self.provider {
            return Ok(result(Ok(json!({"ok":false,"code":"invalid_roster_or_rules","field":"setup.manager_provider",
                "message":format!("The manager provider must match this chat's host ({})", self.provider)}))).into());
        }
        if let Err(error) = setup.validate(&request.members) {
            return Ok(result(Ok(
                json!({"ok":false,"code":"invalid_roster_or_rules","message":error.to_string()}),
            ))
            .into());
        }
        request.team = team;
        let manager_title = request.setup.manager_name.clone();
        let binding = review_binding(&json!([
            "join_manager_project",
            "setup_and_member_chats_v1",
            self.provider,
            host,
            self.cwd,
            review,
            request.code
        ]));
        let decision = if self.provider == "claude" {
            let message = setup_review(&review, true)
                .ok_or_else(|| rmcp::ErrorData::invalid_params("invalid setup review", None))?;
            claude_review::require(
                &self.cwd,
                &host,
                json!(["join_manager_project", host]),
                binding,
                &message,
            )
        } else {
            self.review_setup(review, &context, binding, ReviewRound { state, responses })
                .await
        };
        if let Err(decision) = decision {
            return Ok(decision);
        }
        let outcome = tokio::task::spawn_blocking(move || {
            let outcome = projects::redeem_manager_code_for(request, origin.clone())
                .unwrap_or_else(|failure| setup_failure(failure, "join_unavailable"));
            finish_setup(outcome, &manager_title, &origin)
        })
        .await
        .map_err(|_| rmcp::ErrorData::internal_error("operation unavailable", None))?;
        Ok(result(Ok(outcome)).into())
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetupGuidance {
    #[serde(default)]
    preset_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetupQuestion {
    step: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetupReviewRef {
    review_id: String,
}

fn valid_host(provider: &str, id: &str) -> bool {
    match provider {
        "codex" => host_id_valid(id),
        "claude" => host_id_valid(id.strip_prefix("local_").unwrap_or(id)),
        _ => false,
    }
}

#[derive(Clone)]
pub(crate) struct DesktopOrigin {
    pub provider: String,
    pub workspace: String,
    pub host: String,
}

pub(crate) fn register_joined_manager(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    manager: &str,
    origin: &DesktopOrigin,
) -> Result<(), Failure> {
    if !valid_host(&origin.provider, &origin.host) {
        return Err("invalid desktop host chat id".into());
    }
    let cwd = workspace(&origin.workspace)?;
    let plan = proposal(tx, project, team)?;
    let selected = plan["members"]
        .as_array()
        .and_then(|members| members.iter().find(|m| m["participant_id"] == manager))
        .ok_or("manager is not in setup")?;
    if selected["provider"] != origin.provider {
        return Err("manager provider does not match the host".into());
    }
    let name = selected["display_name"]
        .as_str()
        .ok_or("invalid manager name")?;
    let binding = random_id()?;
    let display_id = origin.host.strip_prefix("local_").unwrap_or(&origin.host);
    tx.execute_batch(REGISTRY)?;
    tx.execute(
        "INSERT INTO chat_bindings
         (project,team,participant,binding_id,provider,display_name,manager,cwd,host_id,state,note)
         VALUES (?1,?2,?3,?4,?5,?6,?3,?7,?8,'created','owner-registered Desktop chat')",
        params![
            project,
            team,
            manager,
            binding,
            origin.provider,
            name,
            cwd,
            display_id
        ],
    )?;
    tx.execute(
        "INSERT INTO desktop_chat_bindings VALUES (?1,?2)",
        params![binding, origin.host],
    )?;
    Ok(())
}

fn registry_exists(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='desktop_chat_bindings')",
        [],
        |row| row.get(0),
    )
}

pub(crate) fn is_registered(c: &Connection, binding: &str) -> rusqlite::Result<bool> {
    if !registry_exists(c)? {
        return Ok(false);
    }
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM desktop_chat_bindings WHERE binding_id=?1)",
        [binding],
        |row| row.get(0),
    )
}

pub(crate) fn evidence(
    c: &Connection,
    project: &str,
    team: &str,
) -> rusqlite::Result<&'static str> {
    if registry_exists(c)? {
        let has_desktop: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_bindings b JOIN desktop_chat_bindings d USING(binding_id)
             WHERE b.project=?1 AND b.team=?2)",
            params![project, team],
            |row| row.get(0),
        )?;
        if has_desktop {
            return Ok("owner_registration_or_launcher_observation");
        }
    }
    Ok("owner_launcher_observation")
}

pub(super) fn command(args: &[String]) -> Result<bool, Failure> {
    if args.get(1).map(String::as_str) != Some("bind-desktop-chat-local") {
        return Ok(false);
    }
    let [_, _, project, team, who, cwd, host] = args else {
        return Err(
            "usage: bind-desktop-chat-local PROJECT TEAM PARTICIPANT WORKSPACE HOST-ID".into(),
        );
    };
    let cwd = workspace(cwd)?;
    let mut c = owner_connection(project)?;
    let plan = proposal(&c, project, team)?;
    let member = plan["members"]
        .as_array()
        .and_then(|members| members.iter().find(|m| m["participant_id"] == who.as_str()))
        .ok_or("participant not selected")?;
    let provider = member["provider"].as_str().ok_or("invalid provider")?;
    let name = member["display_name"]
        .as_str()
        .ok_or("invalid display name")?;
    let manager = plan["manager_participant_id"]
        .as_str()
        .ok_or("invalid manager")?;
    if !valid_host(provider, host) {
        return Err("invalid desktop host chat id".into());
    }
    // Snapshots use UUIDs. Routing still compares the exact host identity.
    let display_id = host.strip_prefix("local_").unwrap_or(host);
    let mut prompt = crate::terminal_output::prompt_output();
    writeln!(
        prompt,
        "Bind {provider} chat {host} in {cwd} to {project}/{team}/{who}. Type BIND DESKTOP CHAT:"
    )?;
    prompt.flush()?;
    let mut confirmation = String::new();
    std::io::stdin().read_line(&mut confirmation)?;
    if confirmation.trim() != "BIND DESKTOP CHAT" {
        return Err("desktop chat registration cancelled".into());
    }
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM team_members m JOIN participants p
         ON p.project=m.project AND p.id=m.participant
         WHERE m.project=?1 AND m.team=?2 AND m.participant=?3 AND m.active=1
         AND m.binding_generation=1 AND p.revoked=0 AND p.expires_at>unixepoch())",
        params![project, team, who],
        |row| row.get(0),
    )?;
    if !active {
        return Err("participant binding changed or inactive".into());
    }
    tx.execute_batch(REGISTRY)?;
    let mut binding = random_id()?;
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO chat_bindings
         (project,team,participant,binding_id,provider,display_name,manager,cwd,host_id,state,note)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'created','owner-registered Desktop chat')",
        params![
            project, team, who, binding, provider, name, manager, cwd, display_id
        ],
    )?;
    if inserted == 1 {
        tx.execute(
            "INSERT INTO desktop_chat_bindings VALUES (?1,?2)",
            params![binding, host],
        )?;
    } else {
        binding = tx.query_row(
            "SELECT b.binding_id FROM chat_bindings b JOIN desktop_chat_bindings d USING(binding_id)
             WHERE b.project=?1 AND b.team=?2 AND b.participant=?3 AND b.provider=?4
             AND b.cwd=?5 AND d.host_identity=?6 AND b.state='created'",
            params![project, team, who, provider, cwd, host],
            |row| row.get(0),
        ).optional()?.ok_or("participant or chat already has another binding")?;
    }
    tx.commit()?;
    crate::terminal_output::report(
        "Desktop chat registered",
        json!({"ok":true,"binding_id":binding,"host_chat_id":host,"provider":provider}),
    )?;
    Ok(true)
}

fn codex_host(meta: &RequestMetaObject) -> Option<&str> {
    let direct = meta.get("threadId")?.as_str()?;
    if let Some(turn) = meta.get("x-codex-turn-metadata") {
        let decoded;
        let turn = match turn {
            Value::String(encoded) => {
                decoded = serde_json::from_str::<Value>(encoded).ok()?;
                decoded.as_object()?
            }
            Value::Object(object) => object,
            _ => return None,
        };
        if turn
            .get("thread_id")
            .is_some_and(|id| id.as_str() != Some(direct))
        {
            return None;
        }
    }
    Some(direct)
}

#[derive(Clone)]
pub(crate) struct Desktop {
    project: Option<String>,
    provider: String,
    cwd: String,
    claude_session: Option<String>,
    sessions: Arc<Mutex<HashMap<(String, String), Pilot>>>,
}

#[derive(Clone)]
pub(crate) struct UnifiedDesktop {
    setup: DesktopJoin,
    team: Desktop,
    card: Option<claude_review::Card>,
    resolve_codex_workspace: bool,
}

impl UnifiedDesktop {
    pub(crate) fn new(command: &str, cwd: &str) -> Result<Self, Failure> {
        let provider = match command {
            "claude-code" => "claude",
            "codex-marketplace" => "codex",
            _ => command,
        };
        Ok(Self {
            setup: DesktopJoin::new(provider, cwd)?,
            team: Desktop::new_auto(provider, cwd)?,
            card: (command == "claude").then(claude_review::Card::new),
            resolve_codex_workspace: command == "codex-marketplace",
        })
    }

    async fn for_codex_workspace(&self, context: &RequestContext<RoleServer>) -> Option<Self> {
        let host = codex_host(&context.meta).filter(|id| valid_host("codex", id))?;
        let host = host.to_owned();
        let cwd = tokio::task::spawn_blocking(move || {
            let recorded = native::codex_workspace(&host)?;
            workspace(&recorded).ok()
        })
        .await
        .ok()??;
        let mut scoped = self.clone();
        scoped.setup.cwd = cwd.clone();
        scoped.team.cwd = cwd;
        Some(scoped)
    }

    fn review_card(&self, context: &RequestContext<RoleServer>) -> Option<&claude_review::Card> {
        self.card
            .as_ref()
            .filter(|_| claude_review::advertises_card(context))
    }
}

impl ServerHandler for UnifiedDesktop {
    fn get_info(&self) -> rmcp::model::ServerInfo {
        branded_server_info(
            rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
    }

    async fn list_tools(
        &self,
        request: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        let mut tools = self
            .setup
            .list_tools(request.clone(), context.clone())
            .await?
            .tools;
        if self.setup.provider != "claude" {
            tools.retain(|tool| {
                tool.name != "wait_for_setup_review" && tool.name != claude_review::VERIFY_TOOL
            });
        }
        tools.extend(
            self.team
                .list_tools(request.clone(), context.clone())
                .await?
                .tools,
        );
        if let Some(card) = self.review_card(&context) {
            tools.extend(card.list_tools(request, context).await?.tools);
        }
        Ok(rmcp::model::ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        if matches!(
            request.name.as_ref(),
            "show_rallysmith_review" | "record_rallysmith_decision" | claude_review::PROBE_TOOL
        ) {
            if let Some(card) = self.review_card(&context) {
                return card.call_tool(request, context).await;
            }
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "Review card unavailable on this connection. Open it in Claude Desktop; the proposal remains pending.",
            )]).into());
        }
        let scoped;
        let server = if self.resolve_codex_workspace {
            if desktop_client_name(&context).as_deref() != Some("codex-mcp-client") {
                return Ok(result(Ok(error("unexpected_client"))).into());
            }
            let Some(resolved) = self.for_codex_workspace(&context).await else {
                return Ok(result(Ok(json!({"ok":false,"code":"workspace_unverified",
                    "message":"Rallysmith could not verify this Codex chat's workspace from its local session record."}))).into());
            };
            scoped = resolved;
            &scoped
        } else {
            self
        };
        if DesktopJoin::tool_router()
            .list_all()
            .iter()
            .any(|tool| tool.name == request.name)
        {
            return server.setup.call_tool(request, context).await;
        }
        server.team.call_tool(request, context).await
    }

    async fn list_resources(
        &self,
        request: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourcesResult, rmcp::ErrorData> {
        if let Some(card) = self.review_card(&context) {
            return card.list_resources(request, context).await;
        }
        Ok(rmcp::model::ListResourcesResult::with_all_items(Vec::new()))
    }

    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, rmcp::ErrorData> {
        let card = self
            .review_card(&context)
            .ok_or_else(|| rmcp::ErrorData::invalid_params("Unknown resource", None))?;
        card.read_resource(request, context).await
    }
}

impl Desktop {
    pub(crate) fn new(project: &str, provider: &str, cwd: &str) -> Result<Self, Failure> {
        if !valid_id(project) || !matches!(provider, "codex" | "claude") {
            return Err("invalid desktop project or provider".into());
        }
        let mut desktop = Self::new_auto(provider, cwd)?;
        desktop.project = Some(project.into());
        Ok(desktop)
    }

    pub(crate) fn new_auto(provider: &str, cwd: &str) -> Result<Self, Failure> {
        if !matches!(provider, "codex" | "claude") {
            return Err("invalid desktop provider".into());
        }
        Ok(Self {
            project: None,
            provider: provider.into(),
            cwd: workspace(cwd)?,
            claude_session: std::env::var("CLAUDE_CODE_SESSION_ID").ok(),
            sessions: Arc::default(),
        })
    }

    fn recover_identity(&self, host: &str, project: Option<&str>) -> Result<Value, Failure> {
        if project.is_some_and(|project| !local_account::local_id(project)) {
            return Ok(error("invalid_project_name"));
        }
        if self
            .project
            .as_deref()
            .zip(project)
            .is_some_and(|(fixed, requested)| fixed != requested)
        {
            return Ok(error("unauthorized"));
        }
        let projects = if let Some(project) = self.project.as_deref().or(project) {
            vec![project.to_owned()]
        } else {
            let root = local_account::mailboxes_dir()?;
            if !root.try_exists()? {
                return Ok(error("chat_not_bound"));
            }
            let mut projects = Vec::new();
            for entry in std::fs::read_dir(root)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                if let Some(name) = entry
                    .file_name()
                    .to_str()
                    .filter(|name| local_account::local_id(name))
                {
                    projects.push(name.to_owned());
                }
            }
            projects
        };
        let mut identities = Vec::new();
        for project in projects {
            if let Ok(Some(pilot)) = self.resolve(&project, host) {
                let identity = native::identity(&pilot, Some(&project))?;
                if identity["ok"] == true {
                    identities.push(identity["identity"].clone());
                }
            }
        }
        match identities.len() {
            0 => Ok(error("chat_not_bound")),
            1 => Ok(json!({"ok":true,"identity":identities.remove(0)})),
            _ => Ok(
                json!({"ok":false,"code":"ambiguous_chat_identity","identities":identities,
                "message":"This chat has more than one saved binding. Call get_my_identity with the project for your current task."}),
            ),
        }
    }

    fn resolve(&self, project: &str, host: &str) -> Result<Option<Pilot>, Failure> {
        let c = owner_connection(project)?;
        if !registry_exists(&c)? {
            return Ok(None);
        }
        let registered: Option<(String, String, String)> = c.query_row(
            "SELECT b.team,b.participant,b.binding_id
             FROM chat_bindings b JOIN desktop_chat_bindings d USING(binding_id)
             WHERE b.project=?1 AND b.provider=?2 AND b.cwd=?3 AND d.host_identity=?4 AND b.state='created'",
            params![project, self.provider, self.cwd, host],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        let Some((team, who, binding)) = registered else {
            return Ok(None);
        };
        // Rules fetch and acknowledgment share a session scoped to this chat binding.
        // Keeping the credential also preserves the normal reconnect requirement after rotation.
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| "desktop session unavailable")?;
        let key = (project.to_owned(), binding.clone());
        if let Some(pilot) = sessions.get(&key) {
            pilot.connection()?;
            return Ok(Some(pilot.clone()));
        }
        let pilot = load_bound_pilot(project, &team, &who, &binding)?;
        sessions.insert(key, pilot.clone());
        Ok(Some(pilot))
    }
}

#[tool_handler(router = Pilot::tool_router())]
impl ServerHandler for Desktop {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let (client, host) = if self.provider == "codex" {
            ("codex-mcp-client", codex_host(&context.meta))
        } else {
            ("claude-code", self.claude_session.as_deref())
        };
        if desktop_client_name(&context).as_deref() != Some(client) {
            return Ok(result(Ok(error("unexpected_client"))).into());
        }
        let Some(host) = host.filter(|id| valid_host(&self.provider, id)) else {
            return Ok(result(Ok(error("missing_host_identity"))).into());
        };
        let host = host.to_owned();
        if request.name == "generate_ids" {
            let generated = serde_json::from_value::<ids::Generate>(json!(
                request.arguments.clone().unwrap_or_default()
            ))
            .map(ids::generate)
            .unwrap_or_else(|_| error("invalid_request"));
            return Ok(result(Ok(generated)).into());
        }
        if request.name == "get_my_identity" {
            let arguments = request.arguments.clone().unwrap_or_default();
            let Ok(identity) = serde_json::from_value::<IdentityRequest>(json!(arguments)) else {
                return Ok(result(Ok(error("invalid_request"))).into());
            };
            let desktop = self.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                desktop
                    .recover_identity(&host, identity.project.as_deref())
                    .unwrap_or_else(|_| error("identity_unavailable"))
            })
            .await
            .map_err(|_| rmcp::ErrorData::internal_error("operation unavailable", None))?;
            return Ok(result(Ok(outcome)).into());
        }
        let project = match &self.project {
            Some(project) => project.clone(),
            None => match request
                .arguments
                .as_ref()
                .and_then(|args| args.get("project"))
                .and_then(Value::as_str)
            {
                Some(project) if local_account::local_id(project) => project.to_owned(),
                _ => return Ok(result(Ok(error("unauthorized"))).into()),
            },
        };
        let onboarding = if request.name == "onboard_team_member" {
            request.arguments.as_ref().and_then(|args| {
                serde_json::from_value::<rules::MemberOnboarding>(json!(args))
                    .ok()
                    .filter(|r| r.project == project && valid_id(&r.team) && r.claim_id.is_some())
            })
        } else {
            None
        };
        let desktop = self.clone();
        let pilot = match tokio::task::spawn_blocking(move || {
            let pilot = desktop
                .resolve(&project, &host)
                .map_err(|_| "unauthorized")?;
            if pilot.is_some() {
                return Ok(pilot);
            }
            if let Some(onboarding) = onboarding {
                let unverified = if desktop.provider == "claude" {
                    "claude_startup_unverified"
                } else {
                    "codex_startup_unverified"
                };
                let claim = onboarding.claim_id.as_deref().ok_or(unverified)?;
                match bind_onboarding_launch(
                    &project,
                    &onboarding.team,
                    claim,
                    &host,
                    &desktop.cwd,
                    &desktop.provider,
                )
                .map_err(|_| unverified)?
                {
                    LaunchBinding::Bound => return desktop.resolve(&project, &host).map_err(|_| "unauthorized"),
                    LaunchBinding::Pending => return Err("launch_registration_pending"),
                    LaunchBinding::Unverified => {}
                }
                // Another request from this chat may have finished registering it.
                return match desktop
                    .resolve(&project, &host)
                    .map_err(|_| "unauthorized")?
                {
                    Some(pilot) => Ok(Some(pilot)),
                    None => Err(unverified),
                };
            }
            Ok(None)
        })
        .await
        .map_err(|_| rmcp::ErrorData::internal_error("operation unavailable", None))?
        {
            Ok(Some(pilot)) => pilot,
            Ok(None) => return Ok(result(Ok(error("chat_not_bound"))).into()),
            Err("launch_registration_pending") => return Ok(result(Ok(json!({
                "ok": false, "code": "launch_registration_pending", "retry_after_seconds": 5,
                "next_step": "Wait five seconds and retry onboard_team_member with the same claim, up to three times. If it remains pending, tell the manager to record the ID from the existing native launch. Keep this chat and reservation."
            }))).into()),
            Err(code @ ("codex_startup_unverified" | "claude_startup_unverified")) => return Ok(result(Ok(json!({
                "ok": false, "code": code,
                "next_step": "Reconcile this existing member chat and reservation. Check that the host saved its exact approved title as well as its launch, project and checkout. If the title is missing or wrong, use the host's native rename tool to restore the approved title on this same chat, then retry onboarding. If any other launch evidence is missing, report the blocker and preserve the reservation."
            }))).into()),
            Err(code) => return Ok(result(Ok(error(code))).into()),
        };
        Pilot::tool_router()
            .call(ToolCallContext::new(&pilot, request, context))
            .await
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    fn body(response: CallToolResponse) -> Value {
        let CallToolResponse::Complete(response) = response else {
            panic!("expected completed error response")
        };
        let response = serde_json::to_value(response).unwrap();
        serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn native_review_accepts_owner_response_after_six_minutes() {
        let started = tokio::time::Instant::now();
        let answer = wait_for_review(
            async {
                tokio::time::sleep(Duration::from_secs(360)).await;
                Ok::<_, ()>(rmcp::model::ClientResult::ElicitResult(
                    serde_json::from_value(
                        json!({"action":"accept","content":{"1_rules":"Reviewed policy"}}),
                    )
                    .unwrap(),
                ))
            },
            std::future::pending(),
        )
        .await
        .unwrap();
        assert_eq!(
            tokio::time::Instant::now() - started,
            Duration::from_secs(360)
        );
        assert_eq!(
            codex_decision(&answer).unwrap()["review"]["1_rules"],
            "Reviewed policy"
        );
    }

    #[tokio::test]
    async fn native_review_reports_transport_failure_and_invalid_host_result() {
        let failed = wait_for_review(
            async { Err::<rmcp::model::ClientResult, _>(()) },
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(body(failed)["reason"], "host_request_failed");
        let invalid = wait_for_review(
            async {
                Ok::<_, ()>(rmcp::model::ClientResult::EmptyResult(
                    rmcp::model::EmptyObject {},
                ))
            },
            std::future::pending(),
        )
        .await
        .unwrap_err();
        let invalid = body(invalid);
        assert_eq!(invalid["code"], "review_unavailable");
        assert_eq!(invalid["reason"], "invalid_host_response");
        let cancel = serde_json::from_value(json!({"action":"cancel"})).unwrap();
        assert_eq!(
            body(codex_decision(&cancel).unwrap_err())["reason"],
            "cancelled"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn native_review_cancellation_wins_over_late_approval() {
        let response = wait_for_review(
            async {
                tokio::time::sleep(Duration::from_secs(360)).await;
                Ok::<_, ()>(rmcp::model::ClientResult::ElicitResult(
                    serde_json::from_value(json!({"action":"accept","content":{}})).unwrap(),
                ))
            },
            async {
                tokio::time::sleep(Duration::from_secs(1)).await;
            },
        )
        .await
        .unwrap_err();
        assert_eq!(body(response)["reason"], "cancelled");
        // A response ready in the same poll must not override cancellation.
        let simultaneous = wait_for_review(
            async {
                Ok::<_, ()>(rmcp::model::ClientResult::ElicitResult(
                    serde_json::from_value(json!({"action":"accept","content":{}})).unwrap(),
                ))
            },
            async {},
        )
        .await
        .unwrap_err();
        assert_eq!(body(simultaneous)["reason"], "cancelled");
    }

    #[test]
    fn inline_review_survives_reading_delay_but_expires_and_cannot_replay() {
        let now = Instant::now();
        let binding = [9; 32];
        let state = random_id().unwrap();
        let round = || {
            ReviewRound {
            state: Some(state.clone()),
            responses: Some(serde_json::from_value(json!({"owner_review":{"action":"accept","content":{"1_rules":"Reviewed policy"}}})).unwrap()),
        }
        };
        let seed = || {
            PENDING_REVIEWS
                .get_or_init(Default::default)
                .lock()
                .unwrap()
                .insert(
                    state.clone(),
                    PendingReview::new(binding, ReviewPhase::CodexReview, now),
                );
        };
        seed();
        assert!(take_review_at(round(), [8; 32], now + Duration::from_secs(360)).is_err());
        let (_, decision) =
            take_review_at(round(), binding, now + Duration::from_secs(360)).unwrap();
        assert_eq!(decision["decision"], "Yes");
        assert!(take_review_at(round(), binding, now + Duration::from_secs(360)).is_err());
        seed();
        let expired = take_review_at(round(), binding, now + Duration::from_secs(24 * 60 * 60))
            .err()
            .expect("expired review rejected");
        let expired = body(expired);
        assert_eq!(expired["code"], "review_expired");
        assert_eq!(expired["reason"], "expired");
        assert!(take_review_at(round(), binding, now).is_err());
    }
}
