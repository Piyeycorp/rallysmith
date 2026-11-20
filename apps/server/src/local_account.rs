//! Local-account mailbox and credential storage.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::Path,
};

#[derive(Debug)]
pub(super) struct StorageFailure {
    pub(super) step: &'static str,
    error: Box<dyn std::error::Error>,
}

impl StorageFailure {
    fn at<E: Into<Box<dyn std::error::Error>>>(step: &'static str) -> impl FnOnce(E) -> Self {
        move |error| Self {
            step,
            error: error.into(),
        }
    }
}

impl std::fmt::Display for StorageFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(formatter)
    }
}

impl std::error::Error for StorageFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error.as_ref())
    }
}

pub(super) struct LocalSetup {
    pub project: String,
    pub participants: Vec<String>,
    pub grants: Vec<Grant>,
    pub receipt: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalSetupInput {
    project_name: String,
    participant_names: Vec<String>,
    // At provisioning time only, principal and peer refer to display names.
    grants: Vec<Grant>,
}

pub(super) fn local_id(id: &str) -> bool {
    local_id_error(id).is_none()
}
pub(super) fn local_id_error(id: &str) -> Option<&'static str> {
    (!ids::valid(id))
        .then_some("Use a canonical lowercase UUID. Display names are separate fields.")
}
pub(super) fn local_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        && ![
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ]
        .contains(&name.to_ascii_uppercase().as_str())
}

fn root() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let app = platform::data_root()?;
    let parent = app.parent().ok_or("invalid data directory")?;
    prepare_parent(parent).map_err(StorageFailure::at("prepare_data_parent"))?;
    checked_root(&app)
}
fn root_at(base: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !base.is_absolute() {
        return Err("storage base must be absolute".into());
    }
    // Restore's BASE argument retains its original BASE/Rallysmith semantics.
    checked_root(&base.join("Rallysmith"))
}

fn reject_repository(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if path.to_string_lossy().starts_with(r"\\?\UNC\")
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        || path.ancestors().any(|p| p.join(".git").exists())
    {
        return Err("local storage must be outside repositories on a local filesystem".into());
    }
    Ok(())
}

fn check_parent_chain(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        #[cfg(unix)]
        private_storage::check_parent(ancestor)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let metadata = fs::symlink_metadata(ancestor)?;
            if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "unsafe storage ancestor",
                ));
            }
        }
    }
    // Preserve Windows' existing ACL policy on the selected immediate parent.
    // System ancestors have their own Windows ACL conventions; do not tighten
    // those to the application's account-private directory ACL.
    private_storage::check_parent(path)
}

fn prepare_parent(parent: &Path) -> Result<(), Box<dyn std::error::Error>> {
    reject_repository(parent)?;
    let mut missing = Vec::new();
    let mut existing = parent;
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(existing);
                existing = existing.parent().ok_or("invalid storage parent")?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    check_parent_chain(existing)?;
    reject_repository(&existing.canonicalize()?)?;
    for path in missing.into_iter().rev() {
        private_storage::create(path)?;
    }
    Ok(())
}

fn checked_root(app: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !app.is_absolute() || app.file_name().is_none() {
        return Err(
            "the Rallysmith data directory must be an absolute application directory".into(),
        );
    }
    reject_repository(app)?;
    let base = app.parent().ok_or("invalid storage parent")?;
    // Check the original path before canonicalizing so links cannot conceal unsafe ancestors.
    check_parent_chain(base).map_err(StorageFailure::at("check_data_parent"))?;
    let base = base
        .canonicalize()
        .map_err(StorageFailure::at("resolve_data_parent"))?;
    reject_repository(&base)?;
    check_parent_chain(&base).map_err(StorageFailure::at("check_resolved_data_parent"))?;
    let app = base.join(app.file_name().ok_or("invalid data directory")?);
    match fs::symlink_metadata(&app) {
        Ok(_) => {
            private_storage::check(&app).map_err(StorageFailure::at("check_data_directory"))?
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    Ok(app)
}

#[path = "local_backup.rs"]
mod backup;
pub(super) fn mailboxes_dir() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(root()?.join("mailboxes"))
}
pub(super) fn database_path() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(root()?.join("rallysmith.sqlite"))
}

pub(super) fn existing_database_path() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path = checked_root(&platform::data_root()?)?.join("rallysmith.sqlite");
    validate_storage(&path)?;
    Ok(path)
}

pub(super) fn ensure_database() -> Result<PathBuf, Box<dyn std::error::Error>> {
    ensure_database_in(&root()?)
}

fn ensure_database_at(base: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    ensure_database_in(&root_at(base)?)
}

fn ensure_database_in(app: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    private_storage::create(app).map_err(StorageFailure::at("prepare_data_directory"))?;
    let lock_path = app.join(".database-lock");
    let lock = platform::private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(StorageFailure::at("open_database_lock"))?;
    private_storage::check(&lock_path).map_err(StorageFailure::at("check_database_lock"))?;
    lock.lock().map_err(StorageFailure::at("lock_database"))?;
    let path = app.join("rallysmith.sqlite");
    if !path.try_exists()? {
        let staged = app.join(format!(".database-{}.sqlite", random_token()?));
        let file = platform::private_options()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        private_storage::check(&staged)?;
        let mut connection = Connection::open(&staged)?;
        create_mailbox_schema(&mut connection)?;
        let tx = connection.transaction()?;
        tx.execute_batch(CREATE_SEND_OUTBOX)?;
        tx.pragma_update(None, "user_version", MAILBOX_SCHEMA_VERSION)?;
        tx.commit()?;
        connection.close().map_err(|(_, error)| error)?;
        file.sync_all()?;
        fs::rename(staged, &path)?;
    }
    validate_storage(&path).map_err(StorageFailure::at("check_database_files"))?;
    let connection = connect(&path).map_err(StorageFailure::at("open_mailbox_database"))?;
    drop(connection);
    Ok(path)
}
pub(super) fn project_dir(project: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !local_id(project) {
        return Err("invalid local project identifier".into());
    }
    Ok(root()?.join("mailboxes").join(project))
}
pub(super) fn credential(
    dir: &Path,
    participant: &str,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !local_id(participant) {
        return Err("invalid local participant identifier".into());
    }
    Ok(dir.join("credentials").join(format!("{participant}.token")))
}
pub(super) fn random_token() -> Result<String, Box<dyn std::error::Error>> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "credential generation failed")?;
    Ok(hex::encode(bytes))
}
pub(super) fn write_new(path: &Path, token: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = platform::private_options()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    private_storage::check(path)?;
    Ok(())
}
pub(super) fn read_token(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    read_token_if_valid(path)?.ok_or_else(|| "invalid local credential file".into())
}
fn read_token_if_valid(path: &Path) -> Result<Option<String>, Box<dyn std::error::Error>> {
    private_storage::check(path)?;
    let mut token = String::new();
    fs::File::open(path)?.take(257).read_to_string(&mut token)?;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    Ok(Some(token))
}
fn credential_lock(path: &Path) -> Result<fs::File, Box<dyn std::error::Error>> {
    let lock_path = path.with_extension("credential-lock");
    let file = platform::private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    private_storage::check(&lock_path)?;
    file.try_lock()
        .map_err(|_| "local credential operation busy; retry later")?;
    // The OS releases the lock on close or process termination; never unlink the lock file.
    Ok(file)
}
pub fn validate_storage(db: &Path) -> io::Result<()> {
    let dir = db
        .parent()
        .ok_or_else(|| io::Error::other("invalid storage path"))?;
    private_storage::check(dir)?;
    check_parent_chain(
        dir.parent()
            .ok_or_else(|| io::Error::other("invalid storage parent"))?,
    )?;
    private_storage::check(db)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = db.as_os_str().to_os_string();
        name.push(suffix);
        let path = PathBuf::from(name);
        match private_storage::check(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
    Ok(())
}
pub(super) fn validate_project_storage(dir: &Path) -> io::Result<()> {
    let mailboxes = dir
        .parent()
        .ok_or_else(|| io::Error::other("invalid project storage"))?;
    private_storage::check(mailboxes)?;
    private_storage::check(dir)?;
    let credentials = dir.join("credentials");
    private_storage::check(&credentials)?;
    for entry in fs::read_dir(credentials)? {
        let path = entry?.path();
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(io::Error::other("invalid credential entry"));
        }
        private_storage::check(&path)?;
    }
    Ok(())
}
fn initialize() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().take(65537).read_to_string(&mut input)?;
    if input.len() > 65536 {
        return Err("local setup is too large".into());
    }
    let request: LocalSetupInput =
        serde_json::from_str(&input).map_err(|_| "invalid local setup")?;
    if !team_setup::display_valid(&request.project_name) || request.participant_names.len() < 2 {
        return Err("invalid project name or local roster".into());
    }
    let project = chats::random_id()?;
    let mut ids = HashMap::new();
    let mut participants = Vec::new();
    let mut roster = Vec::new();
    for name in request.participant_names {
        let id = chats::random_id()?;
        if !team_setup::display_valid(&name)
            || ids
                .insert(team_setup::name_key(&name), id.clone())
                .is_some()
        {
            return Err("invalid or duplicate participant name".into());
        }
        roster.push(json!({"participant_id":id,"display_name":name}));
        participants.push(id);
    }
    let resolve = |name: &str| -> Result<String, Box<dyn std::error::Error>> {
        Ok(ids
            .get(&team_setup::name_key(name))
            .ok_or("unknown grant participant name")?
            .clone())
    };
    let mut grants = request.grants;
    for grant in &mut grants {
        grant.principal = resolve(&grant.principal)?;
        grant.peer = resolve(&grant.peer)?;
    }
    let receipt = json!({"ok":true,"state":"initialized","storage":"local-account",
        "project_id":project,"project_name":request.project_name,"participants":roster});
    let mailboxes = mailboxes_dir()?;
    private_storage::create(mailboxes.parent().ok_or("invalid mailbox root")?)?;
    private_storage::create(&mailboxes)?;
    let _roster = projects::roster_lock(&mailboxes)?;
    initialize_config(LocalSetup {
        project,
        participants,
        grants,
        receipt: Some(receipt.clone()),
    })?;
    crate::terminal_output::report("Project mailbox created", receipt)?;
    Ok(())
}
pub(super) fn initialize_config(config: LocalSetup) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut names = HashSet::new();
    if !local_id(&config.project)
        || config.participants.len() < 2
        || config
            .participants
            .iter()
            .any(|id| !local_id(id) || !names.insert(id.to_ascii_lowercase()))
    {
        return Err("invalid local roster".into());
    }
    let mut grant_keys = HashSet::new();
    if config.grants.iter().any(|g| {
        !config.participants.contains(&g.principal)
            || !config.participants.contains(&g.peer)
            || ![
                "send",
                "read",
                "receipt",
                "ack",
                "artifact_write",
                "artifact_read",
            ]
            .contains(&g.action.as_str())
            || !grant_keys.insert((&g.principal, &g.peer, &g.action))
    }) {
        return Err("invalid local grants".into());
    }
    let app = root()?;
    private_storage::create(&app)?;
    private_storage::create(&app.join("mailboxes"))?;
    let dir = project_dir(&config.project)?;
    if fs::symlink_metadata(&dir).is_ok() {
        return Err("local project already exists; no files changed".into());
    }
    private_storage::create_new(&dir)?;
    private_storage::create(&dir.join("credentials"))?;
    let mut participants = Vec::new();
    for id in config.participants {
        let token = random_token()?;
        write_new(&credential(&dir, &id)?, &token)?;
        participants.push(Participant { id, token });
    }
    let db = ensure_database()?;
    setup_config(
        db.to_str().ok_or("invalid local path")?,
        Setup {
            project: config.project,
            participants,
            grants: config.grants,
            receipt: config.receipt,
        },
    )?;
    validate_storage(&db)?;
    Ok(db)
}
pub fn pilot(project: &str, participant: &str) -> Result<Pilot, Box<dyn std::error::Error>> {
    let dir = project_dir(project)?;
    let db = database_path()?;
    validate_storage(&db)?;
    let path = credential(&dir, participant)?;
    validate_project_storage(&dir)?;
    let _credential_lock = credential_lock(&path)?;
    let current = read_token(&path)?;
    let pending = path.with_extension("next-token");
    let mut c = connect(&db)?;
    let tx = c.transaction()?;
    let token = if principal(&tx, project, &current)?.as_deref() == Some(participant) {
        current
    } else if pending.exists() {
        let next = read_token(&pending)?;
        if principal(&tx, project, &next)?.as_deref() != Some(participant) {
            return Err("local participant unauthorized".into());
        }
        fs::rename(&pending, &path)?;
        next
    } else {
        return Err("local participant unauthorized".into());
    };
    tx.commit()?;
    Ok(Pilot::configured(db, token, dir)?)
}
fn rotate_local(project: &str, participant: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = project_dir(project)?;
    let db = database_path()?;
    validate_storage(&db)?;
    validate_project_storage(&dir)?;
    let path = credential(&dir, participant)?;
    let _credential_lock = credential_lock(&path)?;
    let pending = path.with_extension("next-token");
    let current = read_token(&path)?;
    let mut c = connect(&db)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current_authorized = principal(&tx, project, &current)?.as_deref() == Some(participant);
    let next = if pending.exists() {
        if let Some(next) = read_token_if_valid(&pending)? {
            next
        } else {
            if !current_authorized {
                return Err("local rotation unauthorized; pending credential retained".into());
            }
            // Only an invalid-format, private pending file with an authenticated old credential
            // is known to be an interrupted precommit write. Preserve IO/security failures.
            fs::remove_file(&pending)?;
            let next = random_token()?;
            write_new(&pending, &next)?;
            next
        }
    } else {
        if !current_authorized {
            return Err("local rotation unauthorized".into());
        }
        let next = random_token()?;
        write_new(&pending, &next)?;
        next
    };
    let already = principal(&tx, project, &next)?.as_deref() == Some(participant);
    if !already {
        if principal(&tx, project, &current)?.as_deref() != Some(participant) {
            return Err("local rotation unauthorized".into());
        }
        let verifier = digest(&next);
        tx.execute(
            "INSERT INTO credential_history(verifier,project,participant) VALUES(?1,?2,?3)",
            params![verifier, project, participant],
        )?;
        let changed = tx.execute("UPDATE participants SET verifier=?1,generation=generation+1 WHERE project=?2 AND id=?3 AND generation<9223372036854775807", params![verifier,project,participant])?;
        if changed != 1 {
            return Err("local rotation rejected".into());
        }
    }
    tx.commit()?;
    #[cfg(debug_assertions)]
    debug_checkpoint("local-rotation-after-commit");
    fs::rename(&pending, &path)?;
    private_storage::check(&path)?;
    crate::terminal_output::report(
        "Credential rotation",
        json!({"ok":true,"state":if already {"already_applied"} else {"rotated"}}),
    )?;
    Ok(())
}
pub fn command(args: &[String]) -> Result<bool, Box<dyn std::error::Error>> {
    match args.get(1).map(String::as_str) {
        Some("backup-local") if args.len() == 4 => backup::save(&args[2], &args[3])?,
        Some("restore-local") if args.len() >= 6 => {
            backup::restore(&args[2], &args[3], Path::new(&args[4]), &args[5..])?
        }
        Some("backup-local" | "restore-local") => return Err("invalid backup arguments".into()),
        Some("init-local") if args.len() == 2 => initialize()?,
        Some("rotate-local") if args.len() == 4 => rotate_local(&args[2], &args[3])?,
        Some("revoke-local") if args.len() == 4 => {
            let dir = project_dir(&args[2])?;
            let path = credential(&dir, &args[3])?;
            let db = database_path()?;
            validate_storage(&db)?;
            validate_project_storage(&dir)?;
            let _credential_lock = credential_lock(&path)?;
            let c = connect(&db)?;
            let changed = c.execute(
                "UPDATE participants SET revoked=1 WHERE project=?1 AND id=?2",
                params![args[2], args[3]],
            )?;
            if changed != 1 {
                return Err("unknown local participant".into());
            }
            crate::terminal_output::report(
                "Participant access",
                json!({"ok":true,"state":"revoked"}),
            )?;
        }
        Some("init-local" | "rotate-local" | "revoke-local") => {
            return Err("invalid local command arguments".into());
        }
        _ => return Ok(false),
    }
    Ok(true)
}
