//! Owner-only, read-only Activity history. Agent and exported snapshots stay bounded separately.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    project: String,
    team: Option<String>,
    text: String,
    member: Option<String>,
    group: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    scope: Scope,
    at: String,
    key: String,
}

fn decode_component(raw: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut source = raw.as_bytes().iter().copied();
    while let Some(byte) = source.next() {
        bytes.push(match byte {
            b'+' => b' ',
            b'%' => {
                let hi = (source.next()? as char).to_digit(16)?;
                let lo = (source.next()? as char).to_digit(16)?;
                (hi * 16 + lo) as u8
            }
            _ => byte,
        });
    }
    String::from_utf8(bytes).ok()
}

fn request(query: &str) -> Option<(Scope, usize, Option<String>)> {
    let mut fields = BTreeMap::new();
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        let (key, value) = pair.split_once('=')?;
        let key = decode_component(key)?;
        if !matches!(
            key.as_str(),
            "project" | "team" | "limit" | "cursor" | "text" | "member" | "group"
        ) || fields.insert(key, decode_component(value)?).is_some()
        {
            return None;
        }
    }
    let scope = Scope {
        project: fields.remove("project")?,
        team: fields.remove("team").filter(|s| !s.is_empty()),
        text: fields
            .remove("text")
            .unwrap_or_default()
            .trim()
            .to_lowercase(),
        member: fields.remove("member").filter(|s| !s.is_empty()),
        group: fields.remove("group").unwrap_or_else(|| "all".into()),
    };
    let limit = fields
        .remove("limit")
        .map_or(Some(50), |s| s.parse().ok())?;
    if !valid_id(&scope.project)
        || scope.team.as_deref().is_some_and(|s| !valid_id(s))
        || scope.member.as_deref().is_some_and(|s| !valid_id(s))
        || scope.text.len() > 1024
        || !matches!(scope.group.as_str(), "all" | "tasks" | "messages" | "team")
        || !(1..=100).contains(&limit)
    {
        return None;
    }
    Some((scope, limit, fields.remove("cursor")))
}

fn sign(cursor: &Cursor, secret: &str) -> Result<String, Failure> {
    let bytes = serde_json::to_vec(cursor)?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())?;
    mac.update(&bytes);
    Ok(format!(
        "{}.{}",
        hex::encode(&bytes),
        hex::encode(mac.finalize().into_bytes())
    ))
}

fn resume(encoded: &str, scope: &Scope, secret: &str) -> Option<Cursor> {
    if encoded.len() > 8192 {
        return None;
    }
    let (body, tag) = encoded.split_once('.')?;
    let body = hex::decode(body).ok()?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(&body);
    mac.verify_slice(&hex::decode(tag).ok()?).ok()?;
    let cursor: Cursor = serde_json::from_slice(&body).ok()?;
    (cursor.version == 1 && cursor.scope == *scope && !cursor.key.is_empty()).then_some(cursor)
}

/// Source SQL projects only metadata, never bodies, credentials, paths or artifact bytes.
/// Each source contributes at most page-size + 1 matching events, before the bounded merge.
fn sources(owner_actions: bool) -> Vec<(&'static str, String)> {
    let mut sources = vec![
        ("tasks", "SELECT e.team,json_object('kind','task_report','id',e.seq,'task_id',e.task_id,'actor',e.actor,'state',e.state,'revision',e.revision,'at',e.at,'source','authenticated_task_report') event,CAST(e.seq AS TEXT) identity FROM runtime_task_events e JOIN runtime_tasks t ON t.project=e.project AND t.team=e.team AND t.task_id=e.task_id WHERE e.project=?1".into()),
        ("team", "SELECT b.team,json_object('kind','chat_observation','id',b.binding_id,'actor',b.participant,'state',b.state,'at',b.observed_at,'source','owner_launcher_observation') event,b.binding_id identity FROM chat_bindings b JOIN team_members m ON m.project=b.project AND m.team=b.team AND m.participant=b.participant WHERE b.project=?1 AND m.active=1".into()),
        ("team", "SELECT b.team,json_object('kind','rules_adoption','id',b.binding_id,'actor',b.participant,'revision',a.revision,'state','adopted','at',a.acknowledged_at,'source','authenticated_bound_mcp') event,json_array(b.binding_id,a.revision,a.credential_generation) identity FROM chat_rules_adoptions a JOIN chat_bindings b ON b.binding_id=a.binding_id WHERE b.project=?1".into()),
        ("team", "SELECT b.team,json_object('kind','onboarding_observation','id',b.binding_id,'actor',b.participant,'state',o.state,'code',o.code,'at',o.observed_at,'source','owner_launcher_observation') event,b.binding_id identity FROM chat_onboarding_observations o JOIN chat_bindings b ON b.binding_id=o.binding_id WHERE b.project=?1".into()),
        ("tasks", "SELECT r.team,json_object('kind','assignment_question','id',r.request_id,'actor',json_extract(r.record,'$.manager_id'),'state','prompt_prepared','at',json_extract(r.record,'$.created_at'),'source','guarded_manager_mcp') event,r.request_id identity FROM first_assignment_requests r WHERE r.project=?1".into()),
        ("tasks", "SELECT r.team,json_object('kind','assignment_question','id',r.request_id,'actor',json_extract(r.record,'$.manager_id'),'state','question_observed','at',o.observed_at,'source','completed_manager_host_reply') event,r.request_id identity FROM first_assignment_requests r JOIN first_assignment_observations o ON o.project=r.project AND o.team=r.team AND o.request_id=r.request_id WHERE r.project=?1".into()),
    ];
    if owner_actions {
        sources.push(("tasks", format!("SELECT a.team,json_object('kind','owner_action','id',a.seq,'task_id',a.task_id,'actor','{OWNER_ID}','state',CASE WHEN a.field='created' THEN 'Created in '||coalesce(a.after,'unknown lane') WHEN a.field='blocker' THEN CASE WHEN a.after IS NULL THEN 'blocker cleared' ELSE 'blocker set' END ELSE a.field||': '||coalesce(a.before,'none')||' -> '||coalesce(a.after,'none') END,'revision',a.revision,'at',a.at,'source','owner_workspace') event,CAST(a.seq AS TEXT) identity FROM runtime_owner_actions a JOIN runtime_tasks t ON t.project=a.project AND t.team=a.team AND t.task_id=a.task_id WHERE a.project=?1")));
    }
    // One event per associated team. Historical memberships remain owner-visible, as in
    // workspace_messages. Owner notices use their explicit team grant reference instead.
    let message_from = format!(
        "FROM messages m LEFT JOIN message_envelopes e ON e.project=m.project AND e.message_id=m.message_id JOIN teams t ON t.project=m.project AND (CASE WHEN m.sender='{OWNER_ID}' THEN e.grant_ref=(SELECT grant_ref FROM team_grants WHERE team=t.team) ELSE EXISTS(SELECT 1 FROM team_members tm WHERE tm.project=m.project AND tm.team=t.team AND tm.participant IN(m.sender,m.recipient)) END) WHERE m.project=?1"
    );
    for (kind, actor, state, at, source) in [
        (
            "CASE WHEN e.kind='review' THEN 'review_message' ELSE 'message_stored' END",
            "m.sender",
            "stored",
            "e.created_at",
            format!(
                "CASE WHEN m.sender='{OWNER_ID}' THEN 'owner_workspace' ELSE 'mailbox_record' END"
            ),
        ),
        (
            "'message_receipt'",
            "m.recipient",
            "received",
            "m.receipt_at",
            "'explicit_mcp_receipt'".into(),
        ),
        (
            "'message_ack'",
            "m.recipient",
            "acknowledged",
            "m.ack_at",
            "'explicit_mcp_ack'".into(),
        ),
    ] {
        let condition = if state == "stored" {
            "".to_owned()
        } else {
            format!(" AND {at} IS NOT NULL")
        };
        sources.push(("messages", format!("SELECT t.team,json_object('kind',{kind},'id',m.message_id,'actor',{actor},'recipient',m.recipient,'state','{state}','at',{at},'source',{source}) event,m.message_id identity {message_from}{condition}")));
    }
    sources
}

fn labels(c: &Connection, project: &str) -> Result<BTreeMap<String, String>, Failure> {
    let mut labels = BTreeMap::new();
    let mut q = c.prepare("SELECT record FROM team_setup_records WHERE project=?1")?;
    for row in q.query_map([project], |r| r.get::<_, String>(0))? {
        let setup: Value = serde_json::from_str(&row?)?;
        if let Some(members) = setup["proposal"]["members"].as_array() {
            for member in members {
                if let Some(id) = member["participant_id"].as_str() {
                    labels.insert(
                        id.to_owned(),
                        format!(
                            "{} {}",
                            member["display_name"].as_str().unwrap_or(""),
                            member["role"].as_str().unwrap_or("")
                        ),
                    );
                }
            }
        }
    }
    let mut q = c.prepare("SELECT participant,display_name FROM chat_bindings WHERE project=?1")?;
    for row in q.query_map([project], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (id, name) = row?;
        labels.entry(id).or_default().push_str(&format!(" {name}"));
    }
    labels.insert(OWNER_ID.into(), "Owner".into());
    let mut q = c.prepare(
        "SELECT task_id,json_extract(record,'$.title') FROM runtime_tasks WHERE project=?1",
    )?;
    for row in q.query_map([project], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (id, title) = row?;
        labels.insert(id, title);
    }
    Ok(labels)
}

pub(super) fn page(query: &str, secret: &str) -> Result<Value, Failure> {
    let Some((scope, limit, encoded)) = request(query) else {
        return Ok(error("invalid_request"));
    };
    let cursor = match encoded {
        Some(encoded) => match resume(&encoded, &scope, secret) {
            Some(cursor) => Some(cursor),
            None => return Ok(error("invalid_cursor")),
        },
        None => None,
    };
    let mut connection = match chats::owner_connection(&scope.project) {
        Ok(c) => c,
        Err(_) => return Ok(error("project_unavailable")),
    };
    // One read transaction gives each page a consistent view and never creates schema.
    let c = connection.transaction()?;
    let project_exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1)",
        [&scope.project],
        |r| r.get(0),
    )?;
    if !project_exists {
        return Ok(error("project_not_found"));
    }
    if let Some(team) = &scope.team {
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM teams WHERE project=?1 AND team=?2)",
            params![scope.project, team],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(error("team_not_found"));
        }
    }
    if let Some(member) = &scope.member {
        let exists: bool = member == OWNER_ID || c.query_row("SELECT EXISTS(SELECT 1 FROM team_members WHERE project=?1 AND participant=?2 AND (?3 IS NULL OR team=?3))", params![scope.project, member, scope.team], |r| r.get(0))?;
        if !exists {
            return Ok(error("member_not_found"));
        }
    }
    let labels = if scope.text.is_empty() {
        BTreeMap::new()
    } else {
        labels(&c, &scope.project)?
    };
    let owner_actions = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='runtime_owner_actions')",
        [],
        |r| r.get(0),
    )?;
    let mut team_grants = BTreeMap::new();
    let mut q = c.prepare("SELECT team FROM teams WHERE project=?1")?;
    for team in q.query_map([&scope.project], |r| r.get::<_, String>(0))? {
        let team = team?;
        team_grants.insert(team.clone(), ids::stable(team.as_bytes()));
    }
    let team_grants = serde_json::to_string(&team_grants)?;
    let mut candidates = Vec::new();
    for (group, source) in sources(owner_actions) {
        if scope.group != "all" && scope.group != group {
            continue;
        }
        let sql = format!(
            "WITH team_grants(team,grant_ref) AS (SELECT key,value FROM json_each(?7)), source AS ({source}), keyed AS (SELECT s.event,s.team,coalesce(json_extract(s.event,'$.at'),'') at,json_array(json_extract(s.event,'$.kind'),s.team,s.identity,json_extract(s.event,'$.state')) key FROM source s) SELECT k.event,k.at,k.key,t.name FROM keyed k JOIN teams t ON t.project=?1 AND t.team=k.team WHERE (?2 IS NULL OR k.team=?2) AND (?3 IS NULL OR json_extract(k.event,'$.actor')=?3 OR json_extract(k.event,'$.recipient')=?3) AND (?4 IS NULL OR k.at<?4 OR (k.at=?4 AND k.key<?5)) ORDER BY k.at DESC,k.key DESC LIMIT ?6"
        );
        let mut q = c.prepare(&sql)?;
        let rows = q.query_map(
            params![
                scope.project,
                scope.team,
                scope.member,
                cursor.as_ref().map(|v| &v.at),
                cursor.as_ref().map(|v| &v.key),
                if scope.text.is_empty() {
                    (limit + 1) as i64
                } else {
                    -1
                },
                team_grants
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?;
        let mut matching = 0;
        for row in rows {
            let (raw, at, key, team_name) = row?;
            let mut event: Value = serde_json::from_str(&raw)?;
            let key_parts: Value = serde_json::from_str(&key)?;
            event["team_id"] = key_parts[1].clone();
            event["team"] = json!(team_name);
            if event["kind"] == "chat_observation"
                && chats::is_desktop_registered(&c, event["id"].as_str().unwrap_or(""))?
            {
                event["source"] = json!("owner_desktop_registration");
            }
            if matches!(event["kind"].as_str(), Some("task_report" | "owner_action")) {
                let prefix = if event["kind"] == "task_report" {
                    "task-event"
                } else {
                    "owner-action"
                };
                event["id"] = json!(ids::stable(
                    format!("{prefix}:{}:{}", scope.project, event["id"]).as_bytes()
                ));
            }
            event["event_key"] = json!(ids::stable(key.as_bytes()));
            if !scope.text.is_empty() {
                let mut search = event.to_string();
                // Match the Activity labels in apps/dashboard/src/data/model.ts as well as raw IDs.
                // Most kinds use pretty(kind); these two have distinct displayed labels.
                let kind = match event["kind"].as_str().unwrap_or("") {
                    "review_message" => "Review message stored",
                    "message_ack" => "Message acknowledgment",
                    kind => kind,
                };
                for display in [
                    kind,
                    event["state"].as_str().unwrap_or(""),
                    event["source"].as_str().unwrap_or(""),
                ] {
                    search.push(' ');
                    search.push_str(&display.replace('_', " "));
                }
                for field in ["actor", "recipient", "task_id"] {
                    if let Some(label) = event[field].as_str().and_then(|id| labels.get(id)) {
                        search.push(' ');
                        search.push_str(label);
                    }
                }
                if !search.to_lowercase().contains(&scope.text) {
                    continue;
                }
            }
            candidates.push((at, key, event));
            matching += 1;
            if matching > limit {
                break;
            }
        }
    }
    candidates.sort_by(|a, b| (&b.0, &b.1).cmp(&(&a.0, &a.1)));
    let has_more = candidates.len() > limit;
    candidates.truncate(limit);
    let next_cursor = if has_more {
        let last = candidates.last().ok_or("missing page boundary")?;
        Some(sign(
            &Cursor {
                version: 1,
                scope,
                at: last.0.clone(),
                key: last.1.clone(),
            },
            secret,
        )?)
    } else {
        None
    };
    Ok(
        json!({"ok":true,"events":candidates.into_iter().map(|(_,_,event)| event).collect::<Vec<_>>(),"next_cursor":next_cursor,"has_more":has_more}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: &str = "4e8d2e8d-564e-4190-9062-38b1397b8497";

    #[test]
    fn query_decodes_unicode_and_rejects_ambiguous_or_malformed_parameters() {
        let (scope, limit, _) =
            request(&format!("project={PROJECT}&text=Caf%C3%A9+Ready&limit=100")).unwrap();
        assert_eq!(scope.text, "café ready");
        assert_eq!(limit, 100);
        for tail in [
            "&project=duplicate",
            "&limit=101",
            "&limit=0",
            "&text=%FF",
            "&text=%2",
            "&surprise=yes",
            "&member=bad",
        ] {
            assert!(
                request(&format!("project={PROJECT}{tail}")).is_none(),
                "{tail}"
            );
        }
    }

    #[test]
    fn cursor_requires_the_same_session_and_filter_scope() {
        let (scope, _, _) = request(&format!("project={PROJECT}&group=tasks")).unwrap();
        let cursor = Cursor {
            version: 1,
            scope,
            at: "2026-01-01T00:00:00.000Z".into(),
            key: "unique-key".into(),
        };
        let encoded = sign(&cursor, "session-one").unwrap();
        assert_eq!(
            resume(&encoded, &cursor.scope, "session-one").unwrap().key,
            "unique-key"
        );
        assert!(resume(&encoded, &cursor.scope, "session-two").is_none());
        let (other_scope, _, _) = request(&format!("project={PROJECT}&group=messages")).unwrap();
        assert!(resume(&encoded, &other_scope, "session-one").is_none());
        assert!(resume(&(encoded + "0"), &cursor.scope, "session-one").is_none());
    }
}
