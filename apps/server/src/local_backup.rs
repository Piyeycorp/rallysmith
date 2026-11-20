use super::*;

type Outcome = Result<(), Box<dyn std::error::Error>>;

fn archive(project: &str, name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !local_id(project) || !local_name(name) {
        return Err("invalid backup identifier".into());
    }
    Ok(root()?.join("backups").join(project).join(name))
}

fn scoped_snapshot(
    source: &Connection,
    schema: &[(String, String, String)],
    destination: &Path,
    project: &str,
) -> Outcome {
    let file = platform::private_options()
        .write(true)
        .create_new(true)
        .open(destination)?;
    private_storage::check(destination)?;
    let mut db = Connection::open(destination)?;
    db.execute_batch(
        "PRAGMA temp_store=MEMORY; PRAGMA journal_mode=DELETE; PRAGMA foreign_keys=OFF;",
    )?;
    let tx = db.transaction()?;
    for (_, table, sql) in schema.iter().filter(|(kind, _, _)| kind == "table") {
        tx.execute(sql, [])?;
        if table == "reviews" {
            continue;
        }
        let predicate = scope_predicate(table).ok_or("backup table was not scoped")?;
        let mut select = source.prepare(&format!("SELECT * FROM {table} WHERE {predicate}"))?;
        let layout = tx.prepare(&format!("SELECT * FROM {table} LIMIT 0"))?;
        if select.column_names() != layout.column_names() {
            return Err(format!("backup cannot copy unknown columns in {table}").into());
        }
        let width = select.column_count();
        let placeholders = vec!["?"; width].join(",");
        let mut insert = tx.prepare(&format!("INSERT INTO {table} VALUES ({placeholders})"))?;
        let mut rows = select.query([project])?;
        while let Some(row) = rows.next()? {
            for column in 0..width {
                insert.raw_bind_parameter(
                    column + 1,
                    rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(column)?),
                )?;
            }
            insert.raw_execute()?;
        }
    }
    // Create indexes and triggers after loading the selected rows so copying
    // participants and grants cannot replay policy-revision side effects.
    for (_, _, sql) in schema.iter().filter(|(kind, _, _)| kind != "table") {
        tx.execute(sql, [])?;
    }
    tx.execute_batch(runtime::admin::SCHEMA)?;
    tx.pragma_update(None, "user_version", MAILBOX_SCHEMA_VERSION)?;
    tx.commit()?;
    if db.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))? != "ok" {
        return Err("mailbox integrity check failed".into());
    }
    db.close().map_err(|(_, error)| error)?;
    file.sync_all()?;
    Ok(())
}

fn stage(parent: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path = parent.join(format!(".staging-{}", random_token()?));
    private_storage::create_new(&path)?;
    Ok(path)
}

pub(super) fn save(project: &str, name: &str) -> Outcome {
    let final_dir = archive(project, name)?;
    let source = database_path()?;
    validate_storage(&source)?;
    validate_project_storage(&project_dir(project)?)?;
    let mut connection =
        Connection::open_with_flags(&source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(3))?;
    connection.pragma_update(None, "temp_store", "MEMORY")?;
    let source_tx = connection.transaction()?;
    mailbox_schema_version(&source_tx).map_err(|_| "unsupported mailbox schema version")?;
    let schema = scoped_schema(&source_tx, project)?;
    for dir in final_dir
        .ancestors()
        .skip(1)
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        private_storage::create(dir)?;
    }
    let staged = stage(final_dir.parent().unwrap())?;
    let published = (|| -> Outcome {
        scoped_snapshot(&source_tx, &schema, &staged.join("mail.sqlite"), project)?;
        source_tx.commit()?;
        #[cfg(debug_assertions)]
        debug_checkpoint("local-backup-before-publish");
        fs::rename(&staged, &final_dir)?;
        Ok(())
    })();
    if let Err(error) = published {
        if let Err(cleanup) = fs::remove_dir_all(&staged) {
            return Err(
                format!("{error}; could not remove private backup staging: {cleanup}").into(),
            );
        }
        return Err(error);
    }
    #[cfg(debug_assertions)]
    debug_checkpoint("local-backup-after-publish");
    if crate::terminal_output::human() {
        let location = crate::terminal_output::literal(&final_dir.to_string_lossy());
        crate::terminal_output::message(
            "✓ Project backup saved",
            &format!("  Location  {location}"),
            None,
        )?;
    } else {
        crate::terminal_output::report("Project backup", json!({"ok":true,"state":"backed_up"}))?;
    }
    Ok(())
}

// Tables with an explicit project key can be copied independently.
const PROJECT_TABLES: &[&str] = &[
    "participants",
    "credential_history",
    "local_mailbox_setup",
    "credential_rotations",
    "grants",
    "messages",
    "message_context",
    "message_envelopes",
    "artifacts",
    "message_artifacts",
    "policy_revisions",
    "page_cursors",
    "teams",
    "project_rule_authority",
    "team_members",
    "team_grants",
    "team_rules_approvals",
    "team_rules_heads",
    "team_rules_versions",
    "team_rules_fetches",
    "team_rules_adoptions",
    "team_rules_ack_replays",
    "team_setup_records",
    "chat_bindings",
    "first_assignment_requests",
    "first_assignment_observations",
    "runtime_grants",
    "runtime_grant_approvals",
    "runtime_tasks",
    "runtime_task_requests",
    "send_outbox",
    "desktop_fresh_requests",
    "manager_invitation_requests",
    "project_memberships",
    "wake_attempts",
    "project_restores",
    "workspace_archives",
];
const BINDING_TABLES: &[&str] = &[
    "desktop_chat_bindings",
    "desktop_chat_creators",
    "chat_rules_adoptions",
    "chat_onboarding_observations",
];

// Issuer IDs alone are project-local. Use the issuance record when present,
// and allow an unlinked legacy invitation only for a uniquely scoped issuer.
const INVITATION_SCOPE: &str = "verifier IN (
    SELECT code.verifier FROM manager_invitation_codes AS code
    WHERE NOT EXISTS (
        SELECT 1 FROM manager_invitation_requests AS other
        WHERE other.verifier=code.verifier AND other.project<>?1
    ) AND (
        EXISTS (
            SELECT 1 FROM manager_invitation_requests AS linked
            WHERE linked.verifier=code.verifier AND linked.project=?1 AND linked.manager=code.issuer
        ) OR (
            NOT EXISTS (SELECT 1 FROM manager_invitation_requests WHERE verifier=code.verifier)
            AND EXISTS (SELECT 1 FROM participants WHERE id=code.issuer AND project=?1)
            AND NOT EXISTS (SELECT 1 FROM participants WHERE id=code.issuer AND project<>?1)
        )
    )
)";

fn scope_predicate(table: &str) -> Option<&'static str> {
    match table {
        "manager_invitation_codes" | "desktop_join_requests" => Some(INVITATION_SCOPE),
        "runtime_task_events" | "runtime_owner_actions" => Some("project=?1"),
        _ if PROJECT_TABLES.contains(&table) => Some("project=?1"),
        _ if BINDING_TABLES.contains(&table) => {
            Some("binding_id IN (SELECT binding_id FROM chat_bindings WHERE project=?1)")
        }
        _ => None,
    }
}

type BackupSchema = Vec<(String, String, String)>;

fn schema_objects(db: &Connection) -> rusqlite::Result<BackupSchema> {
    let mut query = db.prepare(
        "SELECT type, name, sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'
         AND sql IS NOT NULL ORDER BY rowid",
    )?;
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect()
}

fn scoped_schema(
    source: &Connection,
    project: &str,
) -> Result<BackupSchema, Box<dyn std::error::Error>> {
    let mut query = source.prepare(
        "SELECT type, name FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' AND sql IS NOT NULL",
    )?;
    let actual = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    // Use only application-owned definitions in the archive. This in-memory
    // template contains schema alone, never account rows.
    let mut template = Connection::open_in_memory()?;
    create_mailbox_schema(&mut template)?;
    template.execute_batch(CREATE_SEND_OUTBOX)?;
    template.execute_batch(runtime::admin::SCHEMA)?;
    let mut schema = schema_objects(&template)?;
    for (kind, name) in &actual {
        // Local secondary indexes do not change row scope. The archive uses
        // only the indexes defined by the application-owned template.
        if kind != "index" && !schema.iter().any(|(k, n, _)| k == kind && n == name) {
            return Err(format!("backup cannot scope {kind} {name}").into());
        }
    }
    // Earlier version-4 mailboxes may not have created this table yet. It
    // will be created empty in the destination by the current admin schema.
    let has_table = |name: &str| {
        actual
            .iter()
            .any(|(kind, stored)| kind == "table" && stored == name)
    };
    schema.retain(|(_, name, _)| name != "workspace_archives" || has_table(name));
    for (kind, name, _) in &schema {
        if kind == "table" && !has_table(name) {
            return Err(format!("backup is missing table {name}").into());
        }
    }
    let exists: bool = source.query_row(
        "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1)",
        [project],
        |row| row.get(0),
    )?;
    if !exists {
        return Err("unknown project".into());
    }
    Ok(schema)
}

pub(super) fn restore(project: &str, name: &str, base: &Path, participants: &[String]) -> Outcome {
    let archive = archive(project, name)?;
    for dir in archive.ancestors().take(4) {
        private_storage::check(dir)?;
    }
    let source = archive.join("mail.sqlite");
    private_storage::check(&source)?;
    let source_db =
        Connection::open_with_flags(&source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    mailbox_schema_version(&source_db).map_err(|_| "unsupported backup schema version")?;
    let has_archives = runtime::admin::has_table(&source_db)?;
    let belongs: bool = source_db.query_row(
        "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1)
         AND NOT EXISTS(SELECT 1 FROM participants WHERE project<>?1)",
        [project],
        |row| row.get(0),
    )?;
    if !belongs {
        return Err("backup does not belong to the requested project".into());
    }
    let mut selected = HashSet::new();
    for id in participants {
        if !local_id(id) || !selected.insert(id.as_str()) {
            return Err("invalid restore roster".into());
        }
        let eligible: bool = source_db.query_row(
            "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1 AND id=?2
             AND revoked=0 AND expires_at>unixepoch() AND generation<9223372036854775807)",
            params![project, id],
            |row| row.get(0),
        )?;
        if !eligible {
            return Err("restore participant is unknown, expired or revoked in snapshot".into());
        }
    }
    let mut roster = participants.to_vec();
    roster.sort();
    let roster_hash = hex::encode(Sha256::digest(serde_json::to_vec(&roster)?));
    let mut file = fs::File::open(&source)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    let snapshot_hash = hex::encode(hasher.finalize());
    drop(source_db);

    let app = root_at(base)?;
    private_storage::create(&app)?;
    let mailboxes = app.join("mailboxes");
    private_storage::create(&mailboxes)?;
    let _roster = projects::roster_lock(&mailboxes)?;
    let destination = ensure_database_at(base)?;
    let mut db = connect(&destination)?;
    let existing: Option<(String, String)> = db
        .query_row(
            "SELECT snapshot_sha256,roster_sha256 FROM project_restores WHERE project=?1",
            [project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let any: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1)",
        [project],
        |row| row.get(0),
    )?;
    let stage = mailboxes.join(format!(".restore-{project}"));
    let final_dir = mailboxes.join(project);
    if any {
        if existing.as_ref() != Some(&(snapshot_hash.clone(), roster_hash.clone())) {
            return Err("restore requires a fresh project".into());
        }
        if !final_dir.try_exists()? && stage.try_exists()? {
            fs::rename(&stage, &final_dir)?;
        }
        if !final_dir.try_exists()? {
            return Err("restored credentials unavailable; inspect before retry".into());
        }
        validate_project_storage(&final_dir)?;
        for id in &roster {
            let token = read_token(&credential(&final_dir, id)?)?;
            let current: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM participants WHERE project=?1 AND id=?2 AND verifier=?3 AND revoked=0)",
                params![project, id, digest(&token)],
                |row| row.get(0),
            )?;
            if !current {
                return Err("restored credentials no longer match; inspect before retry".into());
            }
        }
        crate::terminal_output::report(
            "Project restore",
            json!({"ok":true,"state":"already_restored","rules_readoption_required":true,
            "source_schema_version":MAILBOX_SCHEMA_VERSION,"schema_version":MAILBOX_SCHEMA_VERSION}),
        )?;
        return Ok(());
    }
    if final_dir.try_exists()? {
        return Err("restore requires a fresh project".into());
    }
    let source_db =
        Connection::open_with_flags(&source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let active = {
        let mut query = source_db.prepare(
            "SELECT DISTINCT participant FROM team_members WHERE project=?1 AND active=1",
        )?;
        query
            .query_map([project], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let active_refs: Vec<&str> = active.iter().map(String::as_str).collect();
    projects::check_roster(&mailboxes, project, "", &active_refs)?;
    drop(source_db);
    let marker = json!({"snapshot":snapshot_hash,"roster":roster_hash}).to_string();
    if stage.try_exists()? {
        private_storage::check(&stage)?;
        let saved = fs::read_to_string(stage.join("restore.json"))?;
        if saved != marker {
            return Err("restore staging belongs to a different request".into());
        }
    } else {
        private_storage::create_new(&stage)?;
        write_new(&stage.join("restore.json"), &marker)?;
        private_storage::create(&stage.join("credentials"))?;
    }
    private_storage::check(&stage.join("credentials"))?;
    let mut credentials = Vec::new();
    for id in &roster {
        let path = credential(&stage, id)?;
        let token = if path.try_exists()? {
            read_token(&path)?
        } else {
            let token = random_token()?;
            write_new(&path, &token)?;
            token
        };
        credentials.push((id, token));
    }
    db.execute(
        "ATTACH DATABASE ?1 AS imported",
        [source.to_str().ok_or("backup path must be valid Unicode")?],
    )?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(runtime::admin::SCHEMA)?;
    for table in PROJECT_TABLES {
        // Invitation tokens, fetch proofs, cursors and prior restore markers do not survive restore.
        if [
            "manager_invitation_requests",
            "policy_revisions",
            "team_rules_fetches",
            "team_rules_ack_replays",
            "page_cursors",
            "project_restores",
        ]
        .contains(table)
            || (*table == "workspace_archives" && !has_archives)
        {
            continue;
        }
        tx.execute(
            &format!("INSERT INTO main.{table} SELECT * FROM imported.{table} WHERE project=?1"),
            [project],
        )?;
    }
    for table in BINDING_TABLES {
        tx.execute(
            &format!(
                "INSERT INTO main.{table} SELECT * FROM imported.{table} WHERE binding_id IN \
            (SELECT binding_id FROM imported.chat_bindings WHERE project=?1)"
            ),
            [project],
        )?;
    }
    tx.execute("INSERT INTO runtime_task_events(project,team,task_id,actor,state,revision,at)
        SELECT project,team,task_id,actor,state,revision,at FROM imported.runtime_task_events WHERE project=?1", [project])?;
    tx.execute("INSERT INTO runtime_owner_actions(project,team,task_id,field,before,after,revision,at)
        SELECT project,team,task_id,field,before,after,revision,at FROM imported.runtime_owner_actions WHERE project=?1", [project])?;
    for (id, token) in credentials {
        let verifier = digest(&token);
        if tx.execute("UPDATE participants SET verifier=?1,generation=generation+1 WHERE project=?2 AND id=?3",
            params![verifier, project, id])? != 1 {
            return Err("restore participant unavailable".into());
        }
        tx.execute(
            "INSERT INTO credential_history(verifier,project,participant) VALUES(?1,?2,?3)",
            params![verifier, project, id],
        )?;
    }
    for id in {
        let mut query = tx.prepare("SELECT id FROM participants WHERE project=?1")?;
        query
            .query_map([project], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } {
        if !selected.contains(id.as_str()) {
            tx.execute(
                "UPDATE participants SET revoked=1 WHERE project=?1 AND id=?2",
                params![project, id],
            )?;
        }
    }
    tx.execute(
        "UPDATE team_rules_approvals SET revoked=1 WHERE project=?1",
        [project],
    )?;
    tx.execute(
        "UPDATE send_outbox SET payload='' WHERE project=?1 AND payload<>''",
        [project],
    )?;
    tx.execute(
        "INSERT INTO project_restores VALUES(?1,?2,?3)",
        params![project, snapshot_hash, roster_hash],
    )?;
    #[cfg(debug_assertions)]
    debug_checkpoint("local-restore-before-publish");
    tx.commit()?;
    #[cfg(debug_assertions)]
    debug_checkpoint("local-restore-after-commit");
    fs::rename(&stage, &final_dir)?;
    #[cfg(debug_assertions)]
    debug_checkpoint("local-restore-after-publish");
    crate::terminal_output::report(
        "Project restore",
        json!({"ok":true,"state":"restored","rules_readoption_required":true,
        "source_schema_version":MAILBOX_SCHEMA_VERSION,"schema_version":MAILBOX_SCHEMA_VERSION}),
    )?;
    Ok(())
}
