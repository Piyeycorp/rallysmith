//! Current rules adoption plus launcher-observed independent chats; never a liveness claim.
use super::*;
type Failure = Box<dyn std::error::Error>;
pub(super) const QUESTION: &str =
    "What is your first assignment? Include the goal, owner, scope and acceptance criteria.";
pub(super) fn create_schema(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE chat_rules_adoptions(binding_id TEXT NOT NULL,revision INTEGER NOT NULL,credential_generation INTEGER NOT NULL,acknowledged_at TEXT NOT NULL,PRIMARY KEY(binding_id,revision,credential_generation));
    CREATE TABLE first_assignment_requests(project TEXT NOT NULL,team TEXT NOT NULL,request_id TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(project,team,request_id));
    CREATE TABLE first_assignment_observations(project TEXT NOT NULL,team TEXT NOT NULL,request_id TEXT NOT NULL,host_id TEXT NOT NULL,observed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),PRIMARY KEY(project,team,request_id));
    CREATE TABLE chat_onboarding_observations(binding_id TEXT PRIMARY KEY,state TEXT NOT NULL,code TEXT NOT NULL,observed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')));")
}
pub(super) fn record_attempt(
    c: &Connection,
    binding: &str,
    state: &str,
    code: &str,
) -> rusqlite::Result<()> {
    c.execute("INSERT INTO chat_onboarding_observations(binding_id,state,code) VALUES(?1,?2,?3) ON CONFLICT(binding_id) DO UPDATE SET state=excluded.state,code=excluded.code,observed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')",params![binding,state,code])?;
    Ok(())
}
pub(super) fn record_adoption(
    tx: &Transaction<'_>,
    p: &Pilot,
    project: &str,
    team: &str,
    actor: &str,
    revision: i64,
    credential: i64,
    at: &str,
) -> rusqlite::Result<()> {
    let Some(binding) = &p.chat_binding else {
        return Ok(());
    };
    let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_bindings b JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant WHERE b.project=?1 AND b.team=?2 AND b.participant=?3 AND b.binding_id=?4 AND b.state IN ('creating','created') AND m.active=1 AND m.binding_generation=1)",params![project,team,actor,binding],|r|r.get(0))?;
    if !valid {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute(
        "INSERT OR IGNORE INTO chat_rules_adoptions VALUES(?1,?2,?3,?4)",
        params![binding, revision, credential, at],
    )?;
    Ok(())
}
pub(super) fn status_in(
    tx: &Transaction<'_>,
    p: &Pilot,
    r: &rules::TeamRef,
) -> rusqlite::Result<Value> {
    if !valid_id(&r.project) || !valid_id(&r.team) {
        return Ok(error("invalid_request"));
    }
    let rules = rules::readiness_in(tx, p, r)?;
    if rules["ok"] != true {
        return Ok(rules);
    }
    let mut ready = rules["readiness"]["rules_ready"] == true;
    let revision = rules["readiness"]["active_revision"].as_i64();
    let roster: i64 = tx.query_row(
        "SELECT roster_revision FROM teams WHERE project=?1 AND team=?2",
        params![r.project, r.team],
        |row| row.get(0),
    )?;
    let mut members = Vec::new();
    for member in rules["readiness"]["members"]
        .as_array()
        .ok_or(rusqlite::Error::InvalidQuery)?
    {
        let who = member["participant_agent_id"]
            .as_str()
            .ok_or(rusqlite::Error::InvalidQuery)?;
        let chat:Option<(String,Option<String>,String)>=tx.query_row("SELECT binding_id,host_id,state FROM chat_bindings WHERE project=?1 AND team=?2 AND participant=?3",params![r.project,r.team,who],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?;
        let evidence = if let Some((binding, _, _)) = &chat {
            tx.query_row("SELECT EXISTS(SELECT 1 FROM chat_rules_adoptions WHERE binding_id=?1 AND revision=?2 AND credential_generation=?3)",params![binding,revision,member["credential_generation"].as_i64()],|row|row.get::<_,bool>(0))?
        } else {
            false
        };
        let state = if member["state"] == "blocked" {
            "blocked"
        } else if member["binding_generation"] != 1 {
            "stale_binding"
        } else if let Some((_, host, observed)) = &chat {
            if observed != "created" || host.is_none() {
                "chat_unconfirmed"
            } else if member["state"] != "adopted" || !evidence {
                "awaiting_rules"
            } else {
                "ready"
            }
        } else {
            "awaiting_chat"
        };
        if member["required"] == true && state != "ready" {
            ready = false;
        }
        let (binding, host) = chat.map(|(b, h, _)| (Some(b), h)).unwrap_or((None, None));
        members.push(json!({"participant_id":who,"required":member["required"],"binding_generation":member["binding_generation"],"credential_generation":member["credential_generation"],"binding_id":binding,"host_chat_id":host,"rules_state":member["state"],"state":state}));
    }
    Ok(
        json!({"ok":true,"team_status":{"contract_version":"0.5","project_id":r.project,"team_id":r.team,"roster_revision":roster,"active_revision":revision,"ready_for_assignment":ready,"scope":"observed_chats_and_bound_rules_adoption","binding_evidence":chats::evidence(tx,&r.project,&r.team)?,"liveness":"not_assessed","members":members,"observed_at":rules["readiness"]["observed_at"]}}),
    )
}
pub(super) fn status(p: Pilot, r: rules::TeamRef) -> rusqlite::Result<Value> {
    let mut c = p.connection()?;
    let tx = p.transaction(&mut c, TransactionBehavior::Deferred)?;
    let mut result = status_in(&tx, &p, &r)?;
    if result["ok"] == true {
        let relationships = chats::relationships(&tx, &r.project, &r.team)?;
        if relationships
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
        {
            result["chat_relationships"] = relationships;
        }
    }
    Ok(result)
}
pub(super) fn request(p: Pilot, r: rules::TeamRef) -> rusqlite::Result<Value> {
    let mut c = p.connection()?;
    let tx = p.transaction(&mut c, TransactionBehavior::Immediate)?;
    let snapshot = status_in(&tx, &p, &r)?;
    if snapshot["ok"] != true {
        return Ok(snapshot);
    }
    if snapshot["team_status"]["ready_for_assignment"] != true {
        return Ok(error("team_not_ready"));
    }
    let Some(actor) = principal(&tx, &r.project, &p.token)? else {
        return Ok(error("unauthorized"));
    };
    let manager: String = tx.query_row(
        "SELECT manager FROM teams WHERE project=?1 AND team=?2",
        params![r.project, r.team],
        |row| row.get(0),
    )?;
    if actor != manager || p.chat_binding.is_none() {
        return Ok(error("manager_chat_required"));
    }
    let s = &snapshot["team_status"];
    let id = ids::stable(
        json!([
            r.project,
            r.team,
            s["roster_revision"],
            s["active_revision"],
            s["members"]
        ])
        .to_string()
        .as_bytes(),
    );
    let prior:Option<String>=tx.query_row("SELECT record FROM first_assignment_requests WHERE project=?1 AND team=?2 AND request_id=?3",params![r.project,r.team,id],|row|row.get(0)).optional()?;
    let record = if let Some(v) = prior {
        serde_json::from_str::<Value>(&v).map_err(|_| rusqlite::Error::InvalidQuery)?
    } else {
        let v = json!({"contract_version":"0.5","project_id":r.project,"team_id":r.team,"request_id":id,"manager_id":manager,"manager_binding_id":p.chat_binding,"rules_revision":s["active_revision"],"roster_revision":s["roster_revision"],"state":"prompt_prepared","prompt":QUESTION,"created_at":s["observed_at"]});
        tx.execute(
            "INSERT INTO first_assignment_requests VALUES(?1,?2,?3,?4)",
            params![r.project, r.team, id, v.to_string()],
        )?;
        v
    };
    tx.commit()?;
    Ok(json!({"ok":true,"assignment_request":record}))
}
pub(super) fn command(args: &[String]) -> Result<bool, Failure> {
    match args.get(1).map(String::as_str) {
        Some("get-team-status-local") if args.len() == 4 => {
            let c = chats::owner_connection(&args[2])?;
            let manager: String = c.query_row(
                "SELECT manager FROM teams WHERE project=?1 AND team=?2",
                params![args[2], args[3]],
                |r| r.get(0),
            )?;
            crate::terminal_output::report(
                "Team readiness",
                status(
                    local_account::pilot(&args[2], &manager)?,
                    rules::TeamRef {
                        project: args[2].clone(),
                        team: args[3].clone(),
                    },
                )?,
            )?;
        }
        Some("get-team-status-local") => {
            return Err("invalid onboarding arguments".into());
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn observe_question(
    project: &str,
    team: &str,
    binding: &str,
    host: &str,
) -> Result<(), Failure> {
    let mut c = chats::owner_connection(project)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let manager: String = tx.query_row(
        "SELECT manager FROM teams WHERE project=?1 AND team=?2",
        params![project, team],
        |r| r.get(0),
    )?;
    let p = chats::bound_pilot(project, team, &manager, binding)?;
    let s = status_in(
        &tx,
        &p,
        &rules::TeamRef {
            project: project.into(),
            team: team.into(),
        },
    )?;
    if s["team_status"]["ready_for_assignment"] != true {
        return Ok(());
    }
    let state = &s["team_status"];
    let id = ids::stable(
        json!([
            project,
            team,
            state["roster_revision"],
            state["active_revision"],
            state["members"]
        ])
        .to_string()
        .as_bytes(),
    );
    let prepared:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM first_assignment_requests r JOIN chat_bindings b ON b.project=r.project AND b.team=r.team WHERE r.project=?1 AND r.team=?2 AND r.request_id=?3 AND b.participant=?4 AND b.binding_id=?5 AND b.host_id=?6)",params![project,team,id,manager,binding,host],|r|r.get(0))?;
    if prepared {
        tx.execute("INSERT OR IGNORE INTO first_assignment_observations(project,team,request_id,host_id) VALUES(?1,?2,?3,?4)",params![project,team,id,host])?;
    }
    tx.commit()?;
    Ok(())
}
pub(super) fn observed_question(
    c: &Connection,
    project: &str,
    team: &str,
) -> Result<Option<String>, Failure> {
    let manager: String = c.query_row(
        "SELECT manager FROM teams WHERE project=?1 AND team=?2",
        params![project, team],
        |r| r.get(0),
    )?;
    let s = status(
        local_account::pilot(project, &manager)?,
        rules::TeamRef {
            project: project.into(),
            team: team.into(),
        },
    )?;
    if s["team_status"]["ready_for_assignment"] != true {
        return Ok(None);
    }
    let state = &s["team_status"];
    let id = ids::stable(
        json!([
            project,
            team,
            state["roster_revision"],
            state["active_revision"],
            state["members"]
        ])
        .to_string()
        .as_bytes(),
    );
    let observed:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM first_assignment_observations WHERE project=?1 AND team=?2 AND request_id=?3)",params![project,team,id],|r|r.get(0))?;
    Ok(if observed {
        Some(QUESTION.into())
    } else {
        None
    })
}
