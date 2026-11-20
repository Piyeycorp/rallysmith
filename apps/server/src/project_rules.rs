//! Owner-reviewed updates to the rules shared by every team in a project.
use super::*;

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Update {
    pub project: String,
    pub request_id: String,
    pub expected_revision: i64,
    pub content: String,
}

fn prepare_in(tx: &Transaction<'_>, pilot: &Pilot, request: &Update) -> rusqlite::Result<Value> {
    if !valid_id(&request.project)
        || !valid_id(&request.request_id)
        || request.expected_revision < 1
        || !content_valid(&request.content)
    {
        return Ok(error("invalid_request"));
    }
    let Some((team, manager)) = project_authority(tx, &request.project)? else {
        return Ok(error("project_owner_required"));
    };
    let actor = match authorize(tx, pilot, &request.project, &team, "publish")? {
        Ok(actor) => actor,
        Err(_) => return Ok(error("project_owner_required")),
    };
    let Some(binding) = pilot.chat_binding.as_deref() else {
        return Ok(error("chat_not_bound"));
    };
    let registered: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM desktop_chat_bindings WHERE binding_id=?1)",
        [binding],
        |row| row.get(0),
    )?;
    if !registered {
        return Ok(error("chat_not_bound"));
    }
    let previous: Option<(i64, Option<i64>, String)> = tx
        .query_row(
            "SELECT revision,previous_revision,content FROM team_rules_versions
         WHERE project=?1 AND team=?2 AND publisher=?3 AND request_id=?4",
            params![request.project, team, manager, request.request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((revision, predecessor, content)) = previous {
        if predecessor != Some(request.expected_revision) || content != request.content {
            return Ok(error("rules_request_conflict"));
        }
        return Ok(json!({"ok":true,"state":"existing","scope":"project_rules",
            "rules":record(tx,&request.project,&team,revision,false)?}));
    }
    if head(tx, &request.project, &team)? != Some(request.expected_revision) {
        return Ok(error("revision_conflict"));
    }
    let plan =
        chats::proposal(tx, &request.project, &team).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let project_name = plan["project_name"].as_str().unwrap_or(&request.project);
    let mut query = tx.prepare(
        "SELECT t.team,t.name,t.roster_revision,m.participant,m.binding_generation,p.generation,p.revoked
         FROM teams t JOIN team_members m ON m.project=t.project AND m.team=t.team
         JOIN participants p ON p.project=m.project AND p.id=m.participant
         WHERE t.project=?1 AND m.active=1 ORDER BY t.team,m.participant")?;
    let roster = query
        .query_map([&request.project], |row| {
            Ok(json!([
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, bool>(6)?
            ]))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let teams: i64 = tx.query_row(
        "SELECT COUNT(*) FROM teams WHERE project=?1",
        [&request.project],
        |row| row.get(0),
    )?;
    let snapshot = json!({"request":request,"owner":manager,"team":team,"binding":binding,
        "binding_generation":actor.binding,"credential_generation":actor.credential,"roster":roster});
    let message = format!(
        "Update the project rules?\n\nProject: {project_name}\nApplies to all {teams} teams in this project.\nCurrent revision: {}\nProposed revision: {}\n\nProposed project rules:\n{}\n\nApproving publishes this version for every team. Each manager and member must fetch and acknowledge the new version in their own chat.",
        request.expected_revision,
        request.expected_revision.saturating_add(1),
        request.content
    );
    Ok(
        json!({"ok":true,"state":"review_required","snapshot_sha256":hash(&snapshot.to_string()),
        "message":message,"affected_teams":teams,"project_owner_participant_id":manager}),
    )
}

pub(crate) fn prepare(pilot: Pilot, request: &Update) -> rusqlite::Result<Value> {
    let mut connection = pilot.connection()?;
    let tx = pilot.transaction(&mut connection, TransactionBehavior::Immediate)?;
    prepare_in(&tx, &pilot, request)
}

pub(crate) fn publish(
    pilot: Pilot,
    request: Update,
    reviewed_snapshot: &str,
) -> rusqlite::Result<Value> {
    let mut connection = pilot.connection()?;
    let tx = pilot.transaction(&mut connection, TransactionBehavior::Immediate)?;
    let prepared = prepare_in(&tx, &pilot, &request)?;
    if prepared["ok"] != true || prepared["state"] == "existing" {
        return Ok(prepared);
    }
    if prepared["snapshot_sha256"].as_str() != Some(reviewed_snapshot) {
        return Ok(error("review_changed"));
    }
    let (team, manager) =
        project_authority(&tx, &request.project)?.ok_or(rusqlite::Error::InvalidQuery)?;
    let approval_id = ids::stable(request.request_id.as_bytes());
    let expires_at: i64 = tx.query_row("SELECT unixepoch()+600", [], |row| row.get(0))?;
    approve(
        &tx,
        &request.project,
        &team,
        Approval {
            approval_id: approval_id.clone(),
            publisher: manager.clone(),
            expected_revision: Some(request.expected_revision),
            content: request.content.clone(),
            owner_decision_ref: approval_id.clone(),
            expires_at,
        },
    )
    .map_err(|_| rusqlite::Error::InvalidQuery)?;
    let mut outcome = publish_approved(
        &tx,
        Publish {
            project: request.project,
            team,
            request_id: request.request_id,
            approval_id,
            expected_revision: Some(request.expected_revision),
            content: request.content,
        },
        &manager,
    )?;
    if outcome["ok"] == true {
        outcome["scope"] = json!("project_rules");
        outcome["affected_teams"] = prepared["affected_teams"].clone();
        outcome["next_step"] = json!(
            "Fetch and acknowledge the active project rules in this manager chat, then coordinate adoption by the existing managers and members. Check each team's readiness. The owner communicates through managers."
        );
        tx.commit()?;
    }
    Ok(outcome)
}
