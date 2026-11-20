//! Human-facing command results. Piped results retain their existing JSON contract.
use crate::ui_terminal::{UiTerminal, paint, terminal_colors};
use serde_json::Value;
use std::{
    fmt::Write as _,
    io::{self, IsTerminal, Write},
    sync::OnceLock,
};

static JSON: OnceLock<bool> = OnceLock::new();

pub(super) fn configure(args: &mut Vec<String>) {
    let command = args.get(1).map(String::as_str).unwrap_or_default();
    let reports = (command.ends_with("-local") && !command.starts_with("serve-"))
        || command == "team-presets";
    let json = reports && args.len() > 2 && args.last().is_some_and(|arg| arg == "--json");
    if json {
        args.pop();
    }
    let _ = JSON.set(json);
}

fn explicit_json() -> bool {
    JSON.get().copied().unwrap_or(false)
}

pub(super) fn human() -> bool {
    !explicit_json() && io::stdout().is_terminal()
}

pub(super) fn prompt_output() -> Box<dyn Write> {
    if explicit_json() {
        Box::new(io::stderr())
    } else {
        Box::new(io::stdout())
    }
}

pub(super) fn report(title: &str, value: Value) -> io::Result<()> {
    if human() {
        message(title, &details(&value, 0), None)
    } else {
        writeln!(io::stdout().lock(), "{value}")
    }
}

pub(super) fn message(title: &str, body: &str, next: Option<&str>) -> io::Result<()> {
    let terminal = UiTerminal::for_output();
    let colors = terminal_colors(terminal.supports_colors());
    let mut output = io::stdout().lock();
    writeln!(
        output,
        "\n  {} {}  {}",
        paint("Rallysmith", "1;33", colors),
        paint(env!("CARGO_PKG_VERSION"), "2", colors),
        paint(
            title,
            if title.starts_with('✓') {
                "1;32"
            } else {
                "1;36"
            },
            colors
        ),
    )?;
    if !body.is_empty() {
        writeln!(output, "\n{}", body.trim_end())?;
    }
    if let Some(next) = next {
        writeln!(output, "\n  {next}")?;
    }
    writeln!(output)?;
    output.flush()
}

pub(super) fn error(error: &dyn std::error::Error) {
    let message = error.to_string();
    let mut output = io::stderr().lock();
    let colors = terminal_colors(cfg!(unix) && output.is_terminal());
    let _ = writeln!(output, "{}", paint("Rallysmith error", "1;31", colors),);
    for line in message.lines() {
        let _ = writeln!(output, "  {}", literal(line));
    }
}

pub(super) fn literal(text: &str) -> String {
    text.replace(
        |ch: char| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        },
        "�",
    )
}

fn label(key: &str) -> String {
    let key = literal(key).replace('_', " ");
    let mut chars = key.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{rest}", first.to_uppercase(), rest = chars.as_str())
    })
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => literal(text),
        Value::Bool(true) => "Yes".to_owned(),
        Value::Bool(false) => "No".to_owned(),
        Value::Null => "—".to_owned(),
        _ => value.to_string(),
    }
}

pub(super) fn details(value: &Value, depth: usize) -> String {
    let indent = "  ".repeat(depth + 1);
    let mut text = String::new();
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                if depth == 0 && key == "ok" && field == &Value::Bool(true) {
                    continue;
                }
                let label = label(key);
                if let Value::String(state) = field
                    && key == "state"
                {
                    let _ = writeln!(text, "{indent}{label}  {}", self::label(state));
                } else if field.is_object() || field.is_array() {
                    let _ = writeln!(text, "{indent}{label}");
                    text.push_str(&details(field, depth + 1));
                } else {
                    let _ = writeln!(text, "{indent}{label}  {}", scalar(field));
                }
            }
        }
        Value::Array(items) => {
            if items.is_empty() {
                let _ = writeln!(text, "{indent}None");
            }
            for (index, item) in items.iter().enumerate() {
                if item.is_object() || item.is_array() {
                    let _ = writeln!(text, "{indent}{}.", index + 1);
                    text.push_str(&details(item, depth + 1));
                } else {
                    let _ = writeln!(text, "{indent}• {}", scalar(item));
                }
            }
        }
        _ => {
            let _ = writeln!(text, "{indent}{}", scalar(value));
        }
    }
    text
}
