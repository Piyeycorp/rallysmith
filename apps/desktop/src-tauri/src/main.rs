#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::io::{BufRead, BufReader, Read, Write, stdin, stdout};
use tauri::webview::NewWindowResponse;
use tauri::{Url, WebviewUrl, WebviewWindowBuilder};

fn dashboard_url(line: &str) -> Option<Url> {
    let (host, key) = line.strip_prefix("http://127.0.0.1:")?.split_once("/?k=")?;
    let port = host.parse::<u16>().ok().filter(|port| *port != 0)?;
    if host != port.to_string() || key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Url::parse(line).ok()
}

fn run() -> Result<i32, Box<dyn std::error::Error>> {
    // The server passes its one session URL through a private stdin pipe.
    let mut pipe = BufReader::new(stdin());
    let mut line = String::new();
    if pipe.by_ref().take(128).read_line(&mut line)? == 0 || !line.ends_with('\n') {
        return Err("Start this window with rallysmith --desktop.".into());
    }
    let url = dashboard_url(line.trim_end_matches('\n')).ok_or("Invalid desktop session URL.")?;
    let origin = url.origin();
    let app = tauri::Builder::default()
        .enable_macos_default_menu(false)
        .setup(move |app| {
            let window = WebviewWindowBuilder::new(app, "dashboard", WebviewUrl::External(url))
                .title("Rallysmith")
                .inner_size(1280.0, 800.0)
                .min_inner_size(600.0, 440.0)
                .incognito(true)
                .devtools(false)
                // Let the page's own menu handle the event before suppressing the webview menu.
                .initialization_script(
                    "window.addEventListener('contextmenu', event => event.preventDefault());",
                )
                .on_navigation(move |url| url.origin() == origin)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .build()?;

            std::thread::Builder::new()
                .name("rallysmith-desktop-session".into())
                .spawn(move || {
                    // The server closes the pipe on Stop or if it exits unexpectedly.
                    let _ = pipe.read(&mut [0]);
                    let _ = window.close();
                })?;
            let mut startup = stdout().lock();
            startup.write_all(b"ready\n")?;
            startup.flush()?;
            Ok(())
        })
        .build(tauri::generate_context!())?;
    Ok(app.run_return(|_, _| {}))
}

fn main() -> std::process::ExitCode {
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsStr::new("--version")])
    {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    match run() {
        Ok(0) => std::process::ExitCode::SUCCESS,
        Ok(_) => std::process::ExitCode::FAILURE,
        Err(error) => {
            eprintln!("Could not open the Rallysmith desktop window: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::dashboard_url;

    #[test]
    fn only_the_server_bootstrap_url_is_accepted() {
        let key = "a".repeat(64);
        assert!(dashboard_url(&format!("http://127.0.0.1:1234/?k={key}")).is_some());
        for base in [
            "https://127.0.0.1:1234",
            "http://localhost:1234",
            "http://127.0.0.1:0",
            "http://127.0.0.1:1234@elsewhere.example",
        ] {
            assert!(dashboard_url(&format!("{base}/?k={key}")).is_none());
        }
        assert!(dashboard_url(&format!("http://127.0.0.1:1234/?k={key}&other=1")).is_none());
    }
}
