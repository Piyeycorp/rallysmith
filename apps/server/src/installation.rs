//! Explicit account integration setup. No executable copying, services or database migration.
use crate::{claude_review::CONNECTOR_NAME, platform, private_storage, terminal_output};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};
use toml_edit::{DocumentMut, Item, Table};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const VERSION: &str = env!("CARGO_PKG_VERSION");
include!(concat!(env!("OUT_DIR"), "/skills.rs"));
const CODEX_MARKETPLACE: &str = "rallysmith";
const CODEX_PLUGIN: &str = "rallysmith@rallysmith";
const LEGACY_CODEX_PLUGIN: &str = "rallysmith@rallysmith-npm";
const DIRECT_ENTRY: &[(&str, &str)] = &[("mcp_servers", "rallysmith")];
const CODEX_ENTRIES: &[(&str, &str)] = &[
    ("marketplaces", CODEX_MARKETPLACE),
    ("plugins", CODEX_PLUGIN),
    ("mcp_servers", "rallysmith"),
];
const LEGACY_CODEX_ENTRIES: &[(&str, &str)] = &[
    ("marketplaces", "rallysmith-npm"),
    ("plugins", LEGACY_CODEX_PLUGIN),
    ("mcp_servers", "rallysmith"),
];

#[derive(Default)]
struct Options {
    home: Option<PathBuf>,
    codex_home: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    hosts: Option<Vec<String>>,
    project: Option<PathBuf>,
    replace: bool,
    json: bool,
    codex_plugin: bool,
    require_existing_receipt: bool,
    expected_receipt_sha256: Option<String>,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut options = Self::default();
        let mut seen = HashSet::new();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if !seen.insert(arg) {
                return Err("duplicate setup option".into());
            }
            if arg == "--replace" {
                options.replace = true;
                continue;
            }
            if arg == "--json" {
                options.json = true;
                continue;
            }
            if arg == "--codex-plugin" {
                options.codex_plugin = true;
                continue;
            }
            if arg == "--require-existing-receipt" {
                options.require_existing_receipt = true;
                continue;
            }
            if ![
                "--home",
                "--codex-home",
                "--data-dir",
                "--hosts",
                "--project",
                "--expected-receipt-sha256",
            ]
            .contains(&arg.as_str())
            {
                return Err("unknown setup option; use --help".into());
            }
            let value = iter.next().ok_or("setup option requires a value")?;
            if arg == "--expected-receipt-sha256" {
                if value.len() != 64
                    || !value
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(
                        "expected setup receipt checksum must be a lowercase SHA-256".into(),
                    );
                }
                options.expected_receipt_sha256 = Some(value.clone());
                continue;
            }
            if arg == "--hosts" {
                let hosts: Vec<String> = value.split(',').map(String::from).collect();
                if hosts.is_empty()
                    || hosts
                        .iter()
                        .any(|h| !["codex", "claude-code", "claude-desktop"].contains(&h.as_str()))
                    || hosts.iter().collect::<HashSet<_>>().len() != hosts.len()
                {
                    return Err("hosts must be a unique comma-separated selection of codex,claude-code,claude-desktop".into());
                }
                options.hosts = Some(hosts);
                continue;
            }
            let path = PathBuf::from(value);
            valid_path(&path)?;
            match arg.as_str() {
                "--home" => options.home = Some(path),
                "--codex-home" => options.codex_home = Some(path),
                "--data-dir" => options.data_dir = Some(path),
                "--project" => options.project = Some(path),
                _ => unreachable!(),
            }
        }
        Ok(options)
    }
}

struct Locations {
    home: PathBuf,
    codex: PathBuf,
    state: PathBuf,
    desktop: Option<PathBuf>,
}
impl Locations {
    fn new(options: &Options) -> Result<Self> {
        let isolated = options.home.is_some();
        let home = options
            .home
            .clone()
            .or_else(platform::user_home)
            .ok_or("absolute account home is required")?;
        let codex = options
            .codex_home
            .clone()
            .or_else(|| {
                if isolated {
                    None
                } else {
                    std::env::var_os("CODEX_HOME").map(PathBuf::from)
                }
            })
            .unwrap_or_else(|| home.join(".codex"));
        let state = if isolated {
            #[cfg(windows)]
            let base = home.join("AppData/Local/Rallysmith");
            #[cfg(target_os = "macos")]
            let base = home.join("Library/Application Support/Rallysmith");
            #[cfg(not(any(windows, target_os = "macos")))]
            let base = home.join(".local/share/Rallysmith");
            base
        } else {
            platform::default_data_root()?
        };
        #[cfg(windows)]
        let desktop = Some(
            if isolated {
                home.join("AppData/Roaming")
            } else {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .ok_or("APPDATA is required for host setup")?
            }
            .join("Claude/claude_desktop_config.json"),
        );
        #[cfg(target_os = "macos")]
        let desktop =
            Some(home.join("Library/Application Support/Claude/claude_desktop_config.json"));
        #[cfg(not(any(windows, target_os = "macos")))]
        let desktop: Option<PathBuf> = None;
        for p in [&home, &codex, &state] {
            valid_path(p)?;
        }
        if let Some(p) = &desktop {
            valid_path(p)?;
        }
        Ok(Self {
            home,
            codex,
            state,
            desktop,
        })
    }
    fn setup_dir(&self) -> PathBuf {
        self.state.join("setup")
    }
    fn receipt(&self) -> PathBuf {
        self.setup_dir().join("registration.json")
    }
    fn selection(&self) -> PathBuf {
        self.setup_dir().join("data-root.json")
    }
    fn windows_mailbox_dir(&self) -> Option<PathBuf> {
        cfg!(windows).then(|| self.state.join("data").join("mailbox"))
    }
    fn fallback_data_dir(&self) -> Result<PathBuf> {
        let Some(mailbox) = self.windows_mailbox_dir() else {
            return Ok(self.state.clone());
        };
        // An existing database or mailbox tree still belongs to its original root.
        for name in ["rallysmith.sqlite", "mailboxes", "backups"] {
            match fs::symlink_metadata(self.state.join(name)) {
                Ok(_) => return Ok(self.state.clone()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(mailbox)
    }
    fn config(&self, host: &str) -> Result<(PathBuf, Format)> {
        Ok(match host {
            "codex" => (self.codex.join("config.toml"), Format::Toml),
            "claude-code" => (self.home.join(".claude.json"), Format::Json),
            "claude-desktop" => (
                self.desktop
                    .clone()
                    .ok_or("Claude Desktop setup is unsupported on this operating system")?,
                Format::ClaudeReview,
            ),
            _ => return Err("untrusted host selection".into()),
        })
    }
    fn skill_roots(
        &self,
        hosts: &[String],
        project: Option<&Path>,
        codex_plugin: bool,
    ) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if !codex_plugin && hosts.iter().any(|h| h == "codex") {
            roots.push(
                project
                    .map(|p| p.join(".agents/skills"))
                    .unwrap_or_else(|| self.codex.join("skills")),
            );
        }
        if hosts.iter().any(|h| h == "claude-code") {
            roots.push(project.unwrap_or(&self.home).join(".claude/skills"));
        }
        roots
    }
    fn catalog(&self) -> PathBuf {
        self.codex.join("rallysmith-marketplace")
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Json,
    ClaudeReview,
    Toml,
    #[serde(rename = "codexplugin")]
    LegacyCodexPlugin,
    #[serde(rename = "codexmarketplace")]
    CodexPlugin,
}
impl Format {
    fn codex_plugin_id(self) -> Option<&'static str> {
        match self {
            Self::CodexPlugin => Some(CODEX_PLUGIN),
            Self::LegacyCodexPlugin => Some(LEGACY_CODEX_PLUGIN),
            Self::Json | Self::ClaudeReview | Self::Toml => None,
        }
    }
}
const CLAUDE_REVIEW_KEYS: &[&str] = &["rallysmith", CONNECTOR_NAME];
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedFile {
    path: PathBuf,
    sha256: String,
    previous: Option<Vec<u8>>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedConfig {
    path: PathBuf,
    format: Format,
    previous: Option<String>,
    original: Option<Vec<u8>>,
    installed: String,
    written: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    owner: String,
    version: String,
    home: PathBuf,
    codex_home: PathBuf,
    data_dir: PathBuf,
    hosts: Vec<String>,
    project: Option<PathBuf>,
    files: Vec<OwnedFile>,
    configs: Vec<OwnedConfig>,
}
impl Receipt {
    fn uses_codex_plugin(&self) -> bool {
        self.codex_plugin_id().is_some()
    }

    fn codex_plugin_id(&self) -> Option<&'static str> {
        self.configs
            .iter()
            .find_map(|config| config.format.codex_plugin_id())
    }
}
struct Change {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    private: bool,
}

fn valid_path(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("setup paths must be absolute application paths without dot components".into());
    }
    #[cfg(windows)]
    if path.to_string_lossy().starts_with(r"\\") {
        return Err("network and device setup paths are unsupported".into());
    }
    Ok(())
}
fn checked_path(path: &Path, private: bool) -> Result<()> {
    valid_path(path)?;
    private_storage::check_host_parents(path.parent().ok_or("invalid setup path")?)?;
    match fs::symlink_metadata(path) {
        Ok(_) => {
            if private {
                private_storage::check(path)?
            } else {
                private_storage::check_host_file(path)?
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
fn read(path: &Path, private: bool) -> Result<Option<Vec<u8>>> {
    checked_path(path, private)?;
    match fs::read(path) {
        Ok(bytes) if bytes.len() <= 4 * 1024 * 1024 => Ok(Some(bytes)),
        Ok(_) => Err("setup input exceeds the size limit".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn make_dirs(path: &Path) -> Result<()> {
    let mut missing = Vec::new();
    let mut current = path;
    while !current.try_exists()? {
        if fs::symlink_metadata(current).is_ok() {
            return Err("unsafe setup directory".into());
        }
        missing.push(current);
        current = current.parent().ok_or("invalid setup directory")?;
    }
    private_storage::check_host_parents(current)?;
    for p in missing.into_iter().rev() {
        private_storage::create(p)?;
    }
    Ok(())
}
fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| "host configuration must be UTF-8".into())
}
fn json_document(raw: &[u8]) -> Result<Value> {
    let value: Value = if raw.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(raw).map_err(|_| "Invalid JSON in host configuration")?
    };
    if !value.is_object() || value.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return Err("host configuration and mcpServers must be objects".into());
    }
    Ok(value)
}
fn toml_document(raw: &[u8]) -> Result<DocumentMut> {
    let doc = text(raw)?
        .parse::<DocumentMut>()
        .map_err(|_| "Invalid TOML in host configuration")?;
    if doc
        .get("mcp_servers")
        .is_some_and(|v| v.as_table_like().is_none())
    {
        return Err("mcp_servers must be a TOML table".into());
    }
    Ok(doc)
}
fn entry(raw: &[u8], format: Format) -> Result<Option<String>> {
    match format {
        Format::Json => Ok(json_document(raw)?
            .get("mcpServers")
            .and_then(|s| s.get("rallysmith"))
            .map(Value::to_string)),
        Format::ClaudeReview => {
            let document = json_document(raw)?;
            let entries = CLAUDE_REVIEW_KEYS
                .iter()
                .filter_map(|&name| document["mcpServers"].get(name).map(|value| (name, value)))
                .collect::<BTreeMap<_, _>>();
            Ok((!entries.is_empty()).then(|| json!(entries).to_string()))
        }
        Format::Toml => {
            let doc = toml_document(raw)?;
            let item = doc.get("mcp_servers").and_then(|s| s.get("rallysmith"));
            Ok(item.map(|item| {
                // Keep the serialization used by existing direct-install receipts.
                let mut single = DocumentMut::new();
                single["mcp_servers"]["rallysmith"] = item.clone();
                single.to_string()
            }))
        }
        Format::CodexPlugin | Format::LegacyCodexPlugin => {
            let doc = toml_document(raw)?;
            let mut single = DocumentMut::new();
            for &(table, key) in config_entries(format) {
                if let Some(item) = doc.get(table).and_then(|s| s.get(key)) {
                    if single.get(table).is_none() {
                        let mut group = Table::new();
                        group.set_implicit(true);
                        single[table] = Item::Table(group);
                    }
                    single[table][key] = if table != "mcp_servers" {
                        // Codex can rewrite an inline registration into a standard table.
                        let values = item
                            .as_table_like()
                            .ok_or("invalid Codex plugin registration")?;
                        let mut normalized = toml_edit::InlineTable::new();
                        for (name, value) in values.iter() {
                            let value = if let Some(text) = value.as_str() {
                                toml_edit::Value::from(text)
                            } else if let Some(flag) = value.as_bool() {
                                toml_edit::Value::from(flag)
                            } else {
                                value
                                    .clone()
                                    .into_value()
                                    .map_err(|_| "invalid Codex plugin value")?
                            };
                            normalized.insert(name, value);
                        }
                        normalized.fmt();
                        toml_edit::value(normalized)
                    } else {
                        item.clone()
                    };
                }
            }
            Ok((!single.is_empty()).then(|| single.to_string()))
        }
    }
}
fn config_entries(format: Format) -> &'static [(&'static str, &'static str)] {
    match format {
        Format::CodexPlugin => CODEX_ENTRIES,
        Format::LegacyCodexPlugin => LEGACY_CODEX_ENTRIES,
        Format::Json | Format::ClaudeReview | Format::Toml => DIRECT_ENTRY,
    }
}
fn set_entry(raw: &[u8], format: Format, replacement: Option<&str>) -> Result<Vec<u8>> {
    match format {
        Format::Json | Format::ClaudeReview => {
            // Keep unrelated settings as JSON fragments so numeric values
            // and nested content are not reserialized through Value.
            json_document(raw)?;
            let mut doc: BTreeMap<String, Box<RawValue>> = if raw.is_empty() {
                BTreeMap::new()
            } else {
                serde_json::from_slice(raw).map_err(|_| "Invalid JSON in host configuration")?
            };
            let mut servers: BTreeMap<String, Box<RawValue>> = doc
                .remove("mcpServers")
                .map(|value| serde_json::from_str(value.get()))
                .transpose()
                .map_err(|_| "Invalid MCP server configuration")?
                .unwrap_or_default();
            if format == Format::ClaudeReview {
                for &name in CLAUDE_REVIEW_KEYS {
                    servers.remove(name);
                }
                if let Some(replacement) = replacement {
                    let entries: BTreeMap<String, Box<RawValue>> =
                        serde_json::from_str(replacement)
                            .map_err(|_| "invalid setup receipt entry")?;
                    for (name, value) in entries {
                        if !CLAUDE_REVIEW_KEYS.contains(&name.as_str()) {
                            return Err("invalid owned Claude review entry".into());
                        }
                        servers.insert(name, value);
                    }
                }
            } else if let Some(replacement) = replacement {
                let value =
                    serde_json::from_str(replacement).map_err(|_| "invalid setup receipt entry")?;
                servers.insert("rallysmith".into(), value);
            } else {
                servers.remove("rallysmith");
            }
            if !servers.is_empty() {
                let value = RawValue::from_string(serde_json::to_string_pretty(&servers)?)?;
                doc.insert("mcpServers".into(), value);
            }
            Ok(format!("{}\n", serde_json::to_string_pretty(&doc)?).into_bytes())
        }
        Format::Toml | Format::CodexPlugin | Format::LegacyCodexPlugin => {
            let mut doc = toml_document(raw)?;
            let single = replacement
                .map(|value| toml_document(value.as_bytes()))
                .transpose()?;
            for &(table, key) in config_entries(format) {
                if doc
                    .get(table)
                    .is_some_and(|value| value.as_table_like().is_none())
                {
                    return Err("owned Codex configuration requires a TOML table".into());
                }
                if let Some(item) = single
                    .as_ref()
                    .and_then(|doc| doc.get(table))
                    .and_then(|entry| entry.get(key))
                {
                    if doc.get(table).is_none() {
                        let mut group = Table::new();
                        group.set_implicit(true);
                        doc[table] = Item::Table(group);
                    }
                    doc[table][key] = item.clone();
                } else if let Some(group) = doc.get_mut(table).and_then(Item::as_table_like_mut) {
                    group.remove(key);
                    if group.is_empty() {
                        doc.as_table_mut().remove(table);
                    }
                }
            }
            Ok(doc.to_string().into_bytes())
        }
    }
}
fn desired_entry(host: &str, data: &Path, executable: &Path, format: Format) -> Result<String> {
    let provider = match host {
        "codex" => "codex",
        "claude-code" => "claude-code",
        "claude-desktop" => "claude-review",
        _ => return Err("unknown setup host".into()),
    };
    let command = executable
        .to_str()
        .ok_or("executable path must be Unicode")?;
    let env = json!({"RALLYSMITH_DATA_DIR":data});
    let server = json!({"command":command,"args":[provider],"env":env});
    match format {
        Format::Json => return Ok(server.to_string()),
        Format::ClaudeReview => return Ok(json!({(CONNECTOR_NAME):server}).to_string()),
        _ => {}
    }
    let mut doc = DocumentMut::new();
    doc["mcp_servers"]["rallysmith"]["command"] = toml_edit::value(command);
    let mut array = toml_edit::Array::new();
    array.push(provider);
    doc["mcp_servers"]["rallysmith"]["args"] = toml_edit::value(array);
    for (key, value) in env.as_object().unwrap() {
        doc["mcp_servers"]["rallysmith"]["env"][key] =
            toml_edit::value(value.as_str().ok_or("data directory must be Unicode")?);
    }
    Ok(doc.to_string())
}

fn codex_registration(loc: &Locations) -> Result<String> {
    let catalog = loc.catalog();
    let mut doc = DocumentMut::new();
    let mut marketplace = Table::new();
    marketplace["source_type"] = toml_edit::value("local");
    marketplace["source"] =
        toml_edit::value(catalog.to_str().ok_or("catalog path must be Unicode")?);
    doc["marketplaces"][CODEX_MARKETPLACE] = Item::Table(marketplace);
    let mut plugin = Table::new();
    plugin["enabled"] = toml_edit::value(true);
    doc["plugins"][CODEX_PLUGIN] = Item::Table(plugin);
    Ok(doc.to_string())
}

fn codex_cli(loc: &Locations, args: &[&str]) -> Result<bool> {
    let mut command = Command::new("codex");
    command
        .args(args)
        .current_dir(&loc.state)
        .env("CODEX_HOME", &loc.codex)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Codex did not finish plugin registration in time".into())
}

fn plugin_files(loc: &Locations, data: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let catalog = loc.catalog();
    let plugin = catalog.join("plugin");
    let mut manifest: Value =
        serde_json::from_str(include_str!("../../../packages/plugin/codex/plugin.json"))?;
    manifest["version"] = json!(VERSION);
    let server: Value = serde_json::from_str(&desired_entry(
        "codex",
        data,
        &std::env::current_exe()?,
        Format::Json,
    )?)?;
    let mut files = vec![
        (
            catalog.join(".agents/plugins/marketplace.json"),
            serde_json::to_vec_pretty(&json!({
                "name":CODEX_MARKETPLACE,"interface":{"displayName":"Rallysmith"},
                "plugins":[{"name":"rallysmith","source":{"source":"local","path":"./plugin"},
                "policy":{"installation":"AVAILABLE","authentication":"ON_USE"}}]
            }))?,
        ),
        (
            plugin.join(".codex-plugin/plugin.json"),
            serde_json::to_vec_pretty(&manifest)?,
        ),
        (
            plugin.join(".codex-plugin/mcp.json"),
            serde_json::to_vec_pretty(&json!({"mcpServers":{"rallysmith":server}}))?,
        ),
        (
            plugin.join("assets/rallysmith-icon.png"),
            crate::BRAND_ICON_PNG.to_vec(),
        ),
        (
            plugin.join("assets/rallysmith-icon.svg"),
            include_bytes!(concat!(
                env!("OUT_DIR"),
                "/native-resources/brand/rallysmith-icon.svg"
            ))
            .to_vec(),
        ),
    ];
    files.extend(SKILLS.iter().map(|(relative, text)| {
        (
            plugin.join("skills").join(relative),
            text.as_bytes().to_vec(),
        )
    }));
    Ok(files)
}

fn skill_files(roots: &[PathBuf]) -> Vec<(PathBuf, Vec<u8>)> {
    roots
        .iter()
        .flat_map(|root| {
            SKILLS.iter().map(move |(relative, source)| {
                let (name, tail) = relative.split_once('/').unwrap();
                let bytes = if tail == "SKILL.md" {
                    source.replacen(
                        &format!("name: {name}"),
                        &format!("name: rallysmith-{name}"),
                        1,
                    )
                } else {
                    source.to_string()
                }
                .into_bytes();
                (root.join(format!("rallysmith-{name}")).join(tail), bytes)
            })
        })
        .collect()
}
fn check_skill_tree(dir: &Path, allowed: &HashSet<PathBuf>) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(_) => private_storage::check_parent(dir)?,
    }
    for child in fs::read_dir(dir)? {
        let child = child?;
        if child.file_type()?.is_dir() {
            if !allowed.iter().any(|p| p.starts_with(child.path())) {
                return Err(
                    "unknown directory in Rallysmith skill; preserve or migrate it before setup"
                        .into(),
                );
            }
            check_skill_tree(&child.path(), allowed)?;
        } else if child.file_type()?.is_file() && allowed.contains(&child.path()) {
            checked_path(&child.path(), false)?;
        } else {
            return Err(
                "unknown or unsafe file in Rallysmith skill; preserve or migrate it before setup"
                    .into(),
            );
        }
    }
    Ok(())
}
fn plugin_conflicts(
    loc: &Locations,
    hosts: &[String],
    project: Option<&Path>,
    owned_plugin: Option<&str>,
) -> Result<()> {
    if hosts.iter().any(|h| h == "codex") {
        let mut paths = vec![
            loc.codex.join("config.toml"),
            loc.codex.join("plugins/config.toml"),
        ];
        if let Some(project) = project {
            paths.push(project.join(".codex/config.toml"));
        }
        for path in paths {
            if let Some(bytes) = read(&path, false)? {
                let doc = toml_document(&bytes)?;
                if doc
                    .get("plugins")
                    .and_then(Item::as_table_like)
                    .is_some_and(|plugins| {
                        plugins.iter().any(|(name, item)| {
                            name.to_lowercase().contains("rallysmith")
                                && !(path == loc.codex.join("config.toml")
                                    && owned_plugin == Some(name))
                                && item.as_bool() != Some(false)
                                && item.get("enabled").and_then(Item::as_bool) != Some(false)
                        })
                    })
                {
                    return Err("enabled Rallysmith Codex plugin requires explicit migration: disable/remove it in Codex before direct setup".into());
                }
            }
        }
    }
    if hosts.iter().any(|h| h == "claude-code") {
        let mut settings = read(&loc.home.join(".claude/settings.json"), false)?
            .map(|bytes| json_document(&bytes))
            .transpose()?
            .unwrap_or_else(|| json!({}));
        if let Some(project) = project {
            for path in [
                project.join(".claude/settings.json"),
                project.join(".claude/settings.local.json"),
            ] {
                if let Some(bytes) = read(&path, false)? {
                    if let Some(overrides) = json_document(&bytes)?
                        .get("enabledPlugins")
                        .and_then(Value::as_object)
                    {
                        if settings.get("enabledPlugins").is_none() {
                            settings["enabledPlugins"] = json!({});
                        }
                        if let Some(enabled) = settings["enabledPlugins"].as_object_mut() {
                            enabled.extend(overrides.clone());
                        }
                    }
                }
            }
        }
        let enabled = settings.get("enabledPlugins").and_then(Value::as_object);
        if enabled.is_some_and(|plugins| {
            plugins.iter().any(|(name, value)| {
                name.to_lowercase().contains("rallysmith") && value != &Value::Bool(false)
            })
        }) {
            return Err("enabled Rallysmith Claude Code plugin requires explicit migration: disable/remove it before direct setup".into());
        }
        if let Some(bytes) = read(
            &loc.home.join(".claude/plugins/installed_plugins.json"),
            false,
        )? {
            let registry = json_document(&bytes)?;
            if registry
                .get("plugins")
                .and_then(Value::as_object)
                .is_some_and(|plugins| {
                    plugins.keys().any(|name| {
                        name.to_lowercase().contains("rallysmith")
                            && !enabled.is_some_and(|e| e.get(name) == Some(&Value::Bool(false)))
                    })
                })
            {
                return Err("installed Rallysmith Claude Code plugin may register MCP; disable/remove it explicitly before direct setup".into());
            }
        }
    }
    Ok(())
}
fn check_other_entries(raw: &[u8], format: Format) -> Result<()> {
    let duplicate = match format {
        Format::Json | Format::ClaudeReview => json_document(raw)?
            .get("mcpServers")
            .and_then(Value::as_object)
            .is_some_and(|servers| {
                servers.iter().any(|(name, value)| {
                    name != "rallysmith"
                        && !(format == Format::ClaudeReview && name == CONNECTOR_NAME)
                        && (name.to_lowercase().contains("rallysmith")
                            || value.to_string().to_lowercase().contains("rallysmith"))
                })
            }),
        Format::Toml | Format::CodexPlugin | Format::LegacyCodexPlugin => toml_document(raw)?
            .get("mcp_servers")
            .and_then(Item::as_table_like)
            .is_some_and(|servers| {
                servers.iter().any(|(name, value)| {
                    name != "rallysmith"
                        && (name.to_lowercase().contains("rallysmith")
                            || value.to_string().to_lowercase().contains("rallysmith"))
                })
            }),
    };
    if duplicate {
        return Err(
            "possible other Rallysmith integration in host configuration; migrate it explicitly"
                .into(),
        );
    }
    Ok(())
}
fn load_receipt(loc: &Locations) -> Result<Option<(Receipt, String)>> {
    for path in [&loc.state, &loc.setup_dir()] {
        if fs::symlink_metadata(path).is_ok() {
            private_storage::check(path)?;
        }
    }
    let Some(bytes) = read(&loc.receipt(), true)? else {
        return Ok(None);
    };
    let receipt: Receipt =
        serde_json::from_slice(&bytes).map_err(|_| "invalid native setup receipt")?;
    if receipt.schema != 1
        || receipt.owner != "rallysmith-native"
        || receipt.home != loc.home
        || receipt.codex_home != loc.codex
        || receipt.hosts.is_empty()
        || receipt.hosts.iter().collect::<HashSet<_>>().len() != receipt.hosts.len()
    {
        return Err("untrusted native setup receipt; use its original home and codex-home".into());
    }
    valid_path(&receipt.data_dir)?;
    if let Some(project) = &receipt.project {
        valid_path(project)?;
    }
    let codex_plugin = receipt.uses_codex_plugin();
    let mut allowed =
        skill_files(&loc.skill_roots(&receipt.hosts, receipt.project.as_deref(), codex_plugin));
    if codex_plugin {
        allowed.extend(plugin_files(loc, &receipt.data_dir)?);
    }
    let expected_files: HashSet<_> = allowed.iter().map(|(p, _)| p.clone()).collect();
    let actual_files: HashSet<_> = receipt.files.iter().map(|f| f.path.clone()).collect();
    if expected_files != actual_files || actual_files.len() != receipt.files.len() {
        return Err("untrusted file ownership in setup receipt".into());
    }
    let mut configs = HashSet::new();
    for host in &receipt.hosts {
        configs.insert(loc.config(host)?.0);
    }
    if configs
        != receipt
            .configs
            .iter()
            .map(|c| c.path.clone())
            .collect::<HashSet<_>>()
        || configs.len() != receipt.configs.len()
    {
        return Err("untrusted config ownership in setup receipt".into());
    }
    for config in &receipt.configs {
        if !receipt.hosts.iter().any(|host| {
            loc.config(host).is_ok_and(|(p, f)| {
                p == config.path
                    && (f == config.format
                        || (f == Format::ClaudeReview && config.format == Format::Json)
                        || (f == Format::Toml
                            && config.format.codex_plugin_id().is_some()
                            && receipt.project.is_none()))
            })
        }) {
            return Err("untrusted config format in setup receipt".into());
        }
    }
    Ok(Some((receipt, digest(&bytes))))
}
fn validate_owned(loc: &Locations, receipt: &Receipt) -> Result<()> {
    private_storage::check_host_parents(
        receipt
            .data_dir
            .parent()
            .ok_or("invalid saved data directory")?,
    )?;
    if fs::symlink_metadata(&receipt.data_dir).is_ok() {
        private_storage::check(&receipt.data_dir)?;
    }
    for file in &receipt.files {
        if read(&file.path, false)?.is_none_or(|b| digest(&b) != file.sha256) {
            return Err(
                "owned skill or plugin file changed or missing; preserve owner edits before setup or uninstall"
                    .into(),
            );
        }
    }
    let allowed: HashSet<_> = receipt.files.iter().map(|f| f.path.clone()).collect();
    let codex_plugin = receipt.uses_codex_plugin();
    if codex_plugin {
        check_skill_tree(&loc.catalog(), &allowed)?;
    }
    for root in loc.skill_roots(&receipt.hosts, receipt.project.as_deref(), codex_plugin) {
        for name in [
            "start-team",
            "scoped-delegation",
            "team-coordination",
            "independent-review",
            "submission-handoff",
        ] {
            check_skill_tree(&root.join(format!("rallysmith-{name}")), &allowed)?;
        }
    }
    for config in &receipt.configs {
        let raw = read(&config.path, false)?.ok_or("owned host entry changed or missing")?;
        if entry(&raw, config.format)?.as_ref() != Some(&config.installed) {
            return Err("owned host entry changed or missing; preserve owner edits before setup or uninstall".into());
        }
    }
    if platform::saved_data_root(&loc.state)?.as_ref() != Some(&receipt.data_dir) {
        return Err("saved data-root selection changed or missing; preserve the existing database selection".into());
    }
    Ok(())
}

/// Exclusive staged writes plus full expected-byte checks. Rollback preserves concurrent edits.
fn transact(changes: &[Change]) -> Result<()> {
    transact_with(changes, |_| Ok(()))
}
fn transact_with(
    changes: &[Change],
    mut before_write: impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let mut unique = HashSet::new();
    for change in changes {
        if !unique.insert(&change.path) {
            return Err("overlapping setup paths".into());
        }
        if read(&change.path, change.private)? != change.before {
            return Err(
                "file changed during setup planning; no integration changes applied".into(),
            );
        }
    }
    let mut written: Vec<usize> = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        let result: Result<()> = (|| {
            before_write(index)?;
            if read(&change.path, change.private)? != change.before {
                return Err("file changed before setup write".into());
            }
            write_bytes(
                &change.path,
                change.after.as_deref(),
                change.private,
                change.before.as_deref(),
            )?;
            written.push(index);
            Ok(())
        })();
        if let Err(error) = result {
            let mut incomplete = false;
            for index in written.into_iter().rev() {
                let previous = &changes[index];
                let rollback: Result<()> = (|| {
                    if read(&previous.path, previous.private)? != previous.after {
                        return Err("concurrent owner edit preserved".into());
                    }
                    write_bytes(
                        &previous.path,
                        previous.before.as_deref(),
                        previous.private,
                        previous.after.as_deref(),
                    )
                })();
                incomplete |= rollback.is_err();
            }
            return Err(format!(
                "{error}; {}",
                if incomplete {
                    "rollback incomplete; concurrent owner edits preserved, inspect setup status"
                } else {
                    "changes rolled back"
                }
            )
            .into());
        }
    }
    Ok(())
}
fn write_bytes(
    path: &Path,
    bytes: Option<&[u8]>,
    private: bool,
    expected: Option<&[u8]>,
) -> Result<()> {
    write_bytes_with(path, bytes, private, expected, || Ok(()))
}
fn write_bytes_with(
    path: &Path,
    bytes: Option<&[u8]>,
    private: bool,
    expected: Option<&[u8]>,
    before_replace: impl FnOnce() -> Result<()>,
) -> Result<()> {
    checked_path(path, private)?;
    let Some(bytes) = bytes else {
        if read(path, private)?.as_deref() != expected {
            return Err("file changed before setup removal".into());
        }
        fs::remove_file(path)?;
        return Ok(());
    };
    make_dirs(path.parent().ok_or("invalid setup file")?)?;
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce)?;
    let staged = path.with_file_name(format!(".rallysmith-{}.tmp", hex::encode(nonce)));
    let result = (|| {
        let mut file = platform::private_options()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        // Check before writing backup bytes; new files inherit only verified parent rights.
        if private {
            private_storage::check(&staged)?;
        } else {
            private_storage::check_host_file(&staged)?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        before_replace()?;
        if read(path, private)?.as_deref() != expected {
            return Err("file changed during setup staging; owner edit preserved".into());
        }
        replace_file(&staged, path)?;
        Ok(())
    })();
    if staged.try_exists()? {
        let _ = fs::remove_file(&staged);
    }
    result
}
#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}
#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 1 | 8) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
struct SetupLock {
    path: PathBuf,
    _file: fs::File,
}
impl SetupLock {
    fn claim(loc: &Locations) -> Result<Self> {
        make_dirs(&loc.setup_dir())?;
        private_storage::check(&loc.state)?;
        private_storage::check(&loc.setup_dir())?;
        let path = loc.setup_dir().join(".setup-lock");
        let file = platform::private_options().write(true).create_new(true).open(&path).map_err(|_| "setup is locked; verify no setup process is active before removing .setup-lock")?;
        private_storage::check(&path)?;
        Ok(Self { path, _file: file })
    }
}
impl Drop for SetupLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
fn summary(loc: &Locations, receipt: Option<&Receipt>) -> Result<Value> {
    let data = receipt
        .map(|r| r.data_dir.clone())
        .or(platform::saved_data_root(&loc.state)?)
        .map_or_else(|| loc.fallback_data_dir(), Ok)?;
    Ok(
        json!({"installed":receipt.is_some(), "version":VERSION,"home":loc.home,"codexHome":loc.codex,"dataDir":data,
        "hosts":receipt.map(|r|r.hosts.clone()).unwrap_or_default(),"project":receipt.and_then(|r|r.project.clone()),
        "skillRoots":receipt.map(|r|loc.skill_roots(&r.hosts,r.project.as_deref(),r.uses_codex_plugin())).unwrap_or_default(),
        "codexPlugin":receipt.and_then(Receipt::codex_plugin_id),"receiptPath":loc.receipt()}),
    )
}
fn setup(loc: &Locations, options: &Options) -> Result<Receipt> {
    let must_have_receipt =
        options.require_existing_receipt || options.expected_receipt_sha256.is_some();
    let missing_receipt = "a saved setup receipt is required; review setup-status before retrying";
    if must_have_receipt && !loc.receipt().try_exists()? {
        return Err(missing_receipt.into());
    }
    let executable = std::env::current_exe()?;
    let _lock = SetupLock::claim(loc)?;
    let old = load_receipt(loc)?;
    if must_have_receipt && old.is_none() {
        return Err(missing_receipt.into());
    }
    if let Some(expected) = &options.expected_receipt_sha256
        && old.as_ref().is_none_or(|(_, actual)| actual != expected)
    {
        return Err("the approved setup receipt changed; run setup again to review it".into());
    }
    let old = old.map(|(receipt, _)| receipt);
    if let Some(old) = &old {
        if options.expected_receipt_sha256.is_some() {
            check_requested(options, old)?;
        }
        validate_owned(loc, old)?;
    }
    #[cfg(windows)]
    if old.is_none()
        && loc
            .home
            .join("AppData/Local/Programs/Rallysmith/installation.json")
            .try_exists()?
        && !(options.replace && options.data_dir.is_some())
    {
        return Err("existing foreign installation preserved; review its data_base and integrations, then select --data-dir explicitly and use --replace".into());
    }
    let hosts = options
        .hosts
        .clone()
        .or_else(|| old.as_ref().map(|r| r.hosts.clone()))
        .unwrap_or_else(|| {
            let mut hosts = vec!["codex".into(), "claude-code".into()];
            if loc.desktop.as_ref().is_some_and(|p| p.exists()) {
                hosts.push("claude-desktop".into());
            }
            hosts
        });
    if let Some(old) = &old {
        if hosts.iter().collect::<HashSet<_>>() != old.hosts.iter().collect::<HashSet<_>>() {
            return Err("changing selected hosts requires uninstall first".into());
        }
    }
    for host in &hosts {
        loc.config(host)?;
    }
    if options.home.is_none()
        && std::env::var_os("CLAUDE_CONFIG_DIR").is_some()
        && hosts.iter().any(|h| h == "claude-code")
    {
        return Err("CLAUDE_CONFIG_DIR override is unsupported for direct Claude Code setup; use the host plugin or an explicitly isolated --home".into());
    }
    let project = options
        .project
        .clone()
        .or_else(|| old.as_ref().and_then(|r| r.project.clone()));
    let old_plugin = old.as_ref().and_then(Receipt::codex_plugin_id);
    plugin_conflicts(loc, &hosts, project.as_deref(), old_plugin)?;
    let codex_plugin = project.is_none()
        && hosts.iter().any(|h| h == "codex")
        && (old_plugin.is_some() || options.codex_plugin)
        && codex_cli(loc, &["plugin", "add", "--help"])?;
    if old_plugin.is_some() && !codex_plugin {
        return Err("Codex plugin setup requires a Codex CLI that supports plugin add".into());
    }
    if let Some(old) = &old {
        if project != old.project {
            return Err("changing skill scope requires uninstall first".into());
        }
    }
    let data = options
        .data_dir
        .clone()
        .or_else(|| old.as_ref().map(|r| r.data_dir.clone()))
        .or(platform::saved_data_root(&loc.state)?)
        .or_else(|| {
            if options.home.is_none() {
                std::env::var_os("RALLYSMITH_DATA_DIR").map(PathBuf::from)
            } else {
                None
            }
        })
        .map_or_else(|| loc.fallback_data_dir(), Ok)?;
    valid_path(&data)?;
    for ancestor in data.ancestors() {
        if ancestor.join(".git").exists() {
            return Err("data directory must be outside repositories".into());
        }
    }
    private_storage::check_host_parents(data.parent().ok_or("invalid data directory")?)?;
    if fs::symlink_metadata(&data).is_ok() {
        private_storage::check(&data)?;
    }
    if let Some(old) = &old {
        if old.data_dir != data {
            return Err("setup cannot change the existing data directory".into());
        }
    }
    let roots = loc.skill_roots(&hosts, project.as_deref(), codex_plugin);
    let mut desired_files = skill_files(&roots);
    if codex_plugin {
        desired_files.extend(plugin_files(loc, &data)?);
    }
    let allowed: HashSet<_> = desired_files.iter().map(|(p, _)| p.clone()).collect();
    if codex_plugin {
        check_skill_tree(&loc.catalog(), &allowed)?;
    }
    for root in &roots {
        for name in [
            "start-team",
            "scoped-delegation",
            "team-coordination",
            "independent-review",
            "submission-handoff",
        ] {
            let legacy = root.join(name).join("SKILL.md");
            if read(&legacy, false)?.is_some_and(|b| {
                String::from_utf8_lossy(&b)
                    .to_lowercase()
                    .contains("rallysmith")
            }) {
                return Err("existing legacy Rallysmith skill requires explicit migration".into());
            }
            check_skill_tree(&root.join(format!("rallysmith-{name}")), &allowed)?;
        }
    }
    let mut receipt = Receipt {
        schema: 1,
        owner: "rallysmith-native".into(),
        version: VERSION.into(),
        home: loc.home.clone(),
        codex_home: loc.codex.clone(),
        data_dir: data.clone(),
        hosts: hosts.clone(),
        project,
        files: vec![],
        configs: vec![],
    };
    let mut changes = Vec::new();
    for host in &hosts {
        let (path, mut format) = loc.config(host)?;
        if host == "codex" && codex_plugin {
            format = Format::CodexPlugin;
        }
        let current = read(&path, false)?;
        let previous = entry(current.as_deref().unwrap_or_default(), format)?;
        let managed = old
            .as_ref()
            .and_then(|r| r.configs.iter().find(|c| c.path == path));
        if previous.is_some() && managed.is_none() && !options.replace {
            return Err(
                "Rallysmith MCP conflict; review the existing entry before --replace".into(),
            );
        }
        let migrating_review = format == Format::ClaudeReview
            && managed.is_some_and(|config| config.format == Format::Json);
        if migrating_review
            && json_document(current.as_deref().unwrap_or_default())?["mcpServers"]
                .get(CONNECTOR_NAME)
                .is_some()
        {
            return Err(
                "Rallysmith Review connector already exists; resolve the conflict before setup"
                    .into(),
            );
        }
        check_other_entries(current.as_deref().unwrap_or_default(), format)?;
        if format == Format::CodexPlugin && old_plugin != Some(CODEX_PLUGIN) {
            let doc = toml_document(current.as_deref().unwrap_or_default())?;
            if CODEX_ENTRIES[..2]
                .iter()
                .any(|(table, key)| doc.get(table).and_then(|value| value.get(key)).is_some())
            {
                return Err("Rallysmith Codex plugin registration already exists; remove it in Codex before setup".into());
            }
        }
        let requested = if format == Format::CodexPlugin {
            codex_registration(loc)?
        } else {
            desired_entry(host, &data, &executable, format)?
        };
        let current_bytes = current.as_deref().unwrap_or_default();
        let written = if managed.is_some_and(|c| c.format == Format::LegacyCodexPlugin) {
            let migrated = set_entry(current_bytes, Format::LegacyCodexPlugin, None)?;
            set_entry(&migrated, format, Some(&requested))?
        } else {
            set_entry(current_bytes, format, Some(&requested))?
        };
        let installed = entry(&written, format)?.ok_or("missing generated entry")?;
        let original = if let Some(config) = managed {
            let current_unowned = set_entry(current_bytes, config.format, None)?;
            let original_unowned = set_entry(
                config.original.as_deref().unwrap_or_default(),
                config.format,
                None,
            )?;
            let matches_previous_write = config.format != Format::LegacyCodexPlugin
                && current_unowned == set_entry(&config.written, config.format, None)?;
            if current_unowned == original_unowned || matches_previous_write {
                config.original.clone()
            } else {
                // A later uninstall must retain host settings added before this update.
                Some(set_entry(
                    current_bytes,
                    config.format,
                    config.previous.as_deref(),
                )?)
            }
        } else {
            current.clone()
        };
        let previous = managed.map(|c| c.previous.clone()).unwrap_or(previous);
        let previous = if migrating_review {
            previous
                .map(|entry| -> Result<_> {
                    let entry: Box<RawValue> = serde_json::from_str(&entry)?;
                    Ok(serde_json::to_string(&BTreeMap::from([(
                        "rallysmith",
                        entry,
                    )]))?)
                })
                .transpose()?
        } else {
            previous
        };
        receipt.configs.push(OwnedConfig {
            path: path.clone(),
            format,
            previous,
            original,
            installed,
            written: written.clone(),
        });
        if current.as_ref() != Some(&written) {
            changes.push(Change {
                path,
                before: current,
                after: Some(written),
                private: false,
            });
        }
    }
    let retired: Vec<_> = old
        .iter()
        .flat_map(|r| &r.files)
        .filter(|f| !allowed.contains(&f.path))
        .collect();
    for file in &retired {
        changes.push(Change {
            path: file.path.clone(),
            before: read(&file.path, false)?,
            after: file.previous.clone(),
            private: false,
        });
    }
    for (path, bytes) in desired_files {
        let current = read(&path, false)?;
        let managed = old
            .as_ref()
            .and_then(|r| r.files.iter().find(|f| f.path == path));
        if current.is_some() && managed.is_none() && !options.replace {
            return Err("skill file conflict; review before --replace".into());
        }
        receipt.files.push(OwnedFile {
            path: path.clone(),
            sha256: digest(&bytes),
            previous: managed
                .map(|f| f.previous.clone())
                .unwrap_or(current.clone()),
        });
        if current.as_ref() != Some(&bytes) {
            changes.push(Change {
                path,
                before: current,
                after: Some(bytes),
                private: false,
            });
        }
    }
    let selection = serde_json::to_vec_pretty(&json!({"schema":1,"data_dir":data}))?;
    let selection_before = read(&loc.selection(), true)?;
    if selection_before.as_ref() != Some(&selection) {
        changes.push(Change {
            path: loc.selection(),
            before: selection_before,
            after: Some(selection),
            private: true,
        });
    }
    // The receipt contains byte arrays for exact rollback, including both
    // versions of each host config. Keep the JSON compact to limit overhead.
    let receipt_bytes = serde_json::to_vec(&receipt)?;
    if receipt_bytes.len() > 4 * 1024 * 1024 {
        return Err(
            "setup backup receipt would exceed the size limit; no integration changes applied"
                .into(),
        );
    }
    changes.push(Change {
        path: loc.receipt(),
        before: read(&loc.receipt(), true)?,
        after: Some(receipt_bytes),
        private: true,
    });
    if loc.windows_mailbox_dir().as_ref() == Some(&data) {
        // Create the private parent from setup's account context. Claude Desktop
        // may reject the permissions it sees on LocalAppData during MCP startup.
        let parent = data.parent().ok_or("invalid data directory")?;
        make_dirs(parent)?;
        private_storage::check(parent)?;
        make_dirs(&data)?;
        private_storage::check(&data)?;
    }
    transact_with(&changes, |index| {
        if codex_plugin
            && index + 1 == changes.len()
            && !codex_cli(loc, &["plugin", "add", CODEX_PLUGIN, "--json"])?
        {
            return Err("Codex could not install Rallysmith from the local marketplace".into());
        }
        Ok(())
    })?;
    if old_plugin == Some(LEGACY_CODEX_PLUGIN)
        && !codex_cli(loc, &["plugin", "remove", LEGACY_CODEX_PLUGIN, "--json"]).unwrap_or(false)
    {
        eprintln!(
            "Rallysmith updated its Codex registration. Codex could not clear the old plugin cache."
        );
    }
    if !retired.is_empty() {
        prune_empty_dirs(
            retired.into_iter().map(|file| &file.path),
            &[loc.codex.join("skills")],
        )?;
    }
    Ok(receipt)
}
fn uninstall(loc: &Locations, options: &Options) -> Result<Value> {
    if !loc.receipt().try_exists()? {
        let data =
            platform::saved_data_root(&loc.state)?.map_or_else(|| loc.fallback_data_dir(), Ok)?;
        return Ok(json!({"removed":false,"dataPreserved":data}));
    }
    let _lock = SetupLock::claim(loc)?;
    let (receipt, _) = load_receipt(loc)?.ok_or("setup receipt disappeared")?;
    check_requested(options, &receipt)?;
    validate_owned(loc, &receipt)?;
    let mut changes = Vec::new();
    for config in &receipt.configs {
        let current = read(&config.path, false)?;
        let after = if current.as_ref() == Some(&config.written) {
            config.original.clone()
        } else {
            let updated = set_entry(
                current.as_deref().ok_or("missing host configuration")?,
                config.format,
                config.previous.as_deref(),
            )?;
            // Restore only the owned entry when unrelated host fields changed.
            Some(updated)
        };
        changes.push(Change {
            path: config.path.clone(),
            before: current,
            after,
            private: false,
        });
    }
    for file in &receipt.files {
        changes.push(Change {
            path: file.path.clone(),
            before: read(&file.path, false)?,
            after: file.previous.clone(),
            private: false,
        });
    }
    changes.push(Change {
        path: loc.receipt(),
        before: read(&loc.receipt(), true)?,
        after: None,
        private: true,
    });
    transact(&changes)?;
    let codex_plugin = receipt.uses_codex_plugin();
    let mut roots = loc.skill_roots(&receipt.hosts, receipt.project.as_deref(), codex_plugin);
    if codex_plugin {
        roots.push(loc.codex.clone());
    }
    prune_empty_dirs(receipt.files.iter().map(|file| &file.path), &roots)?;
    if let Some(plugin_id) = receipt.codex_plugin_id()
        && !codex_cli(loc, &["plugin", "remove", plugin_id, "--json"]).unwrap_or(false)
    {
        eprintln!(
            "Rallysmith removed its Codex registration. Codex could not clear the plugin cache."
        );
    }
    Ok(json!({"removed":true,"dataPreserved":receipt.data_dir}))
}

fn prune_empty_dirs<'a>(files: impl Iterator<Item = &'a PathBuf>, roots: &[PathBuf]) -> Result<()> {
    let mut dirs = HashSet::new();
    for file in files {
        let mut dir = file.parent();
        while let Some(path) = dir {
            if roots.iter().any(|root| path == root) {
                break;
            }
            dirs.insert(path.to_path_buf());
            dir = path.parent();
        }
    }
    let mut dirs: Vec<_> = dirs.into_iter().collect();
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        match fs::remove_dir(dir) {
            Ok(()) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
                ) =>
            {
                ()
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn check_requested(options: &Options, receipt: &Receipt) -> Result<()> {
    if options
        .data_dir
        .as_ref()
        .is_some_and(|d| d != &receipt.data_dir)
        || options
            .project
            .as_ref()
            .is_some_and(|p| Some(p) != receipt.project.as_ref())
        || options.hosts.as_ref().is_some_and(|h| {
            h.iter().collect::<HashSet<_>>() != receipt.hosts.iter().collect::<HashSet<_>>()
        })
    {
        return Err("requested setup locations or hosts differ from the saved registration".into());
    }
    Ok(())
}
fn registered_apps<'a>(hosts: impl Iterator<Item = &'a str>) -> String {
    hosts
        .map(|host| match host {
            "codex" => "Codex",
            "claude-code" => "Claude Code",
            "claude-desktop" => "Claude Desktop",
            label => label,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(crate) fn command(args: &[String]) -> Result<bool> {
    let Some(command) = args.get(1).map(String::as_str) else {
        return Ok(false);
    };
    if matches!(command, "--help" | "-h") {
        terminal_output::message(
            "Command guide",
            concat!(
                "  Installation\n",
                "    setup         Register Rallysmith with your apps\n",
                "    setup-status  Show registered apps and mailbox location\n",
                "    uninstall     Remove Rallysmith and keep mailbox data\n\n",
                "  Dashboard\n",
                "    --desktop     Open the desktop dashboard (alias --ui)\n",
                "    --web         Open the browser dashboard [--port PORT] [--no-open]\n\n",
                "  Agent connections and version\n",
                "    codex         Start the Codex MCP server\n",
                "    claude-code   Start the Claude Code MCP server\n",
                "    claude-review Start the Claude Desktop review connector\n",
                "    --version     Print the installed version\n\n",
                "  Setup options\n",
                "    --hosts codex,claude-code,claude-desktop\n",
                "    --home ABS  --codex-home ABS  --data-dir ABS  --project ABS  --replace\n",
            ),
            Some("Use --json after a command to get its machine-readable result."),
        )?;
        return Ok(true);
    }
    if command == "--version" && args.len() == 2 {
        println!("{VERSION}");
        return Ok(true);
    }
    if !matches!(command, "setup" | "setup-status" | "uninstall") {
        return Ok(false);
    }
    let options = Options::parse(&args[2..])?;
    if options.require_existing_receipt && command != "setup" {
        return Err("--require-existing-receipt is only supported by setup".into());
    }
    if options.expected_receipt_sha256.is_some() && command != "setup" {
        return Err("--expected-receipt-sha256 is only supported by setup".into());
    }
    let loc = Locations::new(&options)?;
    let value = match command {
        "setup" => {
            let receipt = setup(&loc, &options)?;
            if !options.json && terminal_output::human() {
                let apps = registered_apps(receipt.hosts.iter().map(String::as_str));
                let mailbox = terminal_output::literal(&receipt.data_dir.to_string_lossy());
                let restart = if receipt.uses_codex_plugin() {
                    "Restart the configured apps. Find Rallysmith under Plugins in Codex."
                } else if options.codex_plugin
                    && receipt.project.is_none()
                    && receipt.hosts.iter().any(|host| host == "codex")
                {
                    "Codex is registered directly. Plugin installation requires a newer Codex CLI on PATH."
                } else {
                    "Restart the configured apps to load Rallysmith."
                };
                terminal_output::message(
                    "✓ Setup complete",
                    &format!("  Apps     {apps}\n  Mailbox  {mailbox}"),
                    Some(restart),
                )?;
                return Ok(true);
            }
            summary(&loc, Some(&receipt))?
        }
        "uninstall" => uninstall(&loc, &options)?,
        _ => {
            let receipt = load_receipt(&loc)?;
            if let Some((r, _)) = &receipt {
                check_requested(&options, r)?;
                validate_owned(&loc, r)?;
            }
            let mut status = summary(&loc, receipt.as_ref().map(|(receipt, _)| receipt))?;
            if let Some((_, sha256)) = receipt {
                status["receiptSha256"] = sha256.into();
            }
            status
        }
    };
    if !options.json && terminal_output::human() {
        let removed = value["removed"] == true;
        let installed = value["installed"] == true;
        if command == "uninstall" {
            let title = if removed {
                "✓ Integration removed"
            } else {
                "No integration to remove"
            };
            let mailbox =
                terminal_output::literal(value["dataPreserved"].as_str().unwrap_or_default());
            terminal_output::message(
                title,
                &format!("  Mailbox kept  {mailbox}"),
                Some(
                    "If installed with npm, run rallysmith uninstall from your terminal to remove the command too.",
                ),
            )?;
        } else {
            let title = if installed {
                "Setup is active"
            } else {
                "Setup is inactive"
            };
            let apps = registered_apps(
                value["hosts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
            let mailbox = terminal_output::literal(value["dataDir"].as_str().unwrap_or_default());
            let apps = if apps.is_empty() { "None" } else { &apps };
            let next = (!installed).then_some("Run rallysmith setup to register your apps.");
            let mut details = format!("  Apps     {apps}\n  Mailbox  {mailbox}");
            if let Some(project) = value["project"].as_str() {
                details.push_str(&format!(
                    "\n  Project  {}",
                    terminal_output::literal(project)
                ));
            }
            terminal_output::message(title, &details, next)?;
        }
        return Ok(true);
    }
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let mut nonce = [0; 16];
            getrandom::fill(&mut nonce).unwrap();
            let path =
                std::env::temp_dir().join(format!("rallysmith-setup-unit-{}", hex::encode(nonce)));
            private_storage::create_new(&path).unwrap();
            Self(path)
        }
        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            write_bytes(&path, Some(bytes), true, None).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn malformed_config_errors_do_not_include_private_source() {
        let json = b"{\"private\":\"SYNTHETIC-PRIVATE-SENTINEL\", broken}";
        let toml = b"private='SYNTHETIC-PRIVATE-SENTINEL'\n[mcp_servers\n";
        for (raw, format) in [
            (json.as_slice(), Format::Json),
            (toml.as_slice(), Format::Toml),
        ] {
            let error = entry(raw, format).unwrap_err().to_string();
            assert!(!error.contains("SYNTHETIC-PRIVATE-SENTINEL"));
        }
    }
    #[test]
    fn direct_codex_entry_matches_pre_plugin_receipts() {
        let raw = b"[mcp_servers]\nrallysmith = { command = 'rallysmith', args = [\"codex\"] }\n";
        let saved =
            "mcp_servers = { rallysmith = { command = 'rallysmith', args = [\"codex\"] }}\n";
        assert_eq!(entry(raw, Format::Toml).unwrap().as_deref(), Some(saved));
    }
    #[test]
    fn toml_escaped_keys_dotted_keys_and_arrays_preserve_unrelated_fields() {
        let raw=b"# owner comment\nmodel = 'other'\n[mcp_servers.\"rally\\u0073mith\"]\ncommand = 'original'\n[[skills.config]]\npath='/keep/me'\nenabled=true\n";
        let previous = entry(raw, Format::Toml).unwrap().unwrap();
        let executable = std::env::current_exe().unwrap();
        let desired =
            desired_entry("codex", &std::env::temp_dir(), &executable, Format::Toml).unwrap();
        let changed = set_entry(raw, Format::Toml, Some(&desired)).unwrap();
        assert!(
            text(&changed)
                .unwrap()
                .contains("# owner comment\nmodel = 'other'")
        );
        assert!(
            text(&changed)
                .unwrap()
                .contains("[[skills.config]]\npath='/keep/me'\nenabled=true\n")
        );
        let restored = set_entry(&changed, Format::Toml, Some(&previous)).unwrap();
        assert!(
            entry(&restored, Format::Toml)
                .unwrap()
                .unwrap()
                .contains("original")
        );
        assert!(toml_document(&restored).unwrap().get("skills").is_some());
        let dotted = b"mcp_servers.rallysmith.command='original'\nother='keep'\n";
        let changed = set_entry(dotted, Format::Toml, Some(&desired)).unwrap();
        assert_eq!(
            toml_document(&changed).unwrap()["other"].as_str(),
            Some("keep")
        );
    }
    #[test]
    fn planning_change_aborts_before_any_setup_write() {
        let f = Fixture::new();
        let first = f.file("first", b"initial");
        let second = f.file("second", b"initial");
        let changes = [
            Change {
                path: first.clone(),
                before: Some(b"initial".to_vec()),
                after: Some(b"setup".to_vec()),
                private: true,
            },
            Change {
                path: second.clone(),
                before: Some(b"stale".to_vec()),
                after: Some(b"setup".to_vec()),
                private: true,
            },
        ];
        assert!(
            transact(&changes)
                .unwrap_err()
                .to_string()
                .contains("planning")
        );
        assert_eq!(fs::read(first).unwrap(), b"initial");
        assert_eq!(fs::read(second).unwrap(), b"initial");
    }
    #[test]
    fn transaction_failure_restores_exact_bytes_and_removes_new_files() {
        let f = Fixture::new();
        let first = f.file("first", b"owner bytes");
        let second = f.0.join("new");
        let changes = [
            Change {
                path: first.clone(),
                before: Some(b"owner bytes".to_vec()),
                after: Some(b"setup".to_vec()),
                private: true,
            },
            Change {
                path: second.clone(),
                before: None,
                after: Some(b"new".to_vec()),
                private: true,
            },
            Change {
                path: f.0.join("fail"),
                before: None,
                after: Some(b"fail".to_vec()),
                private: true,
            },
        ];
        let error = transact_with(&changes, |index| {
            if index == 2 {
                Err("injected write failure".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(error.to_string().contains("changes rolled back"));
        assert_eq!(fs::read(first).unwrap(), b"owner bytes");
        assert!(!second.exists());
    }
    #[test]
    fn rollback_preserves_concurrent_owner_edit() {
        let f = Fixture::new();
        let first = f.file("first", b"initial");
        let changes = [
            Change {
                path: first.clone(),
                before: Some(b"initial".to_vec()),
                after: Some(b"setup".to_vec()),
                private: true,
            },
            Change {
                path: f.0.join("fail"),
                before: None,
                after: Some(b"new".to_vec()),
                private: true,
            },
        ];
        let error = transact_with(&changes, |index| {
            if index == 1 {
                fs::write(&first, b"owner edit")?;
                Err("injected failure".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("concurrent owner edits preserved")
        );
        assert_eq!(fs::read(first).unwrap(), b"owner edit");
    }
    #[test]
    fn owner_edit_during_staging_survives_replacement() {
        let f = Fixture::new();
        let target = f.file("config", b"initial");
        let error = write_bytes_with(&target, Some(b"setup"), true, Some(b"initial"), || {
            fs::write(&target, b"host saved")?;
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("during setup staging"));
        assert_eq!(fs::read(&target).unwrap(), b"host saved");
        assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1);
    }
}
