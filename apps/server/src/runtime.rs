//! Explicit scoped task reports and read-only, access-filtered runtime snapshots.
use super::*;
use std::io::Write;
type Failure = Box<dyn std::error::Error>;
const CONTRACT: &str = "0.8";
const COLUMNS: [&str; 6] = [
    "backlog",
    "todo",
    "in_progress",
    "in_review",
    "done",
    "deferred",
];
const WORKSPACE_PROJECT_LIMIT: usize = 32;
// The colon is outside the public artifact_type grammar. The suffix binds
// this private artifact to one team and task in its project.
pub(super) const TASK_ARTIFACT_PREFIX: &str = "task-completion:";

fn task_artifact_type(team: &str, task: &str) -> String {
    format!("{TASK_ARTIFACT_PREFIX}{team}:{task}")
}
/// Reserved sender/actor for owner actions taken in the local workspace app.
pub(super) const OWNER_ID: &str = "c7bd9f98-536d-4dd7-b35c-38e4cd944739";
const OWNER_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS runtime_owner_actions(seq INTEGER PRIMARY KEY AUTOINCREMENT,project TEXT NOT NULL,team TEXT NOT NULL,task_id TEXT NOT NULL,field TEXT NOT NULL,before TEXT,after TEXT,revision INTEGER NOT NULL,at TEXT NOT NULL);";
#[path = "activity.rs"]
mod activity;
#[path = "workspace_admin.rs"]
pub(crate) mod admin;
#[path = "workspace_server.rs"]
mod server;
pub(super) fn create_schema(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(admin::SCHEMA)?;
    // Keep schema-4 history tables for lossless project snapshots. Their old
    // feature-permission rows no longer govern board access or task authority.
    c.execute_batch("CREATE TABLE IF NOT EXISTS runtime_grants(project TEXT NOT NULL,team TEXT NOT NULL,participant TEXT NOT NULL,action TEXT NOT NULL,revoked INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(project,team,participant,action));
    CREATE TABLE IF NOT EXISTS runtime_grant_approvals(project TEXT NOT NULL,team TEXT NOT NULL,roster_revision INTEGER NOT NULL,approved_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')));
    CREATE TABLE IF NOT EXISTS runtime_tasks(project TEXT NOT NULL,team TEXT NOT NULL,task_id TEXT NOT NULL,owner TEXT NOT NULL,revision INTEGER NOT NULL,record TEXT NOT NULL,PRIMARY KEY(project,team,task_id));
    CREATE TABLE IF NOT EXISTS runtime_task_requests(project TEXT NOT NULL,team TEXT NOT NULL,actor TEXT NOT NULL,request_id TEXT NOT NULL,payload TEXT NOT NULL,response TEXT NOT NULL,PRIMARY KEY(project,team,actor,request_id));
    CREATE TABLE IF NOT EXISTS runtime_task_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,project TEXT NOT NULL,team TEXT NOT NULL,task_id TEXT NOT NULL,actor TEXT NOT NULL,state TEXT NOT NULL,revision INTEGER NOT NULL,at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')));")
}
fn now(tx: &Transaction<'_>) -> rusqlite::Result<String> {
    tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
        r.get(0)
    })
}
fn auth(
    tx: &Transaction<'_>,
    p: &Pilot,
    project: &str,
    team: &str,
    action: &str,
) -> rusqlite::Result<Result<String, Value>> {
    if !valid_id(project) || !valid_id(team) {
        return Ok(Err(error("invalid_request")));
    }
    let actor = match rules::authorize(tx, p, project, team, "read")? {
        Ok(a) => a.id,
        Err(e) => return Ok(Err(e)),
    };
    // Board access is intrinsic to active team membership. Task management is
    // the manager's role; task updates are further restricted to owner/manager.
    let allowed = match action {
        "view" | "work_tasks" => true,
        "manage_tasks" => manager(tx, project, team, &actor)?,
        _ => false,
    };
    Ok(if allowed {
        Ok(actor)
    } else {
        Err(error("unauthorized"))
    })
}
fn manager(tx: &Transaction<'_>, project: &str, team: &str, actor: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM teams WHERE project=?1 AND team=?2 AND manager=?3)",
        params![project, team, actor],
        |r| r.get(0),
    )
}
fn active(tx: &Transaction<'_>, project: &str, team: &str, who: &str) -> rusqlite::Result<bool> {
    tx.query_row("SELECT EXISTS(SELECT 1 FROM team_members m JOIN participants p ON p.project=m.project AND p.id=m.participant WHERE m.project=?1 AND m.team=?2 AND m.participant=?3 AND m.active=1 AND p.revoked=0 AND p.expires_at>unixepoch())",params![project,team,who],|r|r.get(0))
}

// Keep recorded evidence from removed peers visible to the dashboard owner.
// Agent reads and evidence submitted with new reports still require an active peer.
fn history_peer(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    peer: &str,
    owner_history: bool,
) -> rusqlite::Result<bool> {
    let current = active(tx, project, team, peer)?;
    if current || !owner_history {
        return Ok(current);
    }
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM team_members m JOIN participants p
         ON p.project=m.project AND p.id=m.participant
         WHERE m.project=?1 AND m.team=?2 AND m.participant=?3 AND m.active=0 AND p.revoked=1)",
        params![project, team, peer],
        |r| r.get(0),
    )
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordTask {
    project: String,
    team: String,
    task_id: String,
    request_id: String,
    title: String,
    goal: String,
    owner: String,
    scope: String,
    acceptance_criteria: Vec<String>,
    /// Optional initial lane: `backlog` or `todo` (default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<String>,
}
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Evidence {
    kind: String,
    id: String,
}
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CompletionArtifact {
    /// Fresh UUID for this task's private evidence. Preserve it on unchanged retries.
    artifact_id: String,
    /// Nonempty evidence bytes in hexadecimal, up to 16 KiB decoded.
    #[serde(skip_serializing)]
    content_hex: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateTask {
    project: String,
    team: String,
    task_id: String,
    request_id: String,
    expected_revision: i64,
    status: String,
    blocker: Option<String>,
    candidate: Option<String>,
    evidence: Vec<Evidence>,
    /// For a bound manager finishing their own reviewed task after approval and independent checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completion_artifact: Option<CompletionArtifact>,
}
fn prior(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    actor: &str,
    id: &str,
    payload: &str,
) -> rusqlite::Result<Option<Value>> {
    let old:Option<(String,String)>=tx.query_row("SELECT payload,response FROM runtime_task_requests WHERE project=?1 AND team=?2 AND actor=?3 AND request_id=?4",params![project,team,actor,id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    old.map(|(p, v)| {
        if p != payload {
            Ok(error("dedupe_conflict"))
        } else {
            serde_json::from_str(&v).map_err(|_| rusqlite::Error::InvalidQuery)
        }
    })
    .transpose()
}
fn save(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    actor: &str,
    id: &str,
    payload: &str,
    task: &Value,
) -> rusqlite::Result<Value> {
    tx.execute("INSERT INTO runtime_tasks VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(project,team,task_id) DO UPDATE SET owner=excluded.owner,revision=excluded.revision,record=excluded.record",params![project,team,task["task_id"].as_str(),task["owner"].as_str(),task["revision"].as_i64(),task.to_string()])?;
    if task["reported_via"] == "owner_workspace" {
        tx.execute_batch(OWNER_SCHEMA)?;
        tx.execute("INSERT INTO runtime_owner_actions(project,team,task_id,field,after,revision,at) VALUES(?1,?2,?3,'created',?4,1,?5)",
            params![project,team,task["task_id"].as_str(),task["status"].as_str(),task["updated_at"].as_str()])?;
    } else {
        tx.execute("INSERT INTO runtime_task_events(project,team,task_id,actor,state,revision) VALUES(?1,?2,?3,?4,?5,?6)",params![project,team,task["task_id"].as_str(),actor,task["status"].as_str(),task["revision"].as_i64()])?;
    }
    let response = json!({"ok":true,"task":task});
    tx.execute(
        "INSERT INTO runtime_task_requests VALUES(?1,?2,?3,?4,?5,?6)",
        params![project, team, actor, id, payload, response.to_string()],
    )?;
    Ok(response)
}
fn valid_record(r: &RecordTask) -> bool {
    [&r.project, &r.team, &r.task_id, &r.request_id, &r.owner]
        .iter()
        .all(|s| valid_id(s))
        && text(&r.title, 160)
        && text(&r.goal, 1024)
        && text(&r.scope, 2048)
        && (1..=8).contains(&r.acceptance_criteria.len())
        && r.acceptance_criteria.iter().all(|s| text(s, 512))
        && r.status
            .as_deref()
            .is_none_or(|s| matches!(s, "backlog" | "todo"))
}
pub(super) fn record(p: Pilot, r: RecordTask) -> rusqlite::Result<Value> {
    if !valid_record(&r) {
        return Ok(error("invalid_request"));
    }
    let mut c = p.connection()?;
    let tx = p.transaction(&mut c, TransactionBehavior::Immediate)?;
    let actor = match auth(&tx, &p, &r.project, &r.team, "manage_tasks")? {
        Ok(a) => a,
        Err(e) => return Ok(e),
    };
    if !manager(&tx, &r.project, &r.team, &actor)? || p.chat_binding.is_none() {
        return Ok(error("manager_chat_required"));
    }
    let result = record_in(&tx, r, &actor, Some(&p))?;
    tx.commit()?;
    Ok(result)
}

fn record_in(
    tx: &Transaction<'_>,
    r: RecordTask,
    actor: &str,
    pilot: Option<&Pilot>,
) -> rusqlite::Result<Value> {
    let initial = r.status.as_deref().unwrap_or("todo");
    let payload = json!({"operation":"record","request":r}).to_string();
    if let Some(old) = prior(tx, &r.project, &r.team, actor, &r.request_id, &payload)? {
        return Ok(old);
    }
    if let Some(pilot) = pilot {
        let ready = onboarding::status_in(
            tx,
            pilot,
            &rules::TeamRef {
                project: r.project.clone(),
                team: r.team.clone(),
            },
        )?;
        if ready["team_status"]["ready_for_assignment"] != true {
            return Ok(error("team_not_ready"));
        }
    }
    if !active(tx, &r.project, &r.team, &r.owner)? {
        return Ok(error("invalid_task_owner"));
    }
    let (exists,count,requests):(bool,i64,i64)=tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE project=?1 AND team=?2 AND task_id=?3),(SELECT COUNT(*) FROM runtime_tasks WHERE project=?1 AND team=?2),(SELECT COUNT(*) FROM runtime_task_requests WHERE project=?1 AND team=?2)",params![r.project,r.team,r.task_id],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?;
    if exists {
        return Ok(error("revision_conflict"));
    }
    if count >= 200 || requests >= 4096 {
        return Ok(error("runtime_limit"));
    }
    let mut task = json!({"contract_version":CONTRACT,"project_id":r.project,"team_id":r.team,"task_id":r.task_id,"revision":1,"title":r.title,"goal":r.goal,"owner":r.owner,"scope":r.scope,"acceptance_criteria":r.acceptance_criteria,"status":initial,"blocker":null,"candidate":null,"evidence":[],"verification":"reported_not_independently_verified","reported_by":actor,"updated_at":now(&tx)?});
    if pilot.is_none() {
        task["reported_via"] = json!("owner_workspace");
    }
    save(
        tx,
        &r.project,
        &r.team,
        actor,
        &r.request_id,
        &payload,
        &task,
    )
}
fn message_visible(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    actor: &str,
    sender: &str,
    recipient: &str,
    owner_history: bool,
) -> rusqlite::Result<bool> {
    let (peer, op) = if actor == sender {
        (recipient, "send")
    } else if actor == recipient {
        (sender, "read")
    } else {
        return Ok(false);
    };
    Ok(history_peer(tx, project, team, peer, owner_history)?
        && allowed(tx, project, actor, peer, op)?)
}
fn artifact_visible(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    actor: &str,
    producer: &str,
    recipient: &str,
    owner_history: bool,
) -> rusqlite::Result<bool> {
    let (peer, op) = if actor == producer {
        (recipient, "artifact_write")
    } else if actor == recipient {
        (producer, "artifact_read")
    } else {
        return Ok(false);
    };
    Ok(history_peer(tx, project, team, peer, owner_history)?
        && allowed(tx, project, actor, peer, op)?)
}
fn evidence(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
    task: &str,
    actor: &str,
    r: &Evidence,
    owner_history: bool,
) -> rusqlite::Result<Option<Value>> {
    if !valid_id(&r.id) {
        return Ok(None);
    }
    match r.kind.as_str() {
        "artifact" => {
            let item = tx.query_row(
                "SELECT producer,recipient,candidate,sha256,artifact_type FROM artifacts WHERE project=?1 AND artifact_id=?2",
                params![project, r.id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, String>(4)?)),
            ).optional()?;
            if let Some((producer, recipient, candidate, hash, kind)) = item {
                let visible = if kind.starts_with(TASK_ARTIFACT_PREFIX) {
                    producer == actor
                        && recipient == actor
                        && kind == task_artifact_type(team, task)
                        && manager(tx, project, team, actor)?
                } else {
                    artifact_visible(
                        tx,
                        project,
                        team,
                        actor,
                        &producer,
                        &recipient,
                        owner_history,
                    )?
                };
                if visible {
                    return Ok(Some(
                        json!({"kind":"artifact","id":r.id,"candidate":candidate,"content_sha256":hash}),
                    ));
                }
            }
            Ok(None)
        }
        "message" => {
            let item: Option<(String, String)> = tx
                .query_row(
                    "SELECT sender,recipient FROM messages WHERE project=?1 AND message_id=?2",
                    params![project, r.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((a, b)) = item {
                if message_visible(tx, project, team, actor, &a, &b, owner_history)? {
                    return Ok(Some(json!({"kind":"message","id":r.id})));
                }
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}
pub(super) fn update(p: Pilot, r: UpdateTask) -> rusqlite::Result<Value> {
    if ![&r.project, &r.team, &r.task_id, &r.request_id]
        .iter()
        .all(|s| valid_id(s))
        || r.expected_revision < 1
        || !matches!(
            r.status.as_str(),
            "backlog" | "todo" | "in_progress" | "in_review" | "done" | "deferred"
        )
        || r.blocker.as_ref().is_some_and(|s| !text(s, 1024))
        || r.candidate.as_ref().is_some_and(|s| !valid_key(s))
        || r.evidence.len() + usize::from(r.completion_artifact.is_some()) > 8
    {
        return Ok(error("invalid_request"));
    }
    let completion = if let Some(artifact) = &r.completion_artifact {
        if r.status != "done"
            || r.candidate.is_none()
            || !valid_id(&artifact.artifact_id)
            || artifact.content_hex.is_empty()
            || artifact.content_hex.len() > 32768
            || r.evidence
                .iter()
                .any(|reference| reference.id == artifact.artifact_id)
        {
            return Ok(error("invalid_request"));
        }
        let Ok(bytes) = hex::decode(&artifact.content_hex) else {
            return Ok(error("invalid_request"));
        };
        let hash = hex::encode(Sha256::digest(&bytes));
        Some((artifact, bytes, hash))
    } else {
        None
    };
    let mut c = p.connection()?;
    let tx = p.transaction(&mut c, TransactionBehavior::Immediate)?;
    let actor = match auth(&tx, &p, &r.project, &r.team, "work_tasks")? {
        Ok(a) => a,
        Err(e) => return Ok(e),
    };
    if p.chat_binding.is_none() {
        return Ok(error("chat_binding_required"));
    }
    let adopted:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_rules_adoptions a JOIN chat_bindings b ON b.binding_id=a.binding_id JOIN participants p ON p.project=b.project AND p.id=b.participant JOIN project_rule_authority authority ON authority.project=b.project JOIN team_rules_heads h ON h.project=authority.project AND h.team=authority.team WHERE b.project=?1 AND b.team=?2 AND b.participant=?3 AND b.binding_id=?4 AND a.revision=h.revision AND a.credential_generation=p.generation)",params![r.project,r.team,actor,p.chat_binding],|row|row.get(0))?;
    if !adopted {
        return Ok(error("rules_adoption_required"));
    }
    let old: Option<String> = tx
        .query_row(
            "SELECT record FROM runtime_tasks WHERE project=?1 AND team=?2 AND task_id=?3",
            params![r.project, r.team, r.task_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(old) = old else {
        return Ok(error("task_not_found_or_unauthorized"));
    };
    let mut task: Value = serde_json::from_str(&old).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let owns_task = task["owner"] == actor;
    if completion.is_some() && !owns_task {
        return Ok(error("unauthorized"));
    }
    if (!owns_task || completion.is_some()) && !manager(&tx, &r.project, &r.team, &actor)? {
        return Ok(error("unauthorized"));
    }
    let mut refs = Vec::new();
    for item in &r.evidence {
        let Some(v) = evidence(&tx, &r.project, &r.team, &r.task_id, &actor, item, false)? else {
            return Ok(error("evidence_unavailable"));
        };
        refs.push(v);
    }
    let mut payload = json!({"operation":"update","request":r});
    if let Some((_, _, hash)) = &completion {
        payload["completion_content_sha256"] = json!(hash);
    }
    let payload = payload.to_string();
    if let Some(v) = prior(&tx, &r.project, &r.team, &actor, &r.request_id, &payload)? {
        if v["ok"] == true
            && let Some((artifact, _, hash)) = &completion
        {
            let reference = Evidence {
                kind: "artifact".into(),
                id: artifact.artifact_id.clone(),
            };
            let existing = evidence(
                &tx, &r.project, &r.team, &r.task_id, &actor, &reference, false,
            )?;
            if !existing.is_some_and(|e| {
                e["content_sha256"] == *hash && e["candidate"].as_str() == r.candidate.as_deref()
            }) {
                return Ok(error("evidence_unavailable"));
            }
        }
        return Ok(v);
    }
    if task["revision"] != r.expected_revision {
        return Ok(error("revision_conflict"));
    }
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM runtime_task_requests WHERE project=?1 AND team=?2",
        params![r.project, r.team],
        |row| row.get(0),
    )?;
    if count >= 4096 {
        return Ok(error("runtime_limit"));
    }
    if let Some((artifact, bytes, hash)) = completion {
        if task["status"] != "in_review" || task["candidate"].as_str() != r.candidate.as_deref() {
            return Ok(error("review_candidate_required"));
        }
        let inserted = tx.execute(
            "INSERT INTO artifacts(project,artifact_id,producer,recipient,candidate,artifact_type,sha256,content)
             VALUES(?1,?2,?3,?3,?4,?5,?6,?7) ON CONFLICT(project,artifact_id) DO NOTHING",
            params![r.project, artifact.artifact_id, actor, r.candidate, task_artifact_type(&r.team, &r.task_id), hash, bytes],
        )?;
        if inserted == 0 {
            return Ok(error("artifact_conflict"));
        }
        refs.push(json!({"kind":"artifact","id":artifact.artifact_id,"candidate":r.candidate,"content_sha256":hash}));
    }
    if r.status == "done"
        && (r.candidate.is_none()
            || !refs.iter().any(|e| {
                e["kind"] == "artifact" && e["candidate"].as_str() == r.candidate.as_deref()
            }))
    {
        return Ok(error("completion_evidence_required"));
    }
    if r.status == "deferred" && r.blocker.is_none() {
        return Ok(error("blocker_required"));
    }
    if r.status == "in_review" && r.candidate.is_none() {
        return Ok(error("review_candidate_required"));
    }
    task["contract_version"] = json!(CONTRACT);
    task["status"] = json!(r.status);
    task["revision"] = json!(r.expected_revision + 1);
    task["blocker"] = json!(r.blocker);
    task["candidate"] = json!(r.candidate);
    task["evidence"] = json!(refs);
    task["reported_by"] = json!(actor);
    if let Some(fields) = task.as_object_mut() {
        fields.remove("reported_via");
    }
    task["updated_at"] = json!(now(&tx)?);
    let result = save(
        &tx,
        &r.project,
        &r.team,
        &actor,
        &r.request_id,
        &payload,
        &task,
    )?;
    tx.commit()?;
    Ok(result)
}

pub(super) fn view(p: Pilot, r: rules::TeamRef) -> rusqlite::Result<Value> {
    let mut c = p.connection()?;
    let tx = p.transaction(&mut c, TransactionBehavior::Deferred)?;
    view_in(&tx, &p, &r, false)
}
fn view_in(
    tx: &Transaction<'_>,
    p: &Pilot,
    r: &rules::TeamRef,
    owner_history: bool,
) -> rusqlite::Result<Value> {
    let actor = match auth(tx, p, &r.project, &r.team, "view")? {
        Ok(a) => a,
        Err(e) => return Ok(e),
    };
    let full = manager(tx, &r.project, &r.team, &actor)?;
    let at = now(tx)?;
    let mut tasks = Vec::new();
    let mut activity = Vec::new();
    let mut q=tx.prepare("SELECT record FROM runtime_tasks WHERE project=?1 AND team=?2 AND (?3 OR owner=?4) ORDER BY task_id LIMIT 201")?;
    for row in q.query_map(params![r.project, r.team, full, actor], |row| {
        row.get::<_, String>(0)
    })? {
        let mut task: Value =
            serde_json::from_str(&row?).map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut visible = Vec::new();
        let mut hidden = 0;
        for item in task["evidence"]
            .as_array()
            .ok_or(rusqlite::Error::InvalidQuery)?
        {
            let reference = Evidence {
                kind: item["kind"].as_str().unwrap_or("").into(),
                id: item["id"].as_str().unwrap_or("").into(),
            };
            let task_id = task["task_id"].as_str().unwrap_or("");
            if let Some(v) = evidence(
                tx,
                &r.project,
                &r.team,
                task_id,
                &actor,
                &reference,
                owner_history,
            )? {
                visible.push(v);
            } else {
                hidden += 1;
            }
        }
        task["evidence"] = json!(visible);
        task["hidden_evidence_count"] = json!(hidden);
        tasks.push(task);
    }
    let tasks_truncated = tasks.len() > 200;
    tasks.truncate(200);
    let mut q=tx.prepare("SELECT e.seq,e.task_id,e.actor,e.state,e.revision,e.at FROM runtime_task_events e JOIN runtime_tasks t ON t.project=e.project AND t.team=e.team AND t.task_id=e.task_id WHERE e.project=?1 AND e.team=?2 AND (?3 OR t.owner=?4) ORDER BY e.seq DESC LIMIT 100")?;
    for row in q.query_map(params![r.project,r.team,full,actor],|row|Ok(json!({"kind":"task_report","id":ids::stable(format!("task-event:{}:{}",r.project,row.get::<_,i64>(0)?).as_bytes()),"task_id":row.get::<_,String>(1)?,"actor":row.get::<_,String>(2)?,"state":row.get::<_,String>(3)?,"revision":row.get::<_,i64>(4)?,"at":row.get::<_,String>(5)?,"source":"authenticated_task_report"})))?{activity.push(row?);}
    let has_owner_actions: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='runtime_owner_actions')",
        [],
        |row| row.get(0),
    )?;
    if has_owner_actions {
        let mut q = tx.prepare("SELECT a.seq,a.task_id,a.field,a.before,a.after,a.revision,a.at FROM runtime_owner_actions a JOIN runtime_tasks t ON t.project=a.project AND t.team=a.team AND t.task_id=a.task_id WHERE a.project=?1 AND a.team=?2 AND (?3 OR t.owner=?4) ORDER BY a.seq DESC LIMIT 100")?;
        for row in q.query_map(params![r.project, r.team, full, actor], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
            ))
        })? {
            let (seq, task, field, before, after, revision, at) = row?;
            let state = if field == "created" {
                format!("Created in {}", after.as_deref().unwrap_or("unknown lane"))
            } else if field == "blocker" {
                if after.is_some() {
                    "blocker set"
                } else {
                    "blocker cleared"
                }
                .to_owned()
            } else {
                format!(
                    "{field}: {} -> {}",
                    before.as_deref().unwrap_or("none"),
                    after.as_deref().unwrap_or("none")
                )
            };
            activity.push(json!({"kind":"owner_action","id":ids::stable(format!("owner-action:{}:{seq}",r.project).as_bytes()),"task_id":task,"actor":OWNER_ID,"state":state,"revision":revision,"at":at,"source":"owner_workspace"}));
        }
    }
    let owner_messages = owner_notices(tx, &r.project, &r.team, Some(&actor), &mut activity)?;
    let mut roster = Vec::new();
    let setup = chats::proposal(tx, &r.project, &r.team).ok();
    let mut q=tx.prepare("SELECT m.participant,m.required,m.binding_generation,b.provider,b.display_name,b.host_id,b.state,b.observed_at,b.note,b.binding_id FROM team_members m LEFT JOIN chat_bindings b ON b.project=m.project AND b.team=m.team AND b.participant=m.participant WHERE m.project=?1 AND m.team=?2 AND m.active=1 AND (?3 OR m.participant=?4) ORDER BY m.participant")?;
    for row in q.query_map(params![r.project, r.team, full, actor], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, bool>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
        ))
    })? {
        let (who, required, epoch, provider, name, host, state, time, note, binding) = row?;
        let selected = setup
            .as_ref()
            .and_then(|s| s["members"].as_array())
            .and_then(|members| members.iter().find(|m| m["participant_id"] == who));
        roster.push(json!({"participant_id":who,"display_name":name.or_else(||selected.and_then(|m|m["display_name"].as_str().map(str::to_owned))).unwrap_or_else(||who.clone()),"provider":provider.or_else(||selected.and_then(|m|m["provider"].as_str().map(str::to_owned))),"role":selected.map(|m|m["role"].clone()),"required":required,"binding_generation":epoch,"host_chat_id":host,"chat_state":state.as_deref().unwrap_or("not_created"),"observed_at":time,"note":note}));
        if let Some(state) = state {
            let source = match &binding {
                Some(id) if chats::is_desktop_registered(tx, id)? => "owner_desktop_registration",
                _ => "owner_launcher_observation",
            };
            activity.push(json!({"kind":"chat_observation","id":binding,"actor":who,"state":state,"at":time,"source":source}));
        }
        if let Some(binding) = binding {
            let mut q=tx.prepare("SELECT revision,acknowledged_at FROM chat_rules_adoptions WHERE binding_id=?1 ORDER BY revision DESC LIMIT 3")?;
            for row in q.query_map([&binding],|row|Ok(json!({"kind":"rules_adoption","id":binding,"actor":who,"revision":row.get::<_,i64>(0)?,"state":"adopted","at":row.get::<_,String>(1)?,"source":"authenticated_bound_mcp"})))?{activity.push(row?);}
            let attempt:Option<(String,String,String)>=tx.query_row("SELECT state,code,observed_at FROM chat_onboarding_observations WHERE binding_id=?1",[&binding],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?;
            if let Some((state, code, time)) = attempt {
                activity.push(json!({"kind":"onboarding_observation","id":binding,"actor":who,"state":state,"code":code,"at":time,"source":"owner_launcher_observation"}));
            }
        }
    }
    let mut messages = Vec::new();
    let mut artifacts = Vec::new();
    let mut q=tx.prepare("SELECT m.message_id,m.sender,m.recipient,m.receipt_at,m.ack_at,e.kind,e.created_at FROM messages m LEFT JOIN message_envelopes e ON e.project=m.project AND e.message_id=m.message_id WHERE m.project=?1 AND (m.sender=?2 OR m.recipient=?2) ORDER BY m.rowid DESC LIMIT 101")?;
    let mut scanned = 0;
    for row in q.query_map(params![r.project, actor], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })? {
        scanned += 1;
        let (id, sender, recipient, receipt, ack, kind, stored) = row?;
        if !message_visible(
            tx,
            &r.project,
            &r.team,
            &actor,
            &sender,
            &recipient,
            owner_history,
        )? {
            continue;
        }
        let state = if ack.is_some() {
            "acknowledged"
        } else if receipt.is_some() {
            "received"
        } else {
            "stored"
        };
        messages.push(json!({"message_id":id,"sender":sender,"recipient":recipient,"kind":kind,"state":state,"stored_at":stored,"receipt_at":receipt,"acknowledged_at":ack}));
        activity.push(json!({"kind":if kind.as_deref()==Some("review"){"review_message"}else{"message_stored"},"id":id,"actor":sender,"recipient":recipient,"state":"stored","at":stored,"source":"mailbox_record"}));
        if let Some(time) = receipt {
            activity.push(json!({"kind":"message_receipt","id":id,"actor":recipient,"state":"received","at":time,"source":"explicit_mcp_receipt"}));
        }
        if let Some(time) = ack {
            activity.push(json!({"kind":"message_ack","id":id,"actor":recipient,"state":"acknowledged","at":time,"source":"explicit_mcp_ack"}));
        }
    }
    messages.extend(owner_messages);
    messages.truncate(100);
    let mut q=tx.prepare("SELECT artifact_id,producer,recipient,candidate,sha256 FROM artifacts WHERE project=?1 AND (producer=?2 OR recipient=?2) AND instr(artifact_type,?3)<>1 ORDER BY rowid DESC LIMIT 101")?;
    let mut ascanned = 0;
    for row in q.query_map(params![r.project, actor, TASK_ARTIFACT_PREFIX], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    })? {
        ascanned += 1;
        let (id, producer, recipient, candidate, sha) = row?;
        if artifact_visible(
            tx,
            &r.project,
            &r.team,
            &actor,
            &producer,
            &recipient,
            owner_history,
        )? {
            artifacts.push(json!({"artifact_id":id,"producer":producer,"recipient":recipient,"candidate":candidate,"content_sha256":sha}));
        }
    }
    artifacts.truncate(100);
    activity.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    let mut activity_truncated = activity.len() > 100;
    activity.truncate(100);
    if full {
        let mut q=tx.prepare("SELECT r.request_id,r.record,o.observed_at FROM first_assignment_requests r LEFT JOIN first_assignment_observations o ON o.project=r.project AND o.team=r.team AND o.request_id=r.request_id WHERE r.project=?1 AND r.team=?2 ORDER BY r.rowid DESC LIMIT 10")?;
        for row in q.query_map(params![r.project, r.team], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })? {
            let (id, record, observed) = row?;
            let record: Value =
                serde_json::from_str(&record).map_err(|_| rusqlite::Error::InvalidQuery)?;
            activity.push(json!({"kind":"assignment_question","id":id,"actor":record["manager_id"],"state":"prompt_prepared","at":record["created_at"],"source":"guarded_manager_mcp"}));
            if let Some(time) = observed {
                activity.push(json!({"kind":"assignment_question","id":id,"actor":record["manager_id"],"state":"question_observed","at":time,"source":"completed_manager_host_reply"}));
            }
        }
        activity_truncated |= activity.len() > 100;
        activity.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));

        activity.truncate(100);
    }
    let team = if full {
        onboarding::status_in(tx, p, r)?["team_status"].clone()
    } else {
        Value::Null
    };
    let project_name = project_display_name(tx, &r.project)?;
    let team_name: String = tx.query_row(
        "SELECT name FROM teams WHERE project=?1 AND team=?2",
        params![r.project, r.team],
        |row| row.get(0),
    )?;
    Ok(
        json!({"ok":true,"runtime_view":{"contract_version":CONTRACT,"project_id":r.project,"project_name":project_name,"team_id":r.team,"team_name":team_name,"viewer":actor,"access":if full{"manager"}else{"own_tasks_and_messages"},"read_only":true,"columns":COLUMNS,"freshness":{"mode":"snapshot","generated_at":at,"source":"sqlite_read_transaction","liveness":"not_assessed"},"team_status":team,"roster":roster,"tasks":tasks,"messages":messages,"artifacts":artifacts,"activity":activity,"limits":{"tasks_truncated":tasks_truncated,"activity_truncated":activity_truncated,"message_scan_limit_reached":scanned>100,"artifact_scan_limit_reached":ascanned>100},"limitations":["Read-only snapshot; regenerate to refresh. No automatic live connection.","Task states are authenticated reports, not independent review or proof of execution.","Only currently authorized message/artifact metadata is shown; bodies and bytes are not loaded.","This is the runtime team view, separate from the development backlog."]}}),
    )
}

fn manager_view(project: &str, team: &str) -> Result<Value, Failure> {
    let c = chats::owner_connection(project)?;
    let manager: String = c.query_row(
        "SELECT manager FROM teams WHERE project=?1 AND team=?2",
        params![project, team],
        |r| r.get(0),
    )?;
    drop(c);
    let pilot = local_account::pilot(project, &manager)?;
    let mut c = pilot.connection()?;
    let tx = pilot.transaction(&mut c, TransactionBehavior::Deferred)?;
    Ok(view_in(
        &tx,
        &pilot,
        &rules::TeamRef {
            project: project.into(),
            team: team.into(),
        },
        true,
    )?)
}
/// Embeds escaped JSON and session settings into the UI; returns the page and its script nonce.
fn page(data: &Value, session: &Value, connect: &str) -> Result<(String, String), Failure> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "nonce unavailable")?;
    let nonce = hex::encode(bytes);
    let escape = |value: &Value| {
        value
            .to_string()
            .replace('&', "\\u0026")
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029")
    };
    let html = include_str!(concat!(
        env!("OUT_DIR"),
        "/native-resources/dashboard/runtime.html"
    ))
    .replace("__NONCE__", &nonce)
    .replace("__CONNECT__", connect)
    .replace("<!--SESSION-->", &escape(session))
    .replace("<!--SNAPSHOT-->", &escape(data))
    .replace(
        "<!--APP-->",
        include_str!(concat!(
            env!("OUT_DIR"),
            "/native-resources/dashboard/runtime.js"
        )),
    );
    Ok((html, nonce))
}
/// Atomically writes a private, disconnected snapshot file.
fn write_view(
    dir: &std::path::Path,
    name: &str,
    data: &Value,
) -> Result<std::path::PathBuf, Failure> {
    let (html, _) = page(data, &Value::Null, "'none'")?;
    let path = dir.join(format!("{name}.html"));
    let temp = dir.join(format!("{name}.next.html"));
    if path.try_exists()? {
        private_storage::check(&path)?;
    }
    let mut file = platform::private_options()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(html.as_bytes())?;
    file.sync_all()?;
    drop(file);
    private_storage::check(&temp)?;
    std::fs::rename(&temp, &path)?;
    private_storage::check(&path)?;
    Ok(path)
}
fn export(project: &str, team: &str) -> Result<Value, Failure> {
    let snapshot = manager_view(project, team)?;
    if snapshot["ok"] != true {
        return Err("runtime view unavailable or unauthorized".into());
    }
    let path = write_view(
        &local_account::project_dir(project)?,
        "runtime-view",
        &snapshot["runtime_view"],
    )?;
    Ok(
        json!({"ok":true,"path":path,"mode":"read_only_snapshot","generated_at":snapshot["runtime_view"]["freshness"]["generated_at"]}),
    )
}
/// Owner notices stored by the workspace app for one team, newest first, with their delivery records.
fn owner_notices(
    c: &Connection,
    project: &str,
    team: &str,
    recipient: Option<&str>,
    activity: &mut Vec<Value>,
) -> rusqlite::Result<Vec<Value>> {
    let mut q = c.prepare("SELECT m.message_id,m.recipient,m.receipt_at,m.ack_at,e.created_at FROM messages m JOIN message_envelopes e ON e.project=m.project AND e.message_id=m.message_id WHERE m.project=?1 AND m.sender=?2 AND e.grant_ref=?3 AND (?4 IS NULL OR m.recipient=?4) ORDER BY m.rowid DESC LIMIT 50")?;
    let mut notices = Vec::new();
    for row in q.query_map(
        params![project, OWNER_ID, ids::stable(team.as_bytes()), recipient],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        },
    )? {
        let (id, to, receipt, ack, stored) = row?;
        let state = if ack.is_some() {
            "acknowledged"
        } else if receipt.is_some() {
            "received"
        } else {
            "stored"
        };
        activity.push(json!({"kind":"message_stored","id":id,"actor":OWNER_ID,"recipient":to,"state":"stored","at":stored,"source":"owner_workspace"}));
        if let Some(time) = &receipt {
            activity.push(json!({"kind":"message_receipt","id":id,"actor":to,"state":"received","at":time,"source":"explicit_mcp_receipt"}));
        }
        if let Some(time) = &ack {
            activity.push(json!({"kind":"message_ack","id":id,"actor":to,"state":"acknowledged","at":time,"source":"explicit_mcp_ack"}));
        }
        notices.push(json!({"message_id":id,"sender":OWNER_ID,"recipient":to,"kind":"coordination","state":state,"stored_at":stored,"receipt_at":receipt,"acknowledged_at":ack}));
    }
    Ok(notices)
}

/// A change requested by the trusted local owner in the workspace app.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerChange {
    project: String,
    team: String,
    task_id: String,
    expected_revision: i64,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    set_blocker: bool,
    #[serde(default)]
    blocker: Option<String>,
    #[serde(default)]
    notify: bool,
}
fn owner_team_error(
    tx: &Transaction<'_>,
    project: &str,
    team: &str,
) -> rusqlite::Result<Option<Value>> {
    let registered: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM teams WHERE project=?1 AND team=?2)",
        params![project, team],
        |row| row.get(0),
    )?;
    if !registered {
        return Ok(Some(error("team_not_found")));
    }
    Ok(admin::is_archived(tx, project, team)?.then(|| error("archived_scope")))
}

fn owner_record(r: RecordTask) -> Result<Value, Failure> {
    if !valid_record(&r) {
        return Ok(error("invalid_request"));
    }
    let mut c = chats::owner_connection(&r.project)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(err) = owner_team_error(&tx, &r.project, &r.team)? {
        return Ok(err);
    }
    let clash: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1 AND id=?2)",
        params![r.project, OWNER_ID],
        |row| row.get(0),
    )?;
    if clash {
        return Ok(error("owner_sender_conflict"));
    }
    let result = record_in(&tx, r, OWNER_ID, None)?;
    tx.commit()?;
    Ok(result)
}

/// Reassigns or moves a task as the owner. Revision-checked; applies the same lane rules as agents.
fn owner_update(r: OwnerChange) -> Result<Value, Failure> {
    if ![&r.project, &r.team, &r.task_id]
        .iter()
        .all(|s| valid_id(s))
        || r.expected_revision < 1
        || r.status.as_deref().is_some_and(|s| !COLUMNS.contains(&s))
        || r.owner.as_deref().is_some_and(|s| !valid_id(s))
        || (r.set_blocker && r.blocker.as_ref().is_some_and(|s| !text(s, 1024)))
        || (!r.set_blocker && r.blocker.is_some())
    {
        return Ok(error("invalid_request"));
    }
    let mut c = chats::owner_connection(&r.project)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(err) = owner_team_error(&tx, &r.project, &r.team)? {
        return Ok(err);
    }
    tx.execute_batch(OWNER_SCHEMA)?;
    let old: Option<String> = tx
        .query_row(
            "SELECT record FROM runtime_tasks WHERE project=?1 AND team=?2 AND task_id=?3",
            params![r.project, r.team, r.task_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(old) = old else {
        return Ok(error("task_not_found"));
    };
    let mut task: Value = serde_json::from_str(&old).map_err(|_| "stored task unreadable")?;
    if task["revision"] != r.expected_revision {
        return Ok(error("revision_conflict"));
    }
    let before_status = task["status"].as_str().unwrap_or_default().to_owned();
    let before_owner = task["owner"].as_str().unwrap_or_default().to_owned();
    let before_blocker = task["blocker"].as_str().map(str::to_owned);
    let status = r.status.clone().unwrap_or_else(|| before_status.clone());
    let owner = r.owner.clone().unwrap_or_else(|| before_owner.clone());
    let blocker = if r.set_blocker {
        r.blocker.clone()
    } else {
        before_blocker.clone()
    };
    if status == before_status && owner == before_owner && blocker == before_blocker {
        return Ok(error("no_change"));
    }
    if owner != before_owner && !active(&tx, &r.project, &r.team, &owner)? {
        return Ok(error("invalid_task_owner"));
    }
    if status == "deferred" && blocker.is_none() {
        return Ok(error("blocker_required"));
    }
    let candidate = task["candidate"].as_str().map(str::to_owned);
    if status == "in_review" && candidate.is_none() {
        return Ok(error("review_candidate_required"));
    }
    if status == "done" && before_status != "done" {
        // The owner cannot supply evidence; Done needs an existing reported artifact for the candidate.
        let Some(candidate) = &candidate else {
            return Ok(error("completion_evidence_required"));
        };
        let mut evidenced = false;
        for item in task["evidence"].as_array().into_iter().flatten() {
            if item["kind"] == "artifact" && item["candidate"].as_str() == Some(candidate) {
                evidenced |= tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifacts WHERE project=?1 AND artifact_id=?2 AND candidate=?3 AND sha256=?4
                     AND (instr(artifact_type,?5)<>1 OR artifact_type=?6))",
                    params![r.project, item["id"].as_str(), candidate, item["content_sha256"].as_str(), TASK_ARTIFACT_PREFIX, task_artifact_type(&r.team, &r.task_id)],
                    |row| row.get::<_, bool>(0),
                )?;
            }
        }
        if !evidenced {
            return Ok(error("completion_evidence_required"));
        }
    }
    if r.notify {
        let clash: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1 AND id=?2)",
            params![r.project, OWNER_ID],
            |row| row.get(0),
        )?;
        if clash {
            return Ok(error("owner_sender_conflict"));
        }
    }
    let revision = r.expected_revision + 1;
    let at = now(&tx)?;
    task["status"] = json!(status);
    task["owner"] = json!(owner);
    task["blocker"] = json!(blocker);
    task["revision"] = json!(revision);
    task["reported_by"] = json!(OWNER_ID);
    task["reported_via"] = json!("owner_workspace");
    task["updated_at"] = json!(at);
    task["contract_version"] = json!(CONTRACT);
    tx.execute(
        "UPDATE runtime_tasks SET owner=?4,revision=?5,record=?6 WHERE project=?1 AND team=?2 AND task_id=?3",
        params![r.project, r.team, r.task_id, owner, revision, task.to_string()],
    )?;
    let mut changes: Vec<(&str, Option<String>, Option<String>)> = Vec::new();
    if status != before_status {
        changes.push(("status", Some(before_status.clone()), Some(status.clone())));
    }
    if owner != before_owner {
        changes.push(("owner", Some(before_owner.clone()), Some(owner.clone())));
    }
    if blocker != before_blocker {
        changes.push(("blocker", before_blocker.clone(), blocker.clone()));
    }
    for (field, before, after) in &changes {
        tx.execute(
            "INSERT INTO runtime_owner_actions(project,team,task_id,field,before,after,revision,at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![r.project, r.team, r.task_id, field, before, after, revision, at],
        )?;
    }
    let mut notices = Vec::new();
    if r.notify {
        let mut recipients = vec![owner.clone()];
        if owner != before_owner && active(&tx, &r.project, &r.team, &before_owner)? {
            recipients.push(before_owner.clone());
        }
        let summary = changes
            .iter()
            .map(|(field, before, after)| {
                if *field == "blocker" {
                    if after.is_some() {
                        "blocker set".to_owned()
                    } else {
                        "blocker cleared".to_owned()
                    }
                } else {
                    format!(
                        "{field} {} -> {}",
                        before.as_deref().unwrap_or("none"),
                        after.as_deref().unwrap_or("none")
                    )
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        for who in recipients {
            for action in ["read", "receipt", "ack"] {
                tx.execute(
                    "INSERT INTO grants(project,principal,peer,action,revoked) VALUES(?1,?2,?3,?4,0) ON CONFLICT(project,principal,peer,action) DO NOTHING",
                    params![r.project, who, OWNER_ID, action],
                )?;
            }
            if !allowed(&tx, &r.project, &who, OWNER_ID, "read")? {
                // A deliberately revoked owner grant is never re-enabled here.
                notices.push(
                    json!({"recipient":who,"state":"not_stored","code":"owner_grant_revoked"}),
                );
                continue;
            }
            let id = chats::random_id()?;
            let body = format!(
                "Owner update for task {} in team {} (revision {revision}): {summary}. Check your tasks with get_runtime_view.",
                r.task_id, r.team
            );
            tx.execute(
                "INSERT INTO messages(project,sender,recipient,message_id,dedupe,data_class,destination,body) VALUES(?1,?2,?3,?4,?4,'project','pilot-mailbox',?5)",
                params![r.project, OWNER_ID, who, id, body],
            )?;
            {
                tx.execute(
                    "INSERT INTO message_envelopes VALUES(?1,?2,'coordination',?3,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)",
                    params![r.project, id, format!("Owner update: task {}", r.task_id), ids::stable(r.team.as_bytes())],
                )?;
            }
            notices.push(json!({"recipient":who,"message_id":id,"state":"stored"}));
        }
    }
    tx.commit()?;
    Ok(json!({"ok":true,"task":task,"notices":notices}))
}

fn project_display_name(c: &Connection, project: &str) -> rusqlite::Result<String> {
    c.query_row(
        "SELECT name FROM (
           SELECT CASE WHEN json_valid(receipt) THEN json_extract(receipt,'$.project_name') END AS name,
                  0 AS priority, '' AS team FROM local_mailbox_setup WHERE project=?1
           UNION ALL
           SELECT CASE WHEN json_valid(record) THEN json_extract(record,'$.proposal.project_name') END,
                  1, team FROM team_setup_records WHERE project=?1
         ) WHERE typeof(name)='text' AND length(trim(name)) BETWEEN 1 AND 256
         ORDER BY priority,team LIMIT 1",
        [project], |row| row.get(0),
    ).optional().map(|name| name.unwrap_or_else(|| project.to_owned()))
}

/// Owner-only message history. Agent grants and manager visibility do not limit the owner.
/// Load metadata only; message bodies and artifact bytes stay out of workspace snapshots.
fn workspace_messages(c: &Connection, project: &str) -> rusqlite::Result<Vec<Value>> {
    let mut membership = std::collections::BTreeMap::<String, Vec<String>>::new();
    let mut q = c.prepare("SELECT participant,team FROM team_members WHERE project=?1")?;
    for row in q.query_map([project], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (participant, team) = row?;
        membership.entry(participant).or_default().push(team);
    }
    let mut q = c.prepare("SELECT m.message_id,m.sender,m.recipient,m.receipt_at,m.ack_at,e.kind,e.created_at FROM messages m LEFT JOIN message_envelopes e ON e.project=m.project AND e.message_id=m.message_id WHERE m.project=?1 ORDER BY m.rowid DESC")?;
    q.query_map([project], |row| {
        let sender: String = row.get(1)?;
        let recipient: String = row.get(2)?;
        let receipt: Option<String> = row.get(3)?;
        let ack: Option<String> = row.get(4)?;
        let state = if ack.is_some() { "acknowledged" } else if receipt.is_some() { "received" } else { "stored" };
        let mut teams: Vec<String> = membership.get(&sender).into_iter().flatten()
            .chain(membership.get(&recipient).into_iter().flatten()).cloned().collect();
        teams.sort();
        teams.dedup();
        Ok(json!({"message_id":row.get::<_,String>(0)?,"sender":sender,"recipient":recipient,"kind":row.get::<_,Option<String>>(5)?,"state":state,"stored_at":row.get::<_,Option<String>>(6)?,"receipt_at":receipt,"acknowledged_at":ack,"team_ids":teams}))
    })?.collect()
}

/// Owner dashboard only. Reading the stored text does not record participant receipt.
fn workspace_message_body(project: &str, message: &str) -> Result<Option<String>, Failure> {
    let Ok(mut connection) = chats::owner_connection(project) else {
        return Ok(None);
    };
    let c = connection.transaction()?;
    if admin::is_archived(&c, project, "")? {
        return Ok(None);
    }
    Ok(c.query_row(
        "SELECT body FROM messages WHERE project=?1 AND message_id=?2",
        params![project, message],
        |row| row.get(0),
    )
    .optional()?)
}

fn workspace_member_names(c: &Connection, project: &str) -> rusqlite::Result<Value> {
    let mut q = c.prepare(
        "SELECT member.value->>'participant_id',member.value->>'display_name'
         FROM team_setup_records s,json_each(s.record,'$.proposal.members') member
         WHERE s.project=?1 AND member.value->>'participant_id' IS NOT NULL
         AND member.value->>'display_name' IS NOT NULL
         UNION ALL SELECT participant,display_name FROM chat_bindings WHERE project=?1",
    )?;
    let names = q
        .query_map([project], |r| {
            Ok((r.get::<_, String>(0)?, Value::String(r.get(1)?)))
        })?
        .collect::<rusqlite::Result<serde_json::Map<String, Value>>>()?;
    Ok(Value::Object(names))
}

/// One project's teams retain scoped manager snapshots; messages have a separate owner history.
fn workspace_project(project: &str) -> Value {
    let metadata = chats::owner_connection(project).and_then(|c| {
        let project_name = project_display_name(&c, project)?;
        let mut q = c.prepare(if admin::has_table(&c)? {
            "SELECT t.team,t.name FROM teams t WHERE t.project=?1 AND NOT EXISTS
             (SELECT 1 FROM workspace_archives a WHERE a.project=t.project AND a.team=t.team)
             ORDER BY t.team LIMIT 33"
        } else {
            "SELECT team,name FROM teams WHERE project=?1 ORDER BY team LIMIT 33"
        })?;
        let rows = q
            .query_map([project], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let messages = workspace_messages(&c, project)?;
        let member_names = workspace_member_names(&c, project)?;
        Ok((project_name, rows, messages, member_names))
    });
    let Ok((project_name, mut teams, messages, member_names)) = metadata else {
        return json!({"project_id":project,"state":"unavailable","code":"project_unreadable","teams":[],"teams_truncated":false,"messages":[]});
    };
    let teams_truncated = teams.len() > 32;
    teams.truncate(32);
    let entries: Vec<Value> = teams
        .iter()
        .map(|(team, team_name)| match manager_view(project, team) {
            Ok(v) if v["ok"] == true => {
                let mut view = v["runtime_view"].clone();
                let mut extra = Vec::new();
                let notices = chats::owner_connection(project)
                    .ok()
                    .and_then(|c| owner_notices(&c, project, team, None, &mut extra).ok())
                    .unwrap_or_default();
                if let Some(messages) = view["messages"].as_array_mut() {
                    for notice in notices {
                        if !messages.iter().any(|m| m["message_id"] == notice["message_id"]) {
                            messages.push(notice);
                        }
                    }
                    messages.truncate(100);
                }
                if let Some(activity) = view["activity"].as_array_mut() {
                    for event in extra {
                        if !activity.contains(&event) {
                            activity.push(event);
                        }
                    }
                    activity.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
                    activity.truncate(100);
                }
                json!({"team_id":team,"team_name":team_name,"state":"available","view":view})
            }
            Ok(v) => {
                json!({"team_id":team,"team_name":team_name,"state":"unavailable","code":v["code"].as_str().unwrap_or("unauthorized")})
            }
            Err(_) => {
                json!({"team_id":team,"team_name":team_name,"state":"unavailable","code":"manager_view_unavailable"})
            }
        })
        .collect();
    json!({"project_id":project,"project_name":project_name,"state":"available","teams":entries,"teams_truncated":teams_truncated,"messages":messages,"member_names":member_names})
}
/// Owner-only: every local project mailbox, each team as its manager's view.
fn workspace_data(mode: &str) -> Result<Value, Failure> {
    let mut names = Vec::new();
    let mut archives = Vec::new();
    let db = local_account::database_path()?;
    if db.try_exists()? {
        local_account::validate_storage(&db)?;
        let connection = connect(&db)?;
        let mut query =
            connection.prepare("SELECT DISTINCT project FROM participants ORDER BY project")?;
        names = query
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        archives = admin::archives(&connection)?;
        names.retain(|id| {
            !archives
                .iter()
                .any(|item| item["project_id"] == id.as_str() && item["team_id"].is_null())
        });
    }
    names.sort();
    let projects_truncated = names.len() > WORKSPACE_PROJECT_LIMIT;
    names.truncate(WORKSPACE_PROJECT_LIMIT);
    let generated_at: String = Connection::open_in_memory()?.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')",
        [],
        |r| r.get(0),
    )?;
    let projects: Vec<Value> = names.iter().map(|p| workspace_project(p)).collect();
    let first = if mode == "served" {
        "Read live from the local mailer while this app runs. Agents are not live; their reports appear when recorded."
    } else {
        "Read-only snapshots; regenerate to refresh. No automatic live connection."
    };
    Ok(
        json!({"contract_version":CONTRACT,"kind":"workspace","mode":mode,"read_only":mode!="served","generated_at":generated_at,
        "projects":projects,"archives":archives,"limits":{"projects_truncated":projects_truncated},
        "limitations":[first,
            "Team tasks and artifacts use manager snapshots. The owner message history includes every stored message in the selected project, independent of agent grants.",
            "Task states are reports, not independent review or proof of execution. Owner changes are labelled as owner changes.",
            "Workspace data contains message and artifact metadata. The live owner dashboard loads a message body separately when opened."]}),
    )
}
fn export_workspace() -> Result<Value, Failure> {
    let data = workspace_data("snapshot")?;
    let root = local_account::mailboxes_dir()?;
    let root = root.parent().ok_or("invalid local storage root")?;
    let path = write_view(root, "workspace-view", &data)?;
    Ok(
        json!({"ok":true,"path":path,"mode":"read_only_snapshot","projects":data["projects"].as_array().map_or(0, Vec::len),"generated_at":data["generated_at"]}),
    )
}
pub(super) fn command(args: &[String]) -> Result<bool, Failure> {
    match args.get(1).map(String::as_str) {
        Some("export-team-view-local") if args.len() == 4 => {
            crate::terminal_output::report("Team snapshot saved", export(&args[2], &args[3])?)?
        }
        Some("export-workspace-local") if args.len() == 2 => {
            crate::terminal_output::report("Workspace snapshot saved", export_workspace()?)?
        }
        Some("--desktop" | "--ui") => {
            if args.len() != 2 {
                return Err(
                    "usage: rallysmith --desktop (alias: --ui); browser flags belong to --web"
                        .into(),
                );
            }
            server::serve_desktop()?
        }
        Some("--web") => {
            let mut options = args[2..].iter();
            let mut open = true;
            let mut port = None;
            while let Some(option) = options.next() {
                match option.as_str() {
                    "--no-open" if open => open = false,
                    "--port" if port.is_none() => {
                        port = Some(
                            options
                                .next()
                                .and_then(|value| value.parse::<u16>().ok())
                                .filter(|port| *port != 0)
                                .ok_or("--port requires a number from 1 to 65535")?,
                        );
                    }
                    _ => return Err("usage: rallysmith --web [--port PORT] [--no-open]".into()),
                }
            }
            server::serve_web(open, port.unwrap_or(5869))?
        }
        Some("export-team-view-local" | "export-workspace-local") => {
            return Err("invalid runtime view arguments".into());
        }
        _ => return Ok(false),
    }
    Ok(true)
}
