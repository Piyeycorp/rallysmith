//! Desktop launches are performed by the approved manager's host tools.
//! Read the host's local records to verify a new binding without spawning it.
use super::*;
use std::fs::{self, File};

const CREATOR_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS desktop_chat_creators (
    binding_id TEXT PRIMARY KEY REFERENCES chat_bindings(binding_id) ON DELETE CASCADE,
    creator_binding_id TEXT NOT NULL REFERENCES chat_bindings(binding_id) ON DELETE CASCADE,
    creator_host_id TEXT NOT NULL,
    creator_desktop_id TEXT,
    member_desktop_id TEXT
)";
const CLAUDE_RESERVED: &str = "Claude Desktop child session reserved";

pub(in crate::chats) fn creators_exist(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='desktop_chat_creators')",
        [],
        |row| row.get(0),
    )
}

pub(crate) fn relationships(c: &Connection, project: &str, team: &str) -> rusqlite::Result<Value> {
    if !creators_exist(c)? {
        return Ok(json!([]));
    }
    let mut stmt = c.prepare(
        "SELECT b.participant, b.manager, b.provider, a.creator_host_id, d.host_identity,
                CASE WHEN d.host_identity IS NOT NULL THEN a.member_desktop_id END,
                a.creator_desktop_id
         FROM desktop_chat_creators a JOIN chat_bindings b USING(binding_id)
         LEFT JOIN desktop_chat_bindings d USING(binding_id)
         WHERE b.project=?1 AND b.team=?2 ORDER BY b.participant",
    )?;
    let rows = stmt.query_map(params![project, team], |row| {
        let provider: String = row.get(2)?;
        let desktop_id: Option<String> = row.get(5)?;
        Ok(json!({
            "member_id": row.get::<_, String>(0)?,
            "creator_id": row.get::<_, String>(1)?,
            "provider": provider,
            "creator_chat_id": row.get::<_, String>(3)?,
            "member_chat_id": row.get::<_, Option<String>>(4)?,
            "member_desktop_id": desktop_id,
            "creator_desktop_id": row.get::<_, Option<String>>(6)?,
            "native_parent_verified": provider == "claude" && desktop_id.is_some(),
        }))
    })?;
    Ok(json!(rows.collect::<rusqlite::Result<Vec<_>>>()?))
}

pub(crate) fn identity(pilot: &Pilot, project: Option<&str>) -> Result<Value, Failure> {
    let mut connection = pilot.connection()?;
    let c = pilot.transaction(&mut connection, TransactionBehavior::Deferred)?;
    let authorized: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM participants WHERE verifier=?1 AND revoked=0
         AND expires_at>unixepoch() AND (?2 IS NULL OR project=?2))",
        params![digest(&pilot.token), project],
        |row| row.get(0),
    )?;
    if !authorized {
        return Ok(error("unauthorized"));
    }
    let Some(binding) = pilot.chat_binding.as_deref() else {
        return Ok(error("chat_not_bound"));
    };
    if !desktop::is_registered(&c, binding)? {
        return Ok(error("chat_not_bound"));
    }
    let saved: Option<Value> = c.query_row(
        "SELECT b.project,b.team,b.participant,b.display_name,b.provider,b.manager,b.cwd,d.host_identity
         FROM chat_bindings b JOIN desktop_chat_bindings d USING(binding_id)
         JOIN participants p ON p.project=b.project AND p.id=b.participant
         JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant
         WHERE b.binding_id=?1 AND b.state='created' AND p.verifier=?2 AND p.revoked=0
           AND p.expires_at>unixepoch() AND m.active=1 AND m.binding_generation=1",
        params![binding, digest(&pilot.token)],
        |row| Ok(json!({"project":row.get::<_,String>(0)?,"team":row.get::<_,String>(1)?,
            "participant_id":row.get::<_,String>(2)?,"display_name":row.get::<_,String>(3)?,
            "provider":row.get::<_,String>(4)?,"manager_participant_id":row.get::<_,String>(5)?,
            "workspace":row.get::<_,String>(6)?,"chat_session_id":row.get::<_,String>(7)?,
            "binding_id":binding})),
    ).optional()?;
    let Some(mut saved) = saved else {
        return Ok(error("unauthorized"));
    };
    if project.is_some_and(|project| saved["project"] != project) {
        return Ok(error("unauthorized"));
    }
    let project = saved["project"].as_str().ok_or("missing project")?;
    let team = saved["team"].as_str().ok_or("missing team")?;
    let plan = proposal(&c, project, team)?;
    let team_name = plan
        .get("team_name")
        .cloned()
        .unwrap_or_else(|| json!(team));
    let project_name = plan
        .get("project_name")
        .cloned()
        .unwrap_or_else(|| json!(project));
    let links = relationships(&c, project, team)?;
    let project_authority = rules::project_authority(&c, project)?;
    saved["team_name"] = team_name;
    saved["project_name"] = project_name;
    if let Some((_, manager)) = project_authority {
        saved["is_project_owner"] = json!(saved["participant_id"] == manager);
        saved["project_owner_participant_id"] = json!(manager);
        saved["rules_scope"] = json!("project");
    }
    let member = plan["members"]
        .as_array()
        .and_then(|members| {
            members
                .iter()
                .find(|member| member["participant_id"] == saved["participant_id"])
        })
        .ok_or("participant missing from saved setup")?;
    saved["role"] = member["role"].clone();
    if saved["participant_id"] == plan["manager_participant_id"] {
        let mut query = c.prepare(
            "SELECT DISTINCT t.manager, COALESCE(b.display_name,t.manager), t.team
             FROM teams t JOIN participants p ON p.project=t.project AND p.id=t.manager
             JOIN team_members m ON m.project=t.project AND m.team=t.team AND m.participant=t.manager
             JOIN grants g ON g.project=t.project AND g.peer=t.manager
             LEFT JOIN chat_bindings b ON b.project=t.project AND b.team=t.team AND b.participant=t.manager
             WHERE t.project=?1 AND t.team<>?2 AND g.principal=?3 AND g.action='send'
               AND g.revoked=0 AND p.revoked=0 AND p.expires_at>unixepoch() AND m.active=1
             ORDER BY t.manager",
        )?;
        let contacts = query.query_map(params![saved["project"].as_str(), saved["team"].as_str(), saved["participant_id"].as_str()], |row| {
            Ok(json!({"participant_id":row.get::<_,String>(0)?, "display_name":row.get::<_,String>(1)?, "team_id":row.get::<_,String>(2)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        saved["authorized_manager_contacts"] = json!(contacts);
    }
    if let Some(link) = links.as_array().and_then(|links| {
        links
            .iter()
            .find(|link| link["member_id"] == saved["participant_id"])
    }) {
        saved["chat_relationship"] = link.clone();
    }
    Ok(json!({"ok":true,"identity":saved}))
}

pub(crate) fn reserve(project: &str, team: &str, info: &Value) -> Result<Value, Failure> {
    let manager = &info["desktop_manager"];
    let provider = manager["provider"].as_str().ok_or("invalid manager host")?;
    let host = manager["host"].as_str().ok_or("invalid manager identity")?;
    let creator_binding = manager["binding"]
        .as_str()
        .ok_or("invalid manager binding")?;
    let cwd = Path::new(info["workspace"].as_str().ok_or("invalid workspace")?);
    let mut c = owner_connection(project)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let plan = proposal(&tx, project, team)?;
    let revision: i64 = tx.query_row(
        "SELECT roster_revision FROM teams WHERE project=?1 AND team=?2",
        params![project, team],
        |row| row.get(0),
    )?;
    let manager_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_bindings b JOIN desktop_chat_bindings d USING(binding_id)
         JOIN teams t ON t.project=b.project AND t.team=b.team AND t.manager=b.participant
         JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant
         WHERE b.project=?1 AND b.team=?2 AND b.binding_id=?3 AND b.provider=?4 AND b.cwd=?5
         AND b.state='created' AND d.host_identity=?6 AND m.active=1 AND m.binding_generation=1)",
        params![project, team, creator_binding, provider, cwd.to_string_lossy(), host],
        |row| row.get(0),
    )?;
    if !manager_active
        || revision != 1
        || plan != info["proposal"]
        || status(&tx, project, team)?["chats"] != info["existing_chats"]
    {
        return Ok(error("setup_changed"));
    }
    if info["combined_setup"] == true {
        let approved_rules = plan["rules_content_sha256"]
            .as_str()
            .ok_or("missing approved rules")?;
        let rules_match: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM team_rules_heads h JOIN team_rules_versions v
             USING(project,team,revision) JOIN project_rule_authority a ON a.project=h.project AND a.team=h.team
             WHERE h.project=?1 AND v.sha256=?2)",
            params![project, approved_rules],
            |row| row.get(0),
        )?;
        if !rules_match {
            return Ok(error("setup_changed"));
        }
    }
    tx.execute_batch(CREATOR_SCHEMA)?;
    let mut requests = Vec::new();
    let mut unavailable = Vec::new();
    for member in plan["members"].as_array().ok_or("invalid roster")? {
        if member["participant_id"] == plan["manager_participant_id"] {
            continue;
        }
        if member["provider"] != provider {
            unavailable.push(member["participant_id"].clone());
            continue;
        }
        let Some(binding) = claim(&tx, project, team, member, &manager["participant"], cwd)? else {
            continue;
        };
        observe(
            &tx,
            &binding,
            None,
            "creating",
            if provider == "claude" {
                CLAUDE_RESERVED
            } else {
                DESKTOP_RESERVED
            },
        )?;
        tx.execute(
            "INSERT INTO desktop_chat_creators VALUES (?1,?2,?3,?4,NULL)",
            params![
                binding,
                creator_binding,
                host,
                (provider == "codex").then_some(host)
            ],
        )?;
        requests.push(json!({
            "participant": member["participant_id"], "claim_id": binding,
            "title": member["display_name"], "prompt": desktop_start_prompt(project, team, &binding),
        }));
    }
    let mut outcome = status(&tx, project, team)?;
    let mut launch = json!({
        "manager_thread_id": host, "workspace": cwd, "requests": requests,
        "unavailable_on_manager_host": unavailable,
    });
    let route = if provider == "claude" {
        launch["next_step"] = json!(
            "In this manager chat call Claude Desktop's mcp__ccd_session__start_session once per new request with initiation=user_asked, context=fresh, use_worktree=false and the supplied title and prompt. Use the participant ID as name if the tool requires a name. Keep the current local folder. The new child uses the welcome to register itself and read its rules. Check get_team_status for its recorded creator and member IDs. A missing tool or uncertain launch must be reported without retrying the claim. Do not use a terminal or CLI. Members on a different host cannot be launched from this chat."
        );
        "claude_desktop_launch"
    } else {
        launch["next_step"] = json!(
            "In this manager chat use Codex Desktop's create_thread once per new request with the supplied title and prompt. Use the manager's exact local project and full checkout. If its projectId is null, use the project confirmed by the owner for that checkout and host. Stop on conflicting evidence. The member registers while fetching its rules. Verify the member's project and check get_team_status for its recorded creator and member IDs. A missing tool or uncertain launch must be reported without retrying the claim. Do not use a terminal or CLI. Members on a different host cannot be launched from this chat."
        );
        "codex_desktop_launch"
    };
    outcome[route] = launch;
    let instructions = outcome[route]["next_step"].as_str().unwrap_or_default();
    outcome[route]["next_step"] = json!(format!(
        "{instructions} Immediately after each successful native launch, call record_desktop_member_launch with project, team, the request's claim_id and the exact child_id returned by the native launch tool. For Claude use the Desktop ID and for Codex use the thread ID. The child may wait for this registration before it can onboard."
    ));
    tx.commit()?;
    Ok(outcome)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemberLaunchReport {
    project: String,
    team: String,
    claim_id: String,
    child_id: String,
}

pub(crate) fn record_member_launch(
    pilot: &Pilot,
    req: &MemberLaunchReport,
) -> Result<Value, Failure> {
    let mut connection = pilot.connection()?;
    let tx = pilot.transaction(&mut connection, TransactionBehavior::Immediate)?;
    let (Some(actor), Some(binding)) = (
        principal(&tx, &req.project, &pilot.token)?,
        pilot.chat_binding.as_deref(),
    ) else {
        return Ok(error("unauthorized"));
    };
    let manager: Option<(String, String)> = tx.query_row(
        "SELECT b.provider,d.host_identity FROM chat_bindings b
         JOIN desktop_chat_bindings d USING(binding_id)
         JOIN teams t ON t.project=b.project AND t.team=b.team AND t.manager=b.participant
         JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant
         WHERE b.binding_id=?1 AND b.project=?2 AND b.team=?3 AND b.participant=?4
           AND b.state='created' AND t.roster_revision=1 AND m.active=1 AND m.binding_generation=1",
        params![binding, req.project, req.team, actor],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    let Some((provider, host)) = manager else {
        return Ok(error("unauthorized"));
    };
    if !host_id_valid(&req.claim_id)
        || req.child_id == host
        || !match provider.as_str() {
            "claude" => valid_claude_desktop_id(&req.child_id),
            "codex" => host_id_valid(&req.child_id),
            _ => false,
        }
    {
        return Ok(error("invalid_chat_identity"));
    }
    let reservation: Option<(String, Option<String>)> = tx.query_row(
        "SELECT b.state,a.member_desktop_id FROM chat_bindings b JOIN desktop_chat_creators a USING(binding_id)
         JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant
         WHERE b.project=?1 AND b.team=?2 AND b.binding_id=?3 AND b.provider=?4 AND b.manager=?5
           AND a.creator_binding_id=?6 AND a.creator_host_id=?7 AND m.active=1 AND m.binding_generation=1
           AND (b.state='created' OR (b.state='creating' AND b.note=?8))",
        params![req.project, req.team, req.claim_id, provider, actor, binding, host,
            if provider == "claude" { CLAUDE_RESERVED } else { DESKTOP_RESERVED }],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    let Some((state, reported)) = reservation else {
        return Ok(error("claim_unavailable"));
    };
    if let Some(reported) = reported {
        if reported != req.child_id {
            return Ok(error("launch_identity_conflict"));
        }
    } else if state == "creating" {
        let changed = tx.execute(
            "UPDATE desktop_chat_creators SET member_desktop_id=?1 WHERE binding_id=?2
             AND NOT EXISTS(SELECT 1 FROM desktop_chat_creators a JOIN chat_bindings b USING(binding_id)
                            WHERE b.project=?3 AND b.provider=?4 AND a.binding_id<>?2 AND a.member_desktop_id=?1)",
            params![req.child_id, req.claim_id, req.project, provider],
        )?;
        if changed != 1 {
            return Ok(error("launch_identity_conflict"));
        }
    } else {
        return Ok(error("claim_unavailable"));
    }
    tx.commit()?;
    Ok(json!({"ok":true,"state":"launch_recorded","claim_id":req.claim_id}))
}

fn user_home() -> Option<PathBuf> {
    platform::user_home()
}

fn visit_files(root: &Path, depth: usize, visit: &mut impl FnMut(&Path)) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth > 0 {
                visit_files(&entry.path(), depth - 1, visit);
            } else if kind.is_file() {
                visit(&entry.path());
            }
        }
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let file = File::open(path).ok()?;
    // serde_json reads from the supplied reader one byte at a time.
    serde_json::from_reader(BufReader::new(file.take(2 * 1024 * 1024))).ok()
}

fn records(path: &Path, bytes: u64) -> Option<impl Iterator<Item = Value>> {
    let file = File::open(path).ok()?;
    Some(
        BufReader::new(file.take(bytes))
            .lines()
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_str(&line).ok()),
    )
}

fn same_workspace(observed: &Value, expected: &Path) -> bool {
    observed
        .as_str()
        .and_then(|path| Path::new(path).canonicalize().ok())
        .zip(expected.canonicalize().ok())
        .is_some_and(|(actual, expected)| actual == expected)
}

fn same_chat_title(observed: &str, approved: &str) -> bool {
    // Desktop hosts may remove emoji presentation selectors while saving a title.
    let visible = |c: &char| !matches!(c, '\u{fe0e}' | '\u{fe0f}');
    observed
        .chars()
        .filter(visible)
        .eq(approved.chars().filter(visible))
}

#[cfg(test)]
mod title_tests {
    use super::same_chat_title;

    #[test]
    fn title_matching_only_ignores_emoji_presentation_selectors() {
        assert!(same_chat_title(
            "🏛 Blueprint (Architect)",
            "🏛️ Blueprint (Architect)"
        ));
        assert!(same_chat_title(
            "🛡︎ Sentinel (Tester)",
            "🛡️ Sentinel (Tester)"
        ));
        assert!(!same_chat_title(
            "🏛 Blueprint (Architect)",
            "🛡️ Blueprint (Architect)"
        ));
        assert!(!same_chat_title(
            "🏛 Other (Architect)",
            "🏛️ Blueprint (Architect)"
        ));
        assert!(!same_chat_title(
            "🏛 Blueprint (Tester)",
            "🏛️ Blueprint (Architect)"
        ));
        assert!(!same_chat_title(
            "👩💻 Member (Developer)",
            "👩‍💻 Member (Developer)"
        ));
    }
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(user_home()?.join(".codex")))
}

fn codex_session_path(root: &Path, id: &str) -> Option<PathBuf> {
    if !root.is_absolute() || !host_id_valid(id) {
        return None;
    }
    let sessions = root.join("sessions");
    let suffix = format!("-{id}.jsonl");
    let mut paths = Vec::new();
    visit_files(&sessions, 3, &mut |path| {
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("rollout-") && s.ends_with(&suffix))
        {
            paths.push(path.to_path_buf());
        }
    });
    let [path] = paths.as_slice() else {
        return None;
    };
    let path = path.canonicalize().ok()?;
    path.starts_with(sessions.canonicalize().ok()?)
        .then_some(path)
}

pub(in crate::chats) fn codex_workspace(id: &str) -> Option<String> {
    let session = codex_session_path(&codex_home()?, id)?;
    // The header is enough. Do not read chat messages to locate the workspace.
    let mut header = String::new();
    BufReader::new(File::open(session).ok()?.take(64 * 1024))
        .read_line(&mut header)
        .ok()?;
    if !header.ends_with('\n') {
        return None;
    }
    let record: Value = serde_json::from_str(&header).ok()?;
    if record["type"] != "session_meta" || record["payload"]["id"] != id {
        return None;
    }
    let cwd = record["payload"]["cwd"].as_str()?;
    Path::new(cwd).is_absolute().then_some(cwd.to_owned())
}

pub(in crate::chats) fn codex_launch(
    id: &str,
    cwd: &Path,
    name: &Value,
    welcome: &str,
    first_turn: bool,
) -> Option<bool> {
    let name = name.as_str()?;
    let root = codex_home()?;
    let title = records(&root.join("session_index.jsonl"), 32 * 1024 * 1024)?
        .filter(|row| row["id"] == id)
        .last()?;
    if !title["thread_name"]
        .as_str()
        .is_some_and(|title| same_chat_title(title, name))
    {
        return None;
    }
    let path = codex_session_path(&root, id)?;
    let mut events = records(&path, 8 * 1024 * 1024)?;
    let meta = events.next()?;
    if meta["type"] != "session_meta"
        || meta["payload"]["id"] != id
        || !same_workspace(&meta["payload"]["cwd"], cwd)
    {
        return None;
    }
    let mut current = false;
    for event in events {
        let data = &event["payload"];
        if event["type"] == "response_item"
            && data["type"] == "function_call_output"
            && data["namespace"] == "codex_app"
            && data["name"] == "create_thread"
        {
            current |= data["output"] == welcome;
        }
        if first_turn && current {
            return Some(true);
        }
        if event["type"] == "event_msg" && data["type"] == "task_complete" {
            return current.then_some(true);
        }
    }
    None
}

fn valid_claude_desktop_id(id: &str) -> bool {
    id.strip_prefix("local_").is_some_and(host_id_valid)
}

fn claude_record(id: &str, cwd: &Path) -> Option<Value> {
    if !valid_claude_desktop_id(id) {
        return None;
    }
    let root = platform::claude_desktop_sessions()?;
    let name = format!("{id}.json");
    let mut paths = Vec::new();
    visit_files(&root, 3, &mut |path| {
        if path.file_name().and_then(|filename| filename.to_str()) == Some(name.as_str()) {
            paths.push(path.to_path_buf());
        }
    });
    let [path] = paths.as_slice() else {
        return None;
    };
    let record = read_json(path)?;
    (record["sessionId"] == id
        && record["cliSessionId"].as_str().is_some_and(host_id_valid)
        && record["isArchived"] != true
        && same_workspace(&record["cwd"], cwd))
    .then_some(record)
}

fn claude_welcome(cli_id: &str, cwd: &Path, prompt: &str) -> Option<()> {
    let root = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(user_home()?.join(".claude")))?
        .join("projects");
    let name = format!("{cli_id}.jsonl");
    let mut paths = Vec::new();
    visit_files(&root, 1, &mut |path| {
        if path.file_name().and_then(|name| name.to_str()) == Some(name.as_str()) {
            paths.push(path.to_path_buf());
        }
    });
    let [path] = paths.as_slice() else {
        return None;
    };
    let first = records(path, 2 * 1024 * 1024)?
        .find(|row| row["type"] == "user" && row["isMeta"] != true)?;
    (first["sessionId"] == cli_id
        && first["promptSource"] == "sdk"
        && same_workspace(&first["cwd"], cwd)
        && first["message"]["content"]
            .as_str()
            .is_some_and(|s| s.contains(prompt)))
    .then_some(())
}

pub(in crate::chats) fn bind_claude(
    project: &str,
    team: &str,
    claim: &str,
    host: &str,
    cwd: &str,
    member: &str,
) -> Result<bool, Failure> {
    let mut c = owner_connection(project)?;
    if !creators_exist(&c)? {
        return Ok(false);
    }
    let reserved: Option<(String, String, Option<String>)> = c.query_row(
        "SELECT a.creator_host_id,b.display_name,
           (SELECT sibling.creator_desktop_id FROM desktop_chat_creators sibling
            JOIN desktop_chat_bindings d USING(binding_id)
            WHERE sibling.creator_binding_id=a.creator_binding_id AND sibling.creator_desktop_id IS NOT NULL
            LIMIT 1)
         FROM chat_bindings b JOIN desktop_chat_creators a USING(binding_id)
         WHERE b.project=?1 AND b.team=?2 AND b.binding_id=?3 AND b.cwd=?4 AND b.provider='claude'
         AND b.state='creating' AND b.note=?5 AND a.member_desktop_id=?6",
        params![project, team, claim, cwd, CLAUDE_RESERVED, member],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    let Some((creator, title, known_parent)) = reserved else {
        return Ok(false);
    };
    let path = Path::new(cwd);
    let Some(child) = claude_record(member, path) else {
        return Ok(false);
    };
    let Some(cli_id) = child["cliSessionId"].as_str() else {
        return Ok(false);
    };
    let Some(parent) = child["spawnedFrom"]["sessionId"].as_str() else {
        return Ok(false);
    };
    if member == parent
        || (member != host && cli_id != host)
        || !child["title"]
            .as_str()
            .is_some_and(|saved| same_chat_title(saved, &title))
        || known_parent.as_deref().is_some_and(|known| known != parent)
        || !claude_record(parent, path)
            .is_some_and(|record| parent == creator || record["cliSessionId"] == creator)
        || claude_welcome(cli_id, path, &desktop_start_prompt(project, team, claim)).is_none()
    {
        return Ok(false);
    }
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE OR IGNORE chat_bindings SET host_id=?1,state='created',
          note='Claude Desktop child verified; rules adoption is checked separately',
          observed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE project=?2 AND team=?3 AND binding_id=?4 AND provider='claude' AND cwd=?5
           AND state='creating' AND note=?6 AND host_id IS NULL
           AND EXISTS(SELECT 1 FROM desktop_chat_creators a JOIN chat_bindings b ON b.binding_id=a.creator_binding_id
               JOIN desktop_chat_bindings d ON d.binding_id=b.binding_id
               JOIN teams t ON t.project=b.project AND t.team=b.team AND t.manager=b.participant
               JOIN team_members manager ON manager.project=t.project AND manager.team=t.team AND manager.participant=t.manager
               JOIN team_members member ON member.project=t.project AND member.team=t.team AND member.participant=chat_bindings.participant
               WHERE a.binding_id=?4 AND a.creator_host_id=?7 AND d.host_identity=?7 AND b.cwd=?5
               AND a.member_desktop_id=?8
               AND b.provider='claude' AND b.state='created' AND t.project=?2 AND t.team=?3 AND t.roster_revision=1
               AND manager.active=1 AND manager.binding_generation=1 AND member.active=1 AND member.binding_generation=1)",
        params![cli_id, project, team, claim, cwd, CLAUDE_RESERVED, creator, member],
    )?;
    if changed != 1 {
        return Ok(false);
    }
    desktop::register_host_identity(&tx, claim, host)?;
    tx.execute(
        "UPDATE desktop_chat_creators SET member_desktop_id=?1,creator_desktop_id=?2 WHERE binding_id=?3",
        params![member, parent, claim],
    )?;
    tx.commit()?;
    Ok(true)
}

pub(in crate::chats) fn record_codex_creator(
    tx: &Transaction<'_>,
    claim: &str,
    creator_binding: &str,
    creator: &str,
    member: &str,
) -> rusqlite::Result<()> {
    tx.execute_batch(CREATOR_SCHEMA)?;
    let changed = tx.execute(
        "INSERT INTO desktop_chat_creators VALUES (?1,?2,?3,?3,?4)
         ON CONFLICT(binding_id) DO UPDATE SET member_desktop_id=excluded.member_desktop_id
         WHERE creator_binding_id=excluded.creator_binding_id AND creator_host_id=excluded.creator_host_id",
        params![claim, creator_binding, creator, member],
    )?;
    if changed != 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}
