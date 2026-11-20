# Rallysmith desktop

This Tauri app opens the existing dashboard in the operating system's webview. The Rust server owns the database and the dashboard session. The desktop window accepts the private session link over stdin and can navigate only within that local origin. The page has no Tauri permissions or plugins.

From the repository root, run `npm run build` to compile both executables into `apps/server/target/debug/`. Run the resulting `rallysmith --desktop` or `rallysmith --ui`. The platform package ships the two executables in the same directory.

Desktop mode uses WebView2 on Windows, the macOS system webview, and WebKitGTK 4.1 on Linux. See the [Tauri system requirements](https://v2.tauri.app/start/prerequisites/#system-dependencies) for development prerequisites. The [distribution guide](../../docs/distribution.md) covers building and testing the npm package.
