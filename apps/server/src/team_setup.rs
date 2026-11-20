//! Owner-confirmed setup for a fresh private mailbox. Does not create host sessions.
use super::*;
use std::{
    collections::HashSet,
    io::{self, BufRead, Write},
    path::Path,
};

pub(super) const PRESETS: &str = include_str!("../resources/defaults/presets/team-presets.json");
pub(super) const RECOMMENDED: &str =
    include_str!("../resources/defaults/presets/recommended-rules.md");
type Failure = Box<dyn std::error::Error>;

#[derive(Deserialize)]
struct Catalog {
    presets: Vec<Preset>,
}
#[derive(Deserialize)]
struct Preset {
    id: String,
    members: Vec<Recommendation>,
}
#[derive(Deserialize)]
struct Recommendation {
    role: String,
    provider: String,
    display_name: String,
}

pub(super) fn create_schema(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE team_setup_records(project TEXT NOT NULL,team TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(project,team));")
}
fn raw_line(
    input: &mut impl BufRead,
    output: &mut impl Write,
    prompt: &str,
) -> Result<String, Failure> {
    writeln!(output, "{prompt}")?;
    output.flush()?;
    let mut line = String::new();
    let count = input.take(16_385).read_line(&mut line)?;
    if count == 0 {
        return Err("setup input ended before confirmation; nothing approved".into());
    }
    if count > 16_384 {
        return Err("setup input line too large".into());
    }
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    Ok(line)
}
fn answer(
    input: &mut impl BufRead,
    output: &mut impl Write,
    prompt: &str,
    default: &str,
) -> Result<String, Failure> {
    let line = raw_line(input, output, &format!("{prompt} [{default}]:"))?;
    Ok(if line.trim().is_empty() {
        default.to_owned()
    } else {
        line.trim().to_owned()
    })
}
fn provider(s: &str) -> bool {
    matches!(s, "codex" | "claude")
}
pub(super) fn display_valid(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 256 && !s.chars().any(unsafe_display_char)
}
pub(super) fn role_valid(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 128 && !s.chars().any(unsafe_display_char)
}
fn unsafe_display_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00ad}' | '\u{061c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

pub(super) fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[derive(Debug)]
pub(super) struct NameConflict(pub(super) &'static str);

impl std::fmt::Display for NameConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} already exists in this project", self.0)
    }
}

impl std::error::Error for NameConflict {}
fn file_content(path: &str) -> Result<String, Failure> {
    let mut text = String::new();
    std::fs::File::open(Path::new(path))?
        .take(16_385)
        .read_to_string(&mut text)?;
    if text.len() > 16_384 {
        return Err("rules file too large".into());
    }
    Ok(text)
}
fn safe_terminal(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if unsafe_display_char(c) && c != '\n' && c != '\t' {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}
fn member(id: &str, role: &str, host: &str, name: &str, kind: &str) -> Value {
    json!({"participant_id":id,"role":role,"provider":host,"display_name":name,"required":true,"requested_session_kind":kind,"binding_generation":1})
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct JoinedSetup {
    pub(super) manager_provider: String,
    /// User-facing project name, separate from the internal project ID.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub(super) project_name: Option<String>,
    /// User-facing team name, separate from the internal team ID. Unicode, spaces and emoji are allowed.
    pub(super) team_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset_id: Option<String>,
    /// Approved free-text manager name. Keep this title identical in the roster and host chat.
    pub(super) manager_name: String,
    members: Vec<JoinedMember>,
    pub(super) rules: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct JoinedMember {
    /// User-selected role label, up to 128 characters. Preset roles are suggestions, not an enum.
    role: String,
    provider: String,
    /// Approved free-text member name. Use this exact display name as its host chat title.
    display_name: String,
}

impl JoinedSetup {
    pub(super) fn member_count(&self) -> usize {
        self.members.len()
    }

    pub(super) fn validate(&self, participants: &[String]) -> Result<(), Failure> {
        if self
            .project_name
            .as_deref()
            .is_some_and(|name| !display_valid(name))
        {
            return Err("setup.project_name must be nonempty, at most 256 characters, and contain no control or directional formatting characters".into());
        }
        if !display_valid(&self.team_name) {
            return Err("setup.team_name must be nonempty, at most 256 characters, and contain no control or directional formatting characters".into());
        }
        if !provider(&self.manager_provider) {
            return Err("setup.manager_provider must be codex or claude".into());
        }
        if self
            .preset_id
            .as_deref()
            .is_some_and(|id| !matches!(id, "small" | "medium" | "large" | "custom"))
        {
            return Err("setup.preset_id must be small, medium, large or custom".into());
        }
        if !display_valid(&self.manager_name) {
            return Err("setup.manager_name must be nonempty, at most 256 characters, and contain no control or directional formatting characters".into());
        }
        if participants.len() != self.members.len() {
            return Err("setup roster does not match its generated participant IDs".into());
        }
        if self.rules.trim().is_empty() {
            return Err("setup.rules cannot be empty".into());
        }
        if self.rules.len() > 16_384 {
            return Err("setup.rules must be at most 16384 UTF-8 bytes".into());
        }
        for (index, member) in self.members.iter().enumerate() {
            if !provider(&member.provider) {
                return Err(
                    format!("setup.members[{index}].provider must be codex or claude").into(),
                );
            }
            if !display_valid(&member.display_name) {
                return Err(format!("setup.members[{index}].display_name must be nonempty, at most 256 characters, and contain no control or directional formatting characters").into());
            }
            if !role_valid(&member.role) {
                return Err(format!("setup.members[{index}].role must be nonempty, at most 128 characters, and contain no control or directional formatting characters").into());
            }
        }
        Ok(())
    }

    pub(super) fn roster_names(&self) -> Result<HashSet<String>, Failure> {
        let mut names = HashSet::new();
        for name in std::iter::once(&self.manager_name)
            .chain(self.members.iter().map(|member| &member.display_name))
        {
            if !names.insert(name_key(name)) {
                return Err(NameConflict("member_name").into());
            }
        }
        Ok(names)
    }

    pub(super) fn check_names(
        &self,
        c: &Connection,
        project: &str,
        team: &str,
    ) -> Result<(), Failure> {
        let team_key = name_key(&self.team_name);
        let names = self.roster_names()?;
        // The caller holds an IMMEDIATE transaction, so concurrent joins cannot both pass.
        let mut query = c.prepare(
            "SELECT t.team, s.record FROM teams t
            LEFT JOIN team_setup_records s ON s.project=t.project AND s.team=t.team
            WHERE t.project=?1 AND t.team<>?2",
        )?;
        let rows = query.query_map(params![project, team], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (_id, record) = row?;
            let record: Value = serde_json::from_str(&record.ok_or("missing team setup record")?)?;
            let proposal = &record["proposal"];
            if name_key(
                proposal["team_name"]
                    .as_str()
                    .ok_or("missing saved team name")?,
            ) == team_key
            {
                return Err(NameConflict("team_name").into());
            }
            let members = proposal["members"]
                .as_array()
                .ok_or("missing saved roster")?;
            for member in members {
                let name = member["display_name"]
                    .as_str()
                    .ok_or("invalid saved member name")?;
                if names.contains(&name_key(name)) {
                    return Err(NameConflict("member_name").into());
                }
            }
        }
        Ok(())
    }

    pub(super) fn record(
        self,
        tx: &Transaction<'_>,
        project: &str,
        team: &str,
        manager: &str,
        participants: &[String],
    ) -> Result<(), Failure> {
        self.check_names(tx, project, team)?;
        let mut members = vec![member(
            manager,
            "manager",
            &self.manager_provider,
            &self.manager_name,
            "manager_chat",
        )];
        for (id, choice) in participants.iter().zip(self.members) {
            members.push(member(
                id,
                &choice.role,
                &choice.provider,
                &choice.display_name,
                "new_independent_chat",
            ));
        }
        let decision = chats::random_id()?;
        let rules_hash = hex::encode(Sha256::digest(self.rules.as_bytes()));
        let all_ids: Vec<&str> = std::iter::once(manager)
            .chain(participants.iter().map(String::as_str))
            .collect();
        let founding_manager = rules::project_authority(tx, project)?
            .is_some_and(|(owner_team, owner)| owner_team == team && owner == manager);
        let publishers: Vec<&str> = if founding_manager {
            vec![manager]
        } else {
            Vec::new()
        };
        let proposal = json!({"project_id":project,"project_name":self.project_name.as_deref().ok_or("missing project display name")?,"team_id":team,"team_name":self.team_name,"preset_id":self.preset_id.as_deref().unwrap_or("custom"),
            "manager_participant_id":manager,"members":members,"owner_decision_ref":decision,
            "rules_content_sha256":rules_hash,"rules_permissions":{"read":all_ids,"ack":all_ids,"publish":publishers,"readiness":[manager]},
            "communications":{"data_class":"project","destination":"pilot-mailbox","peers":"selected_team_only",
                "operations":["send","read","receipt","ack","artifact_write","artifact_read"]}});
        let expires: i64 = tx.query_row("SELECT unixepoch()+86400", [], |r| r.get(0))?;
        let inherited = rules::current_project_rules(tx, project, team)?;
        let published = if let Some(rules) = inherited {
            if rules["content"].as_str() != Some(self.rules.as_str()) {
                return Err(
                    "project rules changed during approval; review the current project rules"
                        .into(),
                );
            }
            json!({"ok":true,"rules":rules})
        } else {
            rules::approve(
                tx,
                project,
                team,
                serde_json::from_value(json!({
                    "approval_id":decision,"publisher":manager,"expected_revision":null,"content":self.rules,
                    "owner_decision_ref":decision,"expires_at":expires
                }))?,
            )?;
            rules::publish_approved(
                tx,
                serde_json::from_value(json!({
                    "project":project,"team":team,"request_id":decision,"approval_id":decision,
                    "expected_revision":null,"content":self.rules
                }))?,
                manager,
            )?
        };
        if published["ok"] != true {
            return Err("initial rules publication failed".into());
        }
        let proposal_hash = hex::encode(Sha256::digest(serde_json::to_vec(&proposal)?));
        let record = json!({"contract_version":"0.9","state":"rules_published","proposal":proposal,
            "proposal_sha256":proposal_hash,"rules":{"revision":published["rules"]["revision"],
                "content_sha256":rules_hash,"approval_ref":decision},"confirmed_at":published["rules"]["created_at"],
            "sessions_created":false,"team_ready":false,"next_action":"create_independent_chats"});
        tx.execute(
            "INSERT INTO team_setup_records VALUES(?1,?2,?3)",
            params![project, team, record.to_string()],
        )?;
        Ok(())
    }
}

fn setup(
    project_name: &str,
    preset_arg: Option<&str>,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Value, Failure> {
    if !display_valid(project_name) {
        return Err("invalid project display name".into());
    }
    let project_id = chats::random_id()?;
    let project = project_id.as_str();
    let catalog: Catalog = serde_json::from_str(PRESETS)?;
    writeln!(
        output,
        "Rallysmith guided setup: fresh project mailbox. No chats will be created."
    )?;
    for p in serde_json::from_str::<Value>(PRESETS)?["presets"]
        .as_array()
        .ok_or("invalid preset catalog")?
    {
        writeln!(
            output,
            "{}: {}",
            p["id"].as_str().unwrap_or(""),
            p["description"].as_str().unwrap_or("")
        )?;
    }
    let chosen = if let Some(p) = preset_arg {
        p.to_owned()
    } else {
        answer(input, output, "Manager preset", "software-team")?
    };
    let preset = catalog
        .presets
        .iter()
        .find(|p| p.id == chosen)
        .ok_or("unknown manager preset")?;
    let team_name = answer(input, output, "Team display name", project_name)?;
    if !display_valid(&team_name) {
        return Err("invalid team display name".into());
    }
    let team = chats::random_id()?;
    let manager = chats::random_id()?;
    let manager_host = answer(input, output, "Manager provider", "codex")?;
    let manager_name = answer(input, output, "Manager display name", "Team Manager")?;
    if !provider(&manager_host) || !display_valid(&manager_name) {
        return Err("invalid manager selection".into());
    }
    let suggested = preset
        .members
        .iter()
        .map(|m| m.role.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let selected = answer(
        input,
        output,
        "Member role labels (free text; comma separated or JSON array for labels containing commas; repeats allowed; up to 128 characters each)",
        &suggested,
    )?;
    let roles: Vec<String> = if selected.starts_with('[') {
        serde_json::from_str(&selected)
            .map_err(|_| "role labels JSON must be an array of strings")?
    } else {
        selected
            .split(',')
            .map(|role| role.trim().to_owned())
            .collect()
    };
    if roles.is_empty() || roles.iter().any(|r| !role_valid(r)) {
        return Err("select nonempty role labels of at most 128 characters without control or directional formatting characters".into());
    }
    let mut members = vec![member(
        &manager,
        "manager",
        &manager_host,
        &manager_name,
        "manager_chat",
    )];
    for (i, role) in roles.iter().enumerate() {
        let repeated = roles[..i].iter().filter(|r| *r == role).count();
        let rec = preset.members.iter().find(|m| m.role == *role);
        let id = chats::random_id()?;
        let default_name = rec.map(|m| m.display_name.as_str()).unwrap_or(role);
        let default_name = if repeated == 0 {
            default_name.to_owned()
        } else {
            format!("{default_name} {}", repeated + 1)
        };
        let host = answer(
            input,
            output,
            &format!("Member {} ({role}) provider", i + 1),
            rec.map(|m| m.provider.as_str()).unwrap_or("codex"),
        )?;
        let name = answer(
            input,
            output,
            &format!("Member {} ({role}) display name", i + 1),
            &default_name,
        )?;
        if !provider(&host) || !display_valid(&name) {
            return Err("invalid provider or display name".into());
        }
        members.push(member(&id, role, &host, &name, "new_independent_chat"));
    }
    let mut display_names = HashSet::new();
    for member in &members {
        if !display_names.insert(name_key(
            member["display_name"]
                .as_str()
                .ok_or("invalid display name")?,
        )) {
            return Err(NameConflict("member_name").into());
        }
    }
    writeln!(
        output,
        "Recommended rules (higher-priority host/repository requirements still apply):\n{RECOMMENDED}"
    )?;
    let mode = answer(
        input,
        output,
        "Rules: accept, edit (.end finishes), or file",
        "accept",
    )?;
    let mut content = match mode.as_str() {
        "accept" => RECOMMENDED.to_owned(),
        "file" => file_content(&raw_line(input, output, "Explicit rules file path:")?)?,
        "edit" => {
            let mut text = String::new();
            loop {
                let line = raw_line(input, output, "Rule line (.end to finish):")?;
                if line == ".end" {
                    break;
                }
                if text.len() + line.len() + 1 > 16_384 {
                    return Err("rules too large".into());
                }
                text.push_str(&line);
                text.push('\n');
            }
            text
        }
        _ => return Err("unknown rules selection".into()),
    };
    let requirements = raw_line(
        input,
        output,
        "Project requirements (blank for none, text, or @explicit-file):",
    )?;
    let requirements = if let Some(path) = requirements.strip_prefix('@') {
        file_content(path)?
    } else {
        requirements
    };
    if !requirements.trim().is_empty() {
        content.push_str("\n\nProject requirements:\n");
        content.push_str(&requirements);
    }
    if content.trim().is_empty() || content.len() > 16_384 {
        return Err("approved rules must be nonblank and at most 16 KiB UTF-8".into());
    }
    let rules_hash = hex::encode(Sha256::digest(content.as_bytes()));
    let decision = chats::random_id()?;
    let all_ids: Vec<&str> = members
        .iter()
        .map(|m| m["participant_id"].as_str().unwrap())
        .collect();
    let rules_permissions =
        json!({"read":all_ids,"ack":all_ids,"publish":[manager],"readiness":[manager]});
    let proposal = json!({"project_id":project,"project_name":project_name,"team_id":team,"team_name":team_name,"preset_id":chosen,"manager_participant_id":manager,"members":members,"rules_permissions":rules_permissions,
        "rules_content_sha256":rules_hash,"owner_decision_ref":decision,
        "communications":{"data_class":"project","destination":"pilot-mailbox","peers":"selected_team_only","operations":["send","read","receipt","ack","artifact_write","artifact_read"]}});
    let proposal_hash = hex::encode(Sha256::digest(serde_json::to_vec(&proposal)?));
    let roster = if crate::terminal_output::human() {
        crate::terminal_output::details(&proposal, 0)
    } else {
        safe_terminal(&serde_json::to_string_pretty(&proposal)?)
    };
    writeln!(
        output,
        "Exact selected roster and scoped permissions:\n{roster}"
    )?;
    writeln!(
        output,
        "Exact final rules:\n{}\nProposal SHA-256: {proposal_hash}",
        safe_terminal(&content)
    )?;
    let confirm = raw_line(
        input,
        output,
        "Type CREATE to approve this exact new roster, project communications and rules; anything else cancels:",
    )?;
    if confirm != "CREATE" {
        return Ok(json!({"ok":true,"state":"cancelled"}));
    }
    let participants: Vec<String> = members
        .iter()
        .map(|m| m["participant_id"].as_str().unwrap().to_owned())
        .collect();
    let mut message_grants = Vec::new();
    for a in &participants {
        for b in &participants {
            if a != b {
                for action in [
                    "send",
                    "read",
                    "receipt",
                    "ack",
                    "artifact_write",
                    "artifact_read",
                ] {
                    message_grants.push(Grant {
                        principal: a.clone(),
                        peer: b.clone(),
                        action: action.into(),
                    });
                }
            }
        }
    }
    let mailboxes = local_account::mailboxes_dir()?;
    private_storage::create(mailboxes.parent().ok_or("invalid mailbox root")?)?;
    private_storage::create(&mailboxes)?;
    let _roster = projects::roster_lock(&mailboxes)?;
    let roster: Vec<&str> = participants.iter().map(String::as_str).collect();
    projects::check_roster(&mailboxes, project, &team, &roster)?;
    let db = local_account::initialize_config(local_account::LocalSetup {
        project: project.into(),
        participants,
        grants: message_grants,
        receipt: None,
    })?;
    #[cfg(debug_assertions)]
    debug_checkpoint("team-setup-after-initialize");
    // A failure after initialization retains its private partial state. Never auto-delete or replay.
    let result = (|| -> Result<Value, Failure> {
        let mut c = connect(&db)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut grants = Vec::new();
        for (action, principals) in proposal["rules_permissions"]
            .as_object()
            .ok_or("invalid rules permissions")?
        {
            for who in principals.as_array().ok_or("invalid rules principals")? {
                grants.push(json!({"participant":who,"action":action}));
            }
        }
        rules::configure(
            &tx,
            project,
            &team,
            Some(&team_name),
            serde_json::from_value(
                json!({"manager":manager,"expected_roster_revision":null,"members":members.iter().map(|m|json!({"participant":m["participant_id"],"required":true,"binding_generation":1})).collect::<Vec<_>>(),"grants":grants}),
            )?,
        )?;
        let expires: i64 = tx.query_row("SELECT unixepoch()+86400", [], |r| r.get(0))?;
        rules::approve(
            &tx,
            project,
            &team,
            serde_json::from_value(
                json!({"approval_id":decision,"publisher":manager,"expected_revision":null,"content":content,"owner_decision_ref":decision,"expires_at":expires}),
            )?,
        )?;
        tx.commit()?;
        let p = local_account::pilot(project, &manager)?;
        let publication = rules::publish(
            p,
            serde_json::from_value(
                json!({"project":project,"team":team,"request_id":decision,"approval_id":decision,"expected_revision":null,"content":content}),
            )?,
        )?;
        if publication["ok"] != true {
            return Err("authenticated rules publication failed".into());
        }
        let timestamp: String =
            c.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
                r.get(0)
            })?;
        let record = json!({"contract_version":"0.3","state":"rules_published","proposal":proposal,"proposal_sha256":proposal_hash,"rules":{"revision":publication["rules"]["revision"],"content_sha256":rules_hash,"approval_ref":decision},"confirmed_at":timestamp,"sessions_created":false,"team_ready":false,"next_action":"create_independent_chats"});
        c.execute(
            "INSERT INTO team_setup_records VALUES(?1,?2,?3)",
            params![project, team, record.to_string()],
        )?;
        Ok(json!({"ok":true,"setup":record}))
    })();
    result
        .map_err(|_| "setup incomplete; private mailbox retained; inspect before any retry".into())
}
pub(super) fn command(args: &[String]) -> Result<bool, Failure> {
    match args.get(1).map(String::as_str) {
        Some("team-presets") if args.len() == 2 => {
            let catalog: Value = serde_json::from_str(PRESETS)?;
            if crate::terminal_output::human() {
                let mut details = String::new();
                for preset in catalog["presets"]
                    .as_array()
                    .ok_or("invalid preset catalog")?
                {
                    use std::fmt::Write as _;
                    let id = preset["id"].as_str().unwrap_or_default();
                    let title = preset["title"].as_str().unwrap_or_default();
                    let description = preset["description"].as_str().unwrap_or_default();
                    let _ = writeln!(details, "  {id}  {title}\n    {description}\n");
                }
                crate::terminal_output::message(
                    "Team presets",
                    &details,
                    Some("Start guided setup with rallysmith start-team-local PROJECT PRESET."),
                )?;
            } else {
                crate::terminal_output::report(
                    "Team presets",
                    json!({"ok":true,"presets":catalog["presets"]}),
                )?;
            }
        }
        Some("start-team-local") if (3..=4).contains(&args.len()) => {
            let value = setup(
                &args[2],
                args.get(3).map(String::as_str),
                &mut io::stdin().lock(),
                &mut crate::terminal_output::prompt_output(),
            )?;
            crate::terminal_output::report("Guided team setup", value)?;
        }
        Some("get-team-setup-local") if args.len() == 4 => {
            if !valid_id(&args[3]) {
                return Err("invalid team identifier".into());
            }
            let db = local_account::database_path()?;
            local_account::validate_storage(&db)?;
            local_account::validate_project_storage(&local_account::project_dir(&args[2])?)?;
            let c = connect(&db)?;
            let text: Option<String> = c
                .query_row(
                    "SELECT record FROM team_setup_records WHERE project=?1 AND team=?2",
                    params![args[2], args[3]],
                    |r| r.get(0),
                )
                .optional()?;
            crate::terminal_output::report(
                "Saved team setup",
                json!({"ok":true,"setup":serde_json::from_str::<Value>(&text.ok_or("no completed setup record")?)?}),
            )?;
        }
        Some("team-presets" | "start-team-local" | "get-team-setup-local") => {
            return Err("invalid guided setup arguments".into());
        }
        _ => return Ok(false),
    }
    Ok(true)
}
