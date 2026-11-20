//! Local dashboard administration. Archive markers never change mailbox grants.
use super::*;

pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS workspace_archives (
    project TEXT NOT NULL, team TEXT NOT NULL, PRIMARY KEY(project,team)
);";

pub(crate) fn has_table(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspace_archives')",
        [],
        |r| r.get(0),
    )
}

pub(super) fn is_archived(c: &Connection, project: &str, team: &str) -> rusqlite::Result<bool> {
    if !has_table(c)? {
        return Ok(false);
    }
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_archives WHERE project=?1 AND team IN ('',?2))",
        params![project, team],
        |r| r.get(0),
    )
}

pub(super) fn archives(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    if !has_table(c)? {
        return Ok(Vec::new());
    }
    let mut q = c.prepare(
        "SELECT a.project,a.team,t.name FROM workspace_archives a
         LEFT JOIN teams t ON a.project=t.project AND a.team=t.team
         WHERE EXISTS(SELECT 1 FROM participants p WHERE p.project=a.project)
         AND (a.team='' OR t.team IS NOT NULL) ORDER BY a.project,a.team",
    )?;
    q.query_map([], |row| {
        let project: String = row.get(0)?;
        let team: String = row.get(1)?;
        Ok(json!({
            "project_id":project, "project_name":project_display_name(c, &project)?,
            "team_id":(!team.is_empty()).then_some(team), "team_name":row.get::<_,Option<String>>(2)?,
        }))
    })?
    .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ArchiveRequest {
    project: String,
    team: Option<String>,
    archived: bool,
}

pub(super) fn set_archive(r: ArchiveRequest) -> Result<Value, Failure> {
    if !valid_id(&r.project) || r.team.as_deref().is_some_and(|team| !valid_id(team)) {
        return Ok(error("invalid_request"));
    }
    let mut db = chats::owner_connection(&r.project)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(team) = &r.team {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM teams WHERE project=?1 AND team=?2)",
            params![r.project, team],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(error("team_not_found"));
        }
    } else {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1)",
            [&r.project],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(error("project_not_found"));
        }
    }
    let team = r.team.as_deref().unwrap_or_default();
    tx.execute_batch(SCHEMA)?;
    if r.archived {
        tx.execute(
            "INSERT OR IGNORE INTO workspace_archives VALUES (?1,?2)",
            params![r.project, team],
        )?;
    } else {
        tx.execute(
            "DELETE FROM workspace_archives WHERE project=?1 AND team=?2",
            params![r.project, team],
        )?;
    }
    tx.commit()?;
    Ok(json!({"ok":true,"state":if r.archived {"archived"} else {"restored"}}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MemberRemoval {
    project: String,
    team: String,
    participant: String,
}

pub(super) fn remove_member(r: MemberRemoval) -> Result<Value, Failure> {
    if ![&r.project, &r.team, &r.participant]
        .iter()
        .all(|id| valid_id(id))
    {
        return Ok(error("invalid_request"));
    }
    let mut db = chats::owner_connection(&r.project)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(err) = owner_team_error(&tx, &r.project, &r.team)? {
        return Ok(err);
    }
    let member: Option<(bool,bool)> = tx.query_row(
        "SELECT m.active,(m.participant=t.manager OR EXISTS(
           SELECT 1 FROM project_rule_authority a WHERE a.project=m.project AND a.manager=m.participant))
         FROM team_members m JOIN teams t ON t.project=m.project AND t.team=m.team
         WHERE m.project=?1 AND m.team=?2 AND m.participant=?3",
        params![r.project,r.team,r.participant],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    match member {
        None => return Ok(error("member_not_found")),
        Some((_, true)) => return Ok(error("manager_removal_not_supported")),
        Some((false, false)) => return Ok(json!({"ok":true,"state":"removed"})),
        Some((true, false)) => (),
    }
    let changed = tx.execute(
        "UPDATE teams SET roster_revision=roster_revision+1
         WHERE project=?1 AND team=?2 AND roster_revision<9223372036854775807",
        params![r.project, r.team],
    )?;
    if changed != 1 {
        return Ok(error("roster_revision_conflict"));
    }
    tx.execute(
        "UPDATE team_members SET active=0 WHERE project=?1 AND team=?2 AND participant=?3",
        params![r.project, r.team, r.participant],
    )?;
    tx.execute(
        "UPDATE participants SET revoked=1 WHERE project=?1 AND id=?2",
        params![r.project, r.participant],
    )?;
    tx.commit()?;
    Ok(json!({"ok":true,"state":"removed"}))
}
