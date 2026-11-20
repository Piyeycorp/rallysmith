//! Review cards run on Claude Desktop's UI connection. Only the original
//! project connection can consume a decision and perform a Rallysmith action.
use super::*;
use rmcp::{
    RoleServer, ServerHandler,
    model::{
        CallToolResponse, ErrorData, ListResourcesResult, MetaObject, PaginatedRequestParams,
        ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
        ResourceContents, ServerCapabilities, ServerInfo,
    },
    service::RequestContext,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const URI: &str = "ui://rallysmith-desktop-review/review.html";
const MIME: &str = "text/html;profile=mcp-app";
// Allow time to read the full policy; stale or changed snapshots are still
// rejected by the originating operation before any publication or setup.
const TTL: i64 = 24 * 60 * 60;
pub(crate) const CONNECTOR_NAME: &str = "rallysmith-review";
const CONNECTOR_TITLE: &str = "Rallysmith Review";
const REVIEW_TOOL: &str = "show_rallysmith_review";
pub(crate) const PROBE_TOOL: &str = "probe_rallysmith_review";
pub(crate) const VERIFY_TOOL: &str = "verify_rallysmith_review";
const SETUP_WAIT: Duration = Duration::from_secs(120);
const PROBE_DOMAIN: &[u8] = b"rallysmith review probe v1\0";
const OPEN_DOMAIN: &[u8] = b"rallysmith review open v1\0";

pub(crate) fn advertises_card(context: &RequestContext<RoleServer>) -> bool {
    let capabilities = match context.peer.peer_info() {
        Some(peer) => Some(peer.capabilities.clone()),
        None => context.meta.client_capabilities(),
    };
    capabilities
        .and_then(|capabilities| capabilities.extensions)
        .is_some_and(|extensions| extensions.contains_key("io.modelcontextprotocol/ui"))
}

#[derive(Debug)]
struct ReviewFailure {
    step: &'static str,
    error: Box<dyn std::error::Error>,
}

impl ReviewFailure {
    fn at<E: Into<Box<dyn std::error::Error>>>(step: &'static str) -> impl FnOnce(E) -> Self {
        move |error| Self {
            step,
            error: error.into(),
        }
    }

    fn diagnostic(&self) -> Value {
        let mut diagnostic = json!({"step": self.step});
        let mut error = self.error.as_ref();
        if let Some(storage) = error.downcast_ref::<local_account::StorageFailure>() {
            diagnostic["storage_step"] = json!(storage.step);
            error = std::error::Error::source(storage).unwrap_or(error);
        }
        if let Some(error) = error.downcast_ref::<std::io::Error>() {
            diagnostic["io_kind"] = json!(format!("{:?}", error.kind()));
            diagnostic["os_error"] = json!(error.raw_os_error());
            if error.raw_os_error().is_none()
                && error.kind() == std::io::ErrorKind::PermissionDenied
            {
                match error.to_string().as_str() {
                    "unsafe storage ancestor" => {
                        diagnostic["storage_check"] = json!("unsafe_ancestor")
                    }
                    "storage permissions are not account-private" => {
                        diagnostic["storage_check"] = json!("account_private_acl")
                    }
                    _ => {}
                }
            }
        }
        if let Some(rusqlite::Error::SqliteFailure(error, _)) =
            error.downcast_ref::<rusqlite::Error>()
        {
            diagnostic["sqlite_error"] = json!(error.extended_code);
        }
        diagnostic
    }
}

impl std::fmt::Display for ReviewFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.step)
    }
}

impl std::error::Error for ReviewFailure {}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    #[test]
    fn reports_numeric_codes_without_error_text() {
        let os_failure = ReviewFailure::at("prepare_storage")(std::io::Error::from_raw_os_error(5));
        assert_eq!(os_failure.diagnostic()["os_error"], 5);
        let sqlite_failure = ReviewFailure::at("insert_review")(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("private error text".into()),
        ));
        assert_eq!(
            sqlite_failure.diagnostic(),
            json!({"step": "insert_review", "sqlite_error": rusqlite::ffi::SQLITE_BUSY})
        );
    }
}

fn db() -> Result<Connection, ReviewFailure> {
    let path = local_account::ensure_database().map_err(ReviewFailure::at("prepare_storage"))?;
    let db = connect(&path).map_err(ReviewFailure::at("open_review_database"))?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(ReviewFailure::at("set_busy_timeout"))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS reviews (
             id TEXT PRIMARY KEY, scope TEXT UNIQUE NOT NULL, binding TEXT NOT NULL,
             workspace TEXT NOT NULL, message TEXT NOT NULL, expires INTEGER NOT NULL,
             proof TEXT, decision TEXT, changes TEXT, route TEXT
         )",
    )
    .map_err(ReviewFailure::at("prepare_review_table"))?;
    Ok(db)
}

fn random() -> Result<String, Box<dyn std::error::Error>> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "review randomness unavailable")?;
    Ok(hex::encode(bytes))
}

fn hash(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn digest(value: &Value) -> String {
    hash(value.to_string().as_bytes())
}

fn review_scope(workspace: &str, origin: &Value) -> String {
    digest(&json!([workspace, origin]))
}

#[derive(Deserialize, Serialize)]
struct ReviewRoute {
    origin: String,
    key: String,
}

fn route_origin(workspace: &str, host: &str) -> String {
    digest(&json!([workspace, host]))
}

fn read_route(id: &str) -> Result<Option<ReviewRoute>, Box<dyn std::error::Error>> {
    if !valid_id(id) {
        return Ok(None);
    }
    let path = local_account::existing_database_path()?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(500))?;
    let route: Option<Option<String>> = db
        .query_row(
            "SELECT route FROM reviews WHERE id=?1 AND expires>unixepoch() AND decision IS NULL",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(route
        .flatten()
        .map(|route| serde_json::from_str(&route))
        .transpose()?)
}

fn route_mac(domain: &[u8], key: &str, id: &str, instance: &str) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key.as_bytes()).expect("HMAC accepts any key length");
    mac.update(domain);
    mac.update(id.as_bytes());
    mac.update(instance.as_bytes());
    mac
}

fn route_proof(domain: &[u8], key: &str, id: &str, instance: &str) -> String {
    let tag = route_mac(domain, key, id, instance).finalize().into_bytes();
    format!("{instance}.{}", hex::encode(tag))
}

fn proven_instance<'a>(domain: &[u8], key: &str, id: &str, proof: &'a str) -> Option<&'a str> {
    let (instance, tag) = proof.split_once('.')?;
    let mut bytes = [0; 32];
    (valid_id(instance)
        && hex::decode_to_slice(tag, &mut bytes).is_ok()
        && route_mac(domain, key, id, instance)
            .verify_slice(&bytes)
            .is_ok())
    .then_some(instance)
}

fn valid_decision(decision: &str, changes: Option<&str>) -> bool {
    match (decision, changes) {
        ("approve", None) => true,
        ("request_changes", Some(text)) => !text.is_empty() && text.len() <= 2000,
        _ => false,
    }
}

enum Review {
    Pending(String),
    Approved,
    Changes(String),
}

fn review(
    workspace: &str,
    host: &str,
    origin: &Value,
    binding: &[u8; 32],
    message: &str,
) -> Result<Review, ReviewFailure> {
    if message.is_empty() || message.len() > 20_000 {
        return Err(ReviewFailure::at("validate_message")(
            "invalid review message",
        ));
    }
    let scope = review_scope(workspace, origin);
    let binding = hex::encode(binding);
    let mut db = db()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(ReviewFailure::at("begin_review_transaction"))?;
    let has_route: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('reviews') WHERE name='route')",
            [],
            |row| row.get(0),
        )
        .map_err(ReviewFailure::at("check_review_route"))?;
    if !has_route {
        tx.execute("ALTER TABLE reviews ADD COLUMN route TEXT", [])
            .map_err(ReviewFailure::at("prepare_review_route"))?;
    }
    tx.execute("DELETE FROM reviews WHERE expires <= unixepoch()", [])
        .map_err(ReviewFailure::at("expire_reviews"))?;
    let previous: Option<(String, String, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT id,binding,decision,changes FROM reviews WHERE scope=?1",
            [&scope],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(ReviewFailure::at("find_review"))?;
    let result = match previous {
        Some((id, previous, decision, changes)) if previous == binding => match decision.as_deref()
        {
            None => Review::Pending(id),
            Some("approve") => {
                tx.execute("DELETE FROM reviews WHERE id=?1", [id])
                    .map_err(ReviewFailure::at("consume_review"))?;
                Review::Approved
            }
            Some("request_changes") => {
                tx.execute("DELETE FROM reviews WHERE id=?1", [id])
                    .map_err(ReviewFailure::at("consume_review"))?;
                Review::Changes(changes.ok_or_else(|| {
                    ReviewFailure::at("read_decision")("missing requested changes")
                })?)
            }
            _ => {
                return Err(ReviewFailure::at("read_decision")(
                    "invalid review decision",
                ));
            }
        },
        _ => {
            tx.execute("DELETE FROM reviews WHERE scope=?1", [&scope])
                .map_err(ReviewFailure::at("replace_review"))?;
            let count: i64 = tx
                .query_row("SELECT count(*) FROM reviews", [], |row| row.get(0))
                .map_err(ReviewFailure::at("count_reviews"))?;
            if count >= 128 {
                return Err(ReviewFailure::at("review_limit")(
                    "too many outstanding reviews",
                ));
            }
            let id = chats::random_id().map_err(ReviewFailure::at("generate_review_id"))?;
            tx.execute(
                "INSERT INTO reviews (id,scope,binding,workspace,message,expires)
                 VALUES (?1,?2,?3,?4,?5,unixepoch()+?6)",
                params![id, scope, binding, workspace, message, TTL],
            )
            .map_err(ReviewFailure::at("insert_review"))?;
            Review::Pending(id)
        }
    };
    if let Review::Pending(id) = &result {
        let route = ReviewRoute {
            origin: route_origin(workspace, host),
            key: random().map_err(ReviewFailure::at("prepare_review_route"))?,
        };
        let encoded =
            serde_json::to_string(&route).map_err(ReviewFailure::at("prepare_review_route"))?;
        tx.execute(
            "UPDATE reviews SET route=?1 WHERE id=?2
             AND (route IS NULL OR json_extract(route,'$.origin') IS NOT ?3)",
            params![encoded, id, route.origin],
        )
        .map_err(ReviewFailure::at("prepare_review_route"))?;
    }
    tx.commit().map_err(ReviewFailure::at("commit_review"))?;
    Ok(result)
}

pub(crate) fn require(
    workspace: &str,
    host: &str,
    origin: Value,
    binding: [u8; 32],
    message: &str,
) -> Result<(), CallToolResponse> {
    if let Some(error) = chats::review_size_error(message) {
        return Err(error);
    }
    match review(workspace, host, &origin, &binding, message) {
        Ok(Review::Approved) => Ok(()),
        Ok(Review::Changes(changes)) => Err(result(Ok(json!({
            "ok": false, "code": "changes_requested", "changes": changes,
        })))
        .into()),
        Ok(Review::Pending(id)) => {
            let setup = matches!(
                origin.get(0).and_then(Value::as_str),
                Some("create_manager_project" | "join_manager_project")
            );
            let next_step = if setup {
                "If the call succeeds, ask the owner to use the card, then call wait_for_setup_review once on the original project connection with this review ID. Keep this turn open. If it reports decision_recorded, repeat the original operation once in this chat with identical arguments. If the wait times out, explain that the card is still available and ask the owner to continue in chat after using it. If the card is unavailable or the wait is cancelled, stop. Only the card records a decision. Do not claim the card appeared based on the tool result."
            } else {
                "If the call succeeds, use the native AskUserQuestion tool in the same turn. Ask 'Use the Rallysmith review card first. Ready to continue?' with Continue and Stop as the choices. If AskUserQuestion is unavailable, ask the owner to continue in chat after using the card. On Continue, repeat the original operation once with identical arguments in this chat. If it is still pending, ask the owner to use the card and wait for them to continue again. Stop if the owner chooses Stop, dismisses the question, or reports the card is unavailable. If the review tool fails, report the problem and stop. Only the card records the owner decision. Do not claim the card appeared based on the tool result."
            };
            Err(CallToolResult::success(vec![ContentBlock::text(
                json!({
                    "ok": false, "code": "review_pending", "review_id": id,
                    "review_tool": format!("mcp__{CONNECTOR_NAME}__{REVIEW_TOOL}"),
                    "review_route": {
                        "connector": CONNECTOR_TITLE, "tool": REVIEW_TOOL,
                        "mcpb_manifest_name": CONNECTOR_NAME,
                        "direct_registration_key": CONNECTOR_NAME,
                        "probe_tool": PROBE_TOOL,
                        "verify_tool": VERIFY_TOOL,
                    },
                    "next_step": format!(
                        "Find exactly one connected local Rallysmith Review source. If the host verifies its installed manifest or legacy registration ID and associates review_route.tool with that source, call its opener with this review ID. If the host hides that association, discover review_route.probe_tool and review_route.tool together from the same local Desktop connector and callable namespace. Call the probe with only this review ID, then pass its route_proof and this review ID to review_route.verify_tool on this originating project connection. Require state verified before calling the opener with this review ID and the returned open_proof. A display label or alias alone cannot verify the route. If a source is ambiguous, the probe or verification fails, or the host denies access, leave the review pending and stop. {next_step}"
                    ),
                })
                .to_string(),
            )])
            .into())
        }
        Err(failure) => {
            let mut response = error("review_unavailable");
            if std::env::var("RALLYSMITH_MCP_LOG").as_deref() == Ok("1") {
                response["diagnostic"] = failure.diagnostic();
            }
            Err(result(Ok(response)).into())
        }
    }
}

fn setup_decision_recorded(
    id: &str,
    scopes: &[String; 2],
) -> Result<Option<bool>, Box<dyn std::error::Error>> {
    let path = local_account::database_path()?;
    private_storage::check(&path)?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(500))?;
    Ok(db
        .query_row(
            "SELECT decision IS NOT NULL FROM reviews
             WHERE id=?1 AND scope IN (?2,?3) AND expires > unixepoch()",
            params![id, scopes[0], scopes[1]],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RouteVerification {
    review_id: String,
    route_proof: String,
}

pub(crate) async fn verify_route(
    workspace: &str,
    host: &str,
    request: RouteVerification,
) -> CallToolResult {
    let origin = route_origin(workspace, host);
    let proof = tokio::task::spawn_blocking(move || {
        let route = read_route(&request.review_id).ok().flatten()?;
        if route.origin != origin {
            return None;
        }
        let instance = proven_instance(
            PROBE_DOMAIN,
            &route.key,
            &request.review_id,
            &request.route_proof,
        )?;
        Some(route_proof(
            OPEN_DOMAIN,
            &route.key,
            &request.review_id,
            instance,
        ))
    })
    .await
    .ok()
    .flatten();
    result(Ok(match proof {
        Some(open_proof) => json!({"ok":true,"state":"verified","open_proof":open_proof}),
        None => error("review_unavailable"),
    }))
}

pub(crate) async fn wait_for_setup_decision(
    workspace: &str,
    host: &str,
    id: String,
    context: &RequestContext<RoleServer>,
) -> CallToolResult {
    if !valid_id(&id) {
        return result(Ok(error("review_unavailable")));
    }
    let scopes = Arc::new(
        ["create_manager_project", "join_manager_project"]
            .map(|operation| review_scope(workspace, &json!([operation, host]))),
    );
    let id = Arc::new(id);
    let wait = async {
        loop {
            let id = id.clone();
            let scopes = scopes.clone();
            let recorded = tokio::task::spawn_blocking(move || {
                setup_decision_recorded(&id, &scopes).ok().flatten()
            })
            .await;
            match recorded {
                Ok(Some(true)) => {
                    return json!({
                        "ok": true, "state": "decision_recorded",
                        "next_step": "Repeat the original operation once with identical arguments in this chat."
                    });
                }
                Ok(Some(false)) => tokio::time::sleep(Duration::from_millis(500)).await,
                _ => return error("review_unavailable"),
            }
        }
    };
    let response = tokio::select! {
        biased;
        _ = context.ct.cancelled() => error("review_wait_cancelled"),
        outcome = tokio::time::timeout(SETUP_WAIT, wait) => outcome.unwrap_or_else(|_| {
            json!({
                "ok": false, "code": "review_wait_timed_out",
                "next_step": "The review is still available. Ask the owner to continue in this chat after using the card."
            })
        }),
    };
    result(Ok(response))
}

#[derive(Clone)]
pub(crate) struct Card {
    proofs: Arc<Mutex<HashMap<String, String>>>,
    route_instance: Option<Arc<str>>,
}

impl Card {
    pub(crate) fn new() -> Self {
        Self {
            proofs: Arc::new(Mutex::new(HashMap::new())),
            route_instance: chats::random_id().ok().map(Arc::from),
        }
    }

    fn probe(&self, id: &str) -> Option<String> {
        let instance = self.route_instance.as_deref()?;
        let route = read_route(id).ok().flatten()?;
        Some(route_proof(PROBE_DOMAIN, &route.key, id, instance))
    }

    fn accepts_open_proof(&self, id: &str, proof: &str) -> bool {
        let Some(instance) = self.route_instance.as_deref() else {
            return false;
        };
        read_route(id).ok().flatten().is_some_and(|route| {
            proven_instance(OPEN_DOMAIN, &route.key, id, proof) == Some(instance)
        })
    }

    fn open(&self, id: &str) -> Result<Option<(String, String)>, Box<dyn std::error::Error>> {
        let mut proofs = self.proofs.lock().map_err(|_| "review lock unavailable")?;
        let mut db = db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Reopening the same active card in one server must not invalidate the
        // approval button on an earlier rendering of that card.
        proofs.retain(|key, _| tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM reviews WHERE id=?1 AND expires>unixepoch() AND decision IS NULL)",
            [key], |row| row.get::<_, bool>(0),
        ).unwrap_or(false));
        let proof = match proofs.get(id) {
            Some(proof) => proof.clone(),
            None => random()?,
        };
        let message = tx
            .query_row(
                "UPDATE reviews SET proof=?1
             WHERE id=?2 AND expires > unixepoch() AND decision IS NULL
             RETURNING message",
                params![hash(proof.as_bytes()), id],
                |row| row.get(0),
            )
            .optional()?;
        tx.commit()?;
        if message.is_some() {
            proofs.insert(id.to_owned(), proof.clone());
        }
        Ok(message.map(|message| (message, proof)))
    }

    fn decide(&self, req: Decision) -> Result<bool, Box<dyn std::error::Error>> {
        let changes = req.changes.as_deref().map(str::trim);
        if !valid_decision(&req.decision, changes) {
            return Ok(false);
        }
        Ok(db()?.execute(
            "UPDATE reviews SET decision=?1,changes=?2
             WHERE id=?3 AND proof=?4
             AND expires > unixepoch()
             AND (decision IS NULL OR (decision=?1 AND changes IS ?2))",
            params![
                req.decision,
                changes,
                req.review_id,
                hash(req.proof.as_bytes())
            ],
        )? == 1)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReviewRef {
    review_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OpenReviewRef {
    review_id: String,
    open_proof: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Decision {
    review_id: String,
    proof: String,
    decision: String,
    changes: Option<String>,
}

#[tool_router]
impl Card {
    #[tool(
        description = "Read a proof that this local connector can see the specified pending review. This does not open a card or record a decision.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn probe_rallysmith_review(
        &self,
        Parameters(req): Parameters<ReviewRef>,
    ) -> CallToolResult {
        let card = self.clone();
        let proof = tokio::task::spawn_blocking(move || card.probe(&req.review_id))
            .await
            .ok()
            .flatten();
        result(Ok(match proof {
            Some(route_proof) => json!({"ok":true,"route_proof":route_proof}),
            None => error("review_unavailable"),
        }))
    }

    #[tool(
        description = "Show a pending Rallysmith owner review card. Use the review_id returned by the original operation."
    )]
    async fn show_rallysmith_review(
        &self,
        Parameters(req): Parameters<OpenReviewRef>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if !advertises_card(&context) {
            return CallToolResult::error(vec![ContentBlock::text("Review card unavailable.")]);
        }
        if req
            .open_proof
            .as_ref()
            .is_some_and(|proof| !self.accepts_open_proof(&req.review_id, proof))
        {
            return CallToolResult::error(vec![ContentBlock::text(
                "Review connection could not be verified.",
            )]);
        }
        match self.open(&req.review_id) {
            Ok(Some((message, proof))) => CallToolResult::success(vec![ContentBlock::text(
                "Review pending. Wait for the owner to choose on the card.",
            )])
            .with_meta(Some(MetaObject(serde_json::Map::from_iter([(
                "rallysmithReview".into(),
                json!({"title": message.lines().next().unwrap_or("Review your team"),
                       "message": message, "proof": proof, "review_id": req.review_id}),
            )])))),
            _ => CallToolResult::error(vec![ContentBlock::text("Review unavailable.")]),
        }
    }

    #[tool(description = "Record a decision from the Rallysmith review card.")]
    async fn record_rallysmith_decision(
        &self,
        Parameters(req): Parameters<Decision>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if !advertises_card(&context) {
            return CallToolResult::error(vec![ContentBlock::text("Review card unavailable.")]);
        }
        let message = if req.decision == "approve" {
            "Approval recorded."
        } else {
            "Changes requested."
        };
        match self.decide(req) {
            Ok(true) => CallToolResult::success(vec![ContentBlock::text(message)]),
            _ => CallToolResult::error(vec![ContentBlock::text(
                "This review is no longer available.",
            )]),
        }
    }
}

#[rmcp::tool_handler]
impl ServerHandler for Card {
    fn get_info(&self) -> ServerInfo {
        let mut info = branded_server_info(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        );
        info.server_info.name = CONNECTOR_NAME.into();
        info.server_info.title = Some(CONNECTOR_TITLE.into());
        info
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, ErrorData> {
        let mut tools = Self::tool_router().list_all();
        for tool in &mut tools {
            if tool.name == PROBE_TOOL {
                continue;
            }
            let visibility = if tool.name == "record_rallysmith_decision" {
                "app"
            } else {
                "model"
            };
            tool.meta = Some(MetaObject(serde_json::Map::from_iter([(
                "ui".into(),
                json!({"resourceUri": URI, "visibility": [visibility]}),
            )])));
        }
        Ok(rmcp::model::ListToolsResult::with_all_items(tools))
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new(URI, "Rallysmith owner review").with_mime_type(MIME),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri != URI {
            return Err(ErrorData::invalid_params("Unknown resource", None));
        }
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(include_str!("claude_review.html"), URI).with_mime_type(MIME),
        ])
        .into())
    }
}
