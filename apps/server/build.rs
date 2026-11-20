use std::{env, fs, io, path::Path};

const SKILL_FILES: &str = include_str!("../../packages/skills-files.txt");

fn main() {
    println!("cargo:rerun-if-changed=../../packages/skills-files.txt");
    let manifest = env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory unavailable");
    let bundle = Path::new(&manifest).join("../../dist/native-resources");
    let out = env::var_os("OUT_DIR").expect("Cargo output directory unavailable");
    if let Err(error) = stage_resources(&bundle, Path::new(&out)) {
        panic!(
            "Cannot embed Rallysmith native resources: {error}. Run `npm run build:resources` at the repository root to prepare dist/native-resources before building the native app."
        );
    }
}

fn resource_error(path: &Path, detail: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{}: {detail}", path.display()))
}

fn read_resource(path: &Path) -> io::Result<String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        resource_error(path, format!("required resource unavailable ({error})"))
    })?;
    if !metadata.file_type().is_file() {
        return Err(resource_error(
            path,
            "expected a regular UTF-8 resource file",
        ));
    }
    fs::read_to_string(path).map_err(|error| resource_error(path, error))
}

fn stage_resources(bundle: &Path, out: &Path) -> io::Result<()> {
    println!("cargo:rerun-if-changed={}", bundle.display());
    let mut resources: Vec<String> = [
        "dashboard/runtime.html",
        "dashboard/runtime.js",
        "brand/rallysmith-icon.svg",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    resources.extend(
        SKILL_FILES
            .lines()
            .map(|relative| format!("skills/{relative}")),
    );
    let destination = out.join("native-resources");
    for relative in resources {
        let source = bundle.join(&relative);
        let content = read_resource(&source)?;
        println!("cargo:rerun-if-changed={}", source.display());
        let target = destination.join(relative);
        fs::create_dir_all(target.parent().expect("resource has parent"))?;
        fs::write(target, content)?;
    }
    let mut generated = String::from("const SKILLS: &[(&str, &str)] = &[\n");
    for relative in SKILL_FILES.lines() {
        let embedded = format!("/native-resources/skills/{relative}");
        generated.push_str(&format!(
            "    ({relative:?}, include_str!(concat!(env!(\"OUT_DIR\"), {embedded:?}))),\n"
        ));
    }
    generated.push_str("];\n");
    fs::write(out.join("skills.rs"), generated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = env::temp_dir().join(format!(
                "rallysmith-build-resources-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, relative: &str, content: &str) {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn bundle(&self) -> PathBuf {
            for relative in SKILL_FILES.lines() {
                self.write(&format!("bundle/skills/{relative}"), relative);
            }
            self.write("bundle/dashboard/runtime.html", "<html><!--APP--></html>");
            self.write("bundle/dashboard/runtime.js", "console.log('ready');");
            self.write("bundle/brand/rallysmith-icon.svg", "<svg/>");
            self.0.join("bundle")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn embeds_only_the_listed_skill_files() {
        let fixture = Fixture::new();
        let bundle = fixture.bundle();
        fixture.write("bundle/skills/start-team/.env", "ignored fixture");
        fixture.write(
            "bundle/skills/start-team/references/local-note.md",
            "local fixture",
        );
        let out = fixture.0.join("out");
        stage_resources(&bundle, &out).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("native-resources/skills/start-team/assets/icon.svg"))
                .unwrap(),
            "start-team/assets/icon.svg"
        );
        let generated = fs::read_to_string(out.join("skills.rs")).unwrap();
        for relative in SKILL_FILES.lines() {
            assert!(generated.contains(&format!("({relative:?},")));
        }
        assert!(!generated.contains(".env"));
        assert!(!generated.contains("local-note.md"));
        assert!(!out.join("native-resources/skills/start-team/.env").exists());
        assert!(
            !out.join("native-resources/skills/start-team/references/local-note.md")
                .exists()
        );
        assert!(generated.contains("env!(\"OUT_DIR\")"));
        assert!(!generated.contains(&bundle.display().to_string()));
        stage_resources(&bundle, &out).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("skills.rs")).unwrap(),
            generated
        );
    }

    #[test]
    fn missing_required_input_reports_the_resource_path() {
        let fixture = Fixture::new();
        let bundle = fixture.bundle();
        fs::remove_file(bundle.join("dashboard/runtime.js")).unwrap();
        let error = stage_resources(&bundle, &fixture.0.join("out")).unwrap_err();
        assert!(error.to_string().contains("runtime.js"));
        assert!(error.to_string().contains("required resource unavailable"));
    }

    #[test]
    fn rejects_non_utf8_skill_assets() {
        let fixture = Fixture::new();
        let bundle = fixture.bundle();
        fs::write(bundle.join("skills/start-team/assets/icon.svg"), [0xff]).unwrap();
        let error = stage_resources(&bundle, &fixture.0.join("out")).unwrap_err();
        assert!(error.to_string().contains("icon.svg"));
    }

    #[test]
    fn requires_every_skill_entrypoint() {
        let fixture = Fixture::new();
        let bundle = fixture.bundle();
        fs::remove_file(bundle.join("skills/submission-handoff/SKILL.md")).unwrap();
        let error = stage_resources(&bundle, &fixture.0.join("out")).unwrap_err();
        assert!(error.to_string().contains("submission-handoff"));
        assert!(error.to_string().contains("SKILL.md"));
    }
}
