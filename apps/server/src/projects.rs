//! Account-local project invitations. Team and mailbox grants live separately.
use super::*;
use std::{fs, path::Path};

type Failure = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug)]
pub(super) struct RosterConflict {
    pub(super) participant: String,
}

impl std::fmt::Display for RosterConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "participant {} already belongs to another team or project",
            self.participant
        )
    }
}

impl std::error::Error for RosterConflict {}

pub(super) fn roster_lock(root: &Path) -> Result<fs::File, Box<dyn std::error::Error>> {
    private_storage::check(root)?;
    let path = root.join(".roster-lock");
    let file = platform::private_options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    private_storage::check(&path)?;
    file.try_lock()
        .map_err(|_| "roster operation busy; retry later")?;
    Ok(file)
}

pub(super) fn check_roster(
    root: &Path,
    project: &str,
    team: &str,
    participants: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    {
        let db = root
            .parent()
            .ok_or("invalid mailbox root")?
            .join("rallysmith.sqlite");
        if !db.try_exists()? {
            return Ok(());
        }
        local_account::validate_storage(&db)?;
        let connection = connect(&db)?;
        let has_memberships: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='project_memberships')",
            [], |row| row.get(0),
        )?;
        for participant in participants {
            let roster_conflict = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM team_members WHERE active=1 AND participant=?1 COLLATE NOCASE
                 AND NOT (project=?2 AND (?3='' OR team=?3)))",
                params![participant,project,team], |row| row.get::<_, bool>(0),
            )?;
            let project_conflict = has_memberships && connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_memberships WHERE participant=?1 COLLATE NOCASE AND project<>?2)",
                params![participant,project], |row| row.get::<_, bool>(0),
            )?;
            if roster_conflict || project_conflict {
                return Err(Box::new(RosterConflict {
                    participant: (*participant).into(),
                }));
            }
        }
    }
    Ok(())
}

fn mailbox(project: &str) -> Result<PathBuf, Failure> {
    if !local_account::local_id(project) {
        return Err("invalid project".into());
    }
    let db = local_account::database_path().map_err(|e| e.to_string())?;
    local_account::validate_storage(&db)?;
    Ok(db)
}

pub(super) fn command(args: &[String]) -> Result<bool, Box<dyn std::error::Error>> {
    match args.get(1).map(String::as_str) {
        Some("issue-manager-code-local") => {
            let [_, _, project, manager] = args else {
                return Err("usage: issue-manager-code-local PROJECT MANAGER".into());
            };
            issue_manager_code(project, manager)?;
            return Ok(true);
        }
        _ => {}
    }
    Ok(false)
}

const ACTIVE_MANAGER: &str = "SELECT EXISTS(
    SELECT 1 FROM teams t JOIN team_members m
      ON m.project=t.project AND m.team=t.team AND m.participant=t.manager
    JOIN participants p ON p.project=t.project AND p.id=t.manager
    WHERE t.project=?1 AND t.manager=?2 AND m.active=1 AND p.revoked=0 AND p.expires_at>unixepoch()
)";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ManagerInvitationRequest {
    project: String,
    team: String,
    request_id: String,
}

pub(super) fn issue_bound_manager_code(
    pilot: Pilot,
    request: ManagerInvitationRequest,
) -> rusqlite::Result<Value> {
    if !valid_id(&request.project) || !valid_id(&request.team) || !valid_id(&request.request_id) {
        return Ok(error("invalid_request"));
    }
    let Some(binding) = &pilot.chat_binding else {
        return Ok(error("unauthorized"));
    };
    let mut connection = pilot.connection()?;
    let tx = pilot.transaction(&mut connection, TransactionBehavior::Immediate)?;
    let Some(manager) = principal(&tx, &request.project, &pilot.token)? else {
        return Ok(error("unauthorized"));
    };
    let allowed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM teams t JOIN team_members m
         ON m.project=t.project AND m.team=t.team AND m.participant=t.manager
         JOIN chat_bindings b ON b.project=m.project AND b.team=m.team AND b.participant=m.participant
         WHERE t.project=?1 AND t.team=?2 AND t.manager=?3 AND m.active=1 AND m.binding_generation=1
         AND b.binding_id=?4 AND b.state='created')",
        params![request.project, request.team, manager, binding],
        |row| row.get(0),
    )?;
    if !allowed {
        return Ok(error("unauthorized"));
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS manager_invitation_codes(
            verifier BLOB PRIMARY KEY, issuer TEXT NOT NULL, expires_at INTEGER NOT NULL, redeemed_team TEXT);
         CREATE TABLE IF NOT EXISTS manager_invitation_requests(
            project TEXT NOT NULL, manager TEXT NOT NULL, request_id TEXT NOT NULL,
            verifier BLOB NOT NULL, PRIMARY KEY(project,manager,request_id));",
    )?;
    let mut mac = HmacSha256::new_from_slice(pilot.token.as_bytes())
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    mac.update(b"rallysmith-manager-invitation-v1\0");
    for part in [&request.project, &manager, &request.request_id] {
        mac.update(&(part.len() as u64).to_be_bytes());
        mac.update(part.as_bytes());
    }
    let secret = hex::encode(mac.finalize().into_bytes());
    let verifier = digest(&secret);
    let existing: Option<Vec<u8>> = tx.query_row(
        "SELECT verifier FROM manager_invitation_requests WHERE project=?1 AND manager=?2 AND request_id=?3",
        params![request.project, manager, request.request_id],
        |row| row.get(0),
    ).optional()?;
    if let Some(existing) = existing {
        if existing != verifier {
            return Ok(error("request_conflict"));
        }
        let available: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM manager_invitation_codes WHERE verifier=?1 AND issuer=?2
             AND expires_at>unixepoch() AND redeemed_team IS NULL)",
            params![verifier, manager],
            |row| row.get(0),
        )?;
        if !available {
            return Ok(error("invitation_unavailable"));
        }
    } else {
        tx.execute(
            "INSERT INTO manager_invitation_codes(verifier,issuer,expires_at) VALUES(?1,?2,unixepoch()+3600)",
            params![verifier, manager],
        )?;
        tx.execute(
            "INSERT INTO manager_invitation_requests VALUES(?1,?2,?3,?4)",
            params![request.project, manager, request.request_id, verifier],
        )?;
    }
    let expires_at: i64 = tx.query_row(
        "SELECT expires_at FROM manager_invitation_codes WHERE verifier=?1",
        [verifier],
        |row| row.get(0),
    )?;
    tx.commit()?;
    Ok(
        json!({"ok":true,"code":format!("{}.{}",request.project,secret),"expires_at_epoch":expires_at}),
    )
}

fn issue_manager_code(project: &str, manager: &str) -> Result<(), Box<dyn std::error::Error>> {
    let pilot = local_account::pilot(project, manager)?;
    let mut connection = pilot.connection()?;
    let tx = pilot.transaction(&mut connection, TransactionBehavior::Immediate)?;
    if principal(&tx, project, &pilot.token)?.as_deref() != Some(manager)
        || !tx.query_row(ACTIVE_MANAGER, params![project, manager], |row| {
            row.get::<_, bool>(0)
        })?
    {
        return Err("active project manager required".into());
    }
    let has_setup: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM teams t JOIN team_setup_records s
         ON s.project=t.project AND s.team=t.team WHERE t.project=?1 AND t.manager=?2)",
        params![project, manager],
        |row| row.get(0),
    )?;
    if !has_setup {
        return Err("manager invitations require a guided project".into());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS manager_invitation_codes(
        verifier BLOB PRIMARY KEY, issuer TEXT NOT NULL, expires_at INTEGER NOT NULL,
        redeemed_team TEXT)",
    )?;
    let secret = local_account::random_token()?;
    tx.execute(
        "INSERT INTO manager_invitation_codes(verifier,issuer,expires_at) VALUES(?1,?2,unixepoch()+3600)",
        params![digest(&secret), manager],
    )?;
    tx.commit()?;
    if crate::terminal_output::human() {
        crate::terminal_output::message(
            "Manager invitation created",
            &format!("  Code        {project}.{secret}\n  Expires in  1 hour"),
            Some("Give this code to the manager joining your project."),
        )?;
    } else {
        crate::terminal_output::report(
            "Manager invitation",
            json!({"ok":true,"code":format!("{project}.{secret}"),"expires_in_seconds":3600}),
        )?;
    }
    Ok(())
}

#[derive(Serialize)]
pub(super) struct ManagerJoin {
    pub(super) code: String,
    /// Internal team ID generated for the approved Desktop setup.
    pub(super) team: String,
    /// Internal manager ID generated for the approved Desktop setup.
    pub(super) manager: String,
    /// Internal member IDs generated for the approved Desktop setup.
    pub(super) members: Vec<String>,
    pub(super) setup: team_setup::JoinedSetup,
}

#[derive(Debug)]
pub(super) struct InvitationExpired;

impl std::fmt::Display for InvitationExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invitation expired")
    }
}

impl std::error::Error for InvitationExpired {}

#[derive(Serialize)]
pub(super) struct FreshTeam {
    pub(super) project: String,
    /// Internal team ID generated for the approved Desktop setup.
    pub(super) team: String,
    /// Internal manager ID generated for the approved Desktop setup.
    pub(super) manager: String,
    /// Internal member IDs generated for the approved Desktop setup.
    pub(super) members: Vec<String>,
    pub(super) setup: team_setup::JoinedSetup,
}

pub(super) fn create_desktop_project(
    request: FreshTeam,
    origin: chats::DesktopOrigin,
) -> Result<Value, Box<dyn std::error::Error>> {
    if !local_account::local_id(&request.project)
        || !local_account::local_id(&request.team)
        || request.members.is_empty()
        || request.setup.manager_provider != origin.provider
    {
        return Err("invalid project setup".into());
    }
    request.setup.validate(&request.members)?;
    request.setup.roster_names()?;
    let project_name = request
        .setup
        .project_name
        .clone()
        .ok_or("missing project display name")?;
    let team_name = request.setup.team_name.clone();
    let participants: Vec<String> = std::iter::once(request.manager.clone())
        .chain(request.members.iter().cloned())
        .collect();
    let mut distinct = std::collections::HashSet::new();
    if participants
        .iter()
        .any(|id| !local_account::local_id(id) || !distinct.insert(id.to_ascii_lowercase()))
    {
        return Err("invalid or duplicate participant".into());
    }
    let request_hash = Sha256::digest(serde_json::to_vec(&request)?).to_vec();
    let mailboxes = local_account::mailboxes_dir()?;
    private_storage::create(mailboxes.parent().ok_or("invalid mailbox root")?)?;
    private_storage::create(&mailboxes)?;
    let _roster = roster_lock(&mailboxes)?;
    let dir = local_account::project_dir(&request.project)?;
    if dir.try_exists()? {
        let db = local_account::database_path()?;
        local_account::validate_storage(&db)?;
        let c = connect(&db)?;
        let table: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='desktop_fresh_requests')",
            [],
            |r| r.get(0),
        )?;
        if table {
            let same: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM desktop_fresh_requests f JOIN chat_bindings b
                 ON b.project=f.project AND b.team=f.team AND b.participant=f.manager
                 JOIN desktop_chat_bindings d USING(binding_id)
                 JOIN participants p ON p.project=b.project AND p.id=b.participant
                 JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant
                 WHERE f.project=?1 AND f.team=?2 AND f.manager=?3 AND f.request_digest=?4
                 AND b.provider=?5 AND d.host_identity=?6 AND b.cwd=?7 AND b.state='created'
                 AND p.revoked=0 AND p.expires_at>unixepoch() AND m.active=1 AND m.binding_generation=1)",
                params![request.project, request.team, request.manager, request_hash, origin.provider, origin.host, origin.workspace],
                |r| r.get(0),
            )?;
            if same {
                return Ok(
                    json!({"ok":true,"state":"project_created","project":request.project,"project_name":project_name,"team":request.team,"team_name":team_name,"manager":request.manager}),
                );
            }
        }
        return Err("existing or incomplete project; inspect before retry".into());
    }
    let roster: Vec<&str> = participants.iter().map(String::as_str).collect();
    check_roster(&mailboxes, &request.project, &request.team, &roster)?;
    let mut grants = Vec::new();
    for principal in &participants {
        for peer in participants.iter().filter(|peer| *peer != principal) {
            for action in [
                "send",
                "read",
                "receipt",
                "ack",
                "artifact_write",
                "artifact_read",
            ] {
                grants.push(Grant {
                    principal: principal.clone(),
                    peer: peer.clone(),
                    action: action.into(),
                });
            }
        }
    }
    let db = local_account::initialize_config(local_account::LocalSetup {
        project: request.project.clone(),
        participants: participants.clone(),
        grants,
        receipt: None,
    })?;
    // Partial initialization is retained for owner inspection and never overwritten.
    let mut c = connect(&db)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut rule_grants = vec![
        json!({"participant":request.manager,"action":"publish"}),
        json!({"participant":request.manager,"action":"readiness"}),
    ];
    for participant in &participants {
        for action in ["read", "ack"] {
            rule_grants.push(json!({"participant":participant,"action":action}));
        }
    }
    rules::configure(
        &tx,
        &request.project,
        &request.team,
        Some(&team_name),
        serde_json::from_value(json!({
            "manager":request.manager, "expected_roster_revision":null,
            "members":participants.iter().map(|id|json!({"participant":id,"required":true,"binding_generation":1})).collect::<Vec<_>>(),
            "grants":rule_grants
        }))?,
    )?;
    request.setup.record(
        &tx,
        &request.project,
        &request.team,
        &request.manager,
        &request.members,
    )?;
    chats::register_joined_manager(
        &tx,
        &request.project,
        &request.team,
        &request.manager,
        &origin,
    )?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS desktop_fresh_requests(project TEXT NOT NULL,team TEXT NOT NULL,manager TEXT NOT NULL,request_digest BLOB NOT NULL,PRIMARY KEY(project,team,manager))")?;
    tx.execute(
        "INSERT INTO desktop_fresh_requests VALUES(?1,?2,?3,?4)",
        params![request.project, request.team, request.manager, request_hash],
    )?;
    tx.commit()?;
    Ok(
        json!({"ok":true,"state":"project_created","project":request.project,"project_name":project_name,"team":request.team,"team_name":team_name,"manager":request.manager}),
    )
}

pub(super) fn invitation_rules(
    code: &str,
    origin: &chats::DesktopOrigin,
) -> Result<Value, Box<dyn std::error::Error>> {
    let (project, secret) = code.trim().split_once('.').ok_or("invalid invitation")?;
    if !local_account::local_id(project)
        || secret.len() != 64
        || !secret.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid invitation".into());
    }
    let mut connection = connect(&mailbox(project).map_err(|_| "invitation unavailable")?)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let verifier = digest(secret);
    let saved: Option<(String,bool,Option<String>)> = tx.query_row(
        "SELECT issuer,expires_at>unixepoch(),redeemed_team FROM manager_invitation_codes WHERE verifier=?1",
        [&verifier], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?;
    let (issuer, valid, redeemed) = saved.ok_or("invitation unavailable")?;
    if !valid {
        if redeemed.is_none() {
            return Err(Box::new(InvitationExpired));
        }
        return Err("invitation unavailable".into());
    }
    if !tx.query_row(ACTIVE_MANAGER, params![project, issuer], |row| {
        row.get::<_, bool>(0)
    })? {
        return Err("invitation unavailable".into());
    }
    let Some((owner_team, _)) = rules::project_authority(&tx, project)? else {
        return Err("project owner unavailable".into());
    };
    let project_name: String = tx.query_row(
        "SELECT json_extract(record,'$.proposal.project_name') FROM team_setup_records WHERE project=?1 AND team=?2",
        params![project, owner_team], |row| row.get(0))?;
    if let Some(team) = redeemed {
        let revision: Option<i64> = tx.query_row(
            "SELECT json_extract(s.record,'$.rules.revision') FROM desktop_join_requests j
             JOIN team_setup_records s ON s.project=?2 AND s.team=j.team
             JOIN chat_bindings b ON b.project=s.project AND b.team=s.team AND b.participant=j.manager
             JOIN desktop_chat_bindings d USING(binding_id)
             JOIN participants p ON p.project=b.project AND p.id=b.participant
             WHERE j.verifier=?1 AND j.team=?3 AND j.provider=?4 AND j.host=?5 AND j.workspace=?6
             AND b.state='created' AND d.host_identity=?5 AND p.revoked=0 AND p.expires_at>unixepoch()",
            params![verifier,project,team,origin.provider,origin.host,origin.workspace], |row| row.get(0)).optional()?;
        let revision = revision.ok_or("invitation unavailable")?;
        return tx.query_row(
            "SELECT content FROM team_rules_versions WHERE project=?1 AND team=?2 AND revision=?3",
            params![project,owner_team,revision], |row| Ok(json!({"content":row.get::<_,String>(0)?,"project_name":project_name}))).map_err(Into::into);
    }
    let mut rules = rules::current_project_rules(&tx, project, &owner_team)?
        .ok_or("project rules unavailable")?;
    rules["project_name"] = json!(project_name);
    Ok(rules)
}

pub(super) fn redeem_manager_code_for(
    request: ManagerJoin,
    origin: chats::DesktopOrigin,
) -> Result<Value, Box<dyn std::error::Error>> {
    let (project, secret) = request
        .code
        .trim()
        .split_once('.')
        .ok_or("invalid invitation code")?;
    if !local_account::local_id(project)
        || secret.len() != 64
        || !secret.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !local_account::local_id(&request.team)
        || request.members.is_empty()
    {
        return Err("invalid invitation or roster".into());
    }
    let participants: Vec<&str> = std::iter::once(request.manager.as_str())
        .chain(request.members.iter().map(String::as_str))
        .collect();
    let mut distinct = std::collections::HashSet::new();
    if participants
        .iter()
        .any(|id| !local_account::local_id(id) || !distinct.insert(id.to_ascii_lowercase()))
    {
        return Err("invalid or duplicate participant".into());
    }
    request.setup.validate(&request.members)?;
    let team_name = request.setup.team_name.clone();
    if request.setup.manager_provider != origin.provider {
        return Err("manager provider does not match the host".into());
    }
    let db = mailbox(project).map_err(|_| "invitation unavailable")?;
    let _roster = roster_lock(&local_account::mailboxes_dir()?)?;
    let mut connection = connect(&db)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let verifier = digest(secret);
    let request_digest = {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS desktop_join_requests(
            verifier BLOB PRIMARY KEY, request_digest BLOB NOT NULL, team TEXT NOT NULL,
            manager TEXT NOT NULL, provider TEXT NOT NULL, host TEXT NOT NULL, workspace TEXT NOT NULL)")?;
        let payload = serde_json::to_vec(&request)?;
        let digest = Sha256::digest(&payload).to_vec();
        let prior: Option<(Vec<u8>, String, String, String, String, String)> = tx.query_row(
            "SELECT request_digest,team,manager,provider,host,workspace FROM desktop_join_requests WHERE verifier=?1",
            [&verifier],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)),
        ).optional()?;
        if let Some((prior_digest, team, manager, provider, host, workspace)) = prior {
            if prior_digest != digest
                || team != request.team
                || manager != request.manager
                || provider != origin.provider
                || host != origin.host
                || workspace != origin.workspace
            {
                return Err("invitation unavailable".into());
            }
            let current: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM manager_invitation_codes i
                 JOIN chat_bindings b ON b.project=?2 AND b.team=i.redeemed_team AND b.participant=?3
                 JOIN desktop_chat_bindings d USING(binding_id)
                 JOIN participants p ON p.project=b.project AND p.id=b.participant
                 JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant
                 WHERE i.verifier=?1 AND i.redeemed_team=?4 AND i.expires_at>unixepoch()
                 AND b.provider=?5 AND d.host_identity=?6 AND b.cwd=?7 AND b.state='created'
                 AND m.active=1 AND m.binding_generation=1 AND p.revoked=0 AND p.expires_at>unixepoch())",
                params![verifier, project, manager, team, provider, host, workspace],
                |row| row.get(0),
            )?;
            if !current {
                return Err("invitation unavailable".into());
            }
            tx.commit()?;
            return Ok(
                json!({"ok":true,"state":"team_created","project":project,"team":team,"team_name":team_name,"manager":manager}),
            );
        }
        digest
    };
    let expired: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM manager_invitation_codes
         WHERE verifier=?1 AND expires_at<=unixepoch() AND redeemed_team IS NULL)",
        [&verifier],
        |row| row.get(0),
    )?;
    if expired {
        return Err(InvitationExpired.into());
    }
    let issuer: Option<String> = tx
        .query_row(
            "SELECT issuer FROM manager_invitation_codes
         WHERE verifier=?1 AND expires_at>unixepoch() AND redeemed_team IS NULL",
            [&verifier],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "invitation unavailable")?;
    let issuer = issuer.ok_or("invitation unavailable")?;
    if !tx.query_row(ACTIVE_MANAGER, params![project, issuer], |row| {
        row.get::<_, bool>(0)
    })? {
        return Err("invitation unavailable".into());
    }
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM teams WHERE project=?1 AND team=?2 COLLATE NOCASE)",
        params![project, request.team],
        |row| row.get(0),
    )?;
    if exists {
        return Err("team already exists".into());
    }
    request.setup.check_names(&tx, project, &request.team)?;
    check_roster(
        &local_account::mailboxes_dir()?,
        project,
        &request.team,
        &participants,
    )?;
    for id in &participants {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1 AND id=?2 COLLATE NOCASE)",
            params![project, id],
            |row| row.get(0),
        )?;
        if exists {
            return Err("participant identifier already in use in this project".into());
        }
    }
    let dir = local_account::project_dir(project)?;
    local_account::validate_project_storage(&dir)?;
    for id in &participants {
        let path = local_account::credential(&dir, id)?;
        // A valid private file without a participant row is an interrupted provisioning attempt.
        let token = if path.try_exists()? {
            local_account::read_token(&path)?
        } else {
            let token = local_account::random_token()?;
            local_account::write_new(&path, &token)?;
            token
        };
        let digest = digest(&token);
        tx.execute(
            "INSERT INTO participants(project,id,verifier) VALUES(?1,?2,?3)",
            params![project, id, digest],
        )?;
        tx.execute(
            "INSERT INTO credential_history VALUES(?1,?2,?3)",
            params![digest, project, id],
        )?;
    }
    let mut grants = vec![json!({"participant":request.manager,"action":"readiness"})];
    for id in &participants {
        for action in ["read", "ack"] {
            grants.push(json!({"participant":id,"action":action}));
        }
        for peer in participants.iter().filter(|peer| *peer != id) {
            for action in [
                "send",
                "read",
                "receipt",
                "ack",
                "artifact_write",
                "artifact_read",
            ] {
                tx.execute(
                    "INSERT INTO grants(project,principal,peer,action) VALUES(?1,?2,?3,?4)",
                    params![project, id, peer, action],
                )?;
            }
        }
    }
    // Only the two managers may exchange messages across these team boundaries.
    // Artifact access and ordinary members remain scoped to their own teams.
    for (principal, peer) in [(&issuer, &request.manager), (&request.manager, &issuer)] {
        for action in ["send", "read", "receipt", "ack"] {
            tx.execute(
                "INSERT INTO grants(project,principal,peer,action) VALUES(?1,?2,?3,?4)",
                params![project, principal, peer, action],
            )?;
        }
    }
    rules::configure(
        &tx,
        project,
        &request.team,
        Some(&request.setup.team_name),
        serde_json::from_value(json!({
            "manager":request.manager,"expected_roster_revision":null,
            "members":participants.iter().map(|id|json!({"participant":id,"required":true,"binding_generation":1})).collect::<Vec<_>>(),
            "grants":grants
        }))?,
    )?;
    {
        let mut setup = request.setup;
        let name: String = tx.query_row(
            "SELECT json_extract(s.record, '$.proposal.project_name')
             FROM team_setup_records s JOIN teams t ON t.project=s.project AND t.team=s.team
             WHERE t.project=?1 AND t.manager=?2",
            params![project, issuer],
            |row| row.get(0),
        )?;
        setup.project_name = Some(name);
        setup.record(
            &tx,
            project,
            &request.team,
            &request.manager,
            &request.members,
        )?;
    }
    {
        chats::register_joined_manager(&tx, project, &request.team, &request.manager, &origin)?;
        tx.execute(
            "INSERT INTO desktop_join_requests VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                verifier,
                request_digest,
                request.team,
                request.manager,
                origin.provider,
                origin.host,
                origin.workspace
            ],
        )?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_memberships(
        project TEXT NOT NULL, participant TEXT NOT NULL, PRIMARY KEY(project,participant))",
    )?;
    for id in &participants {
        tx.execute(
            "INSERT INTO project_memberships VALUES(?1,?2) ON CONFLICT DO NOTHING",
            params![project, id],
        )?;
    }
    tx.execute(
        "UPDATE manager_invitation_codes SET redeemed_team=?1 WHERE verifier=?2",
        params![request.team, verifier],
    )?;
    tx.commit()?;
    Ok(
        json!({"ok":true,"state":"team_created","project":project,"team":request.team,"team_name":team_name,"manager":request.manager}),
    )
}
