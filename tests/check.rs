//! Runs `yk-nudge check` against a settings file.

use std::{fs, path::Path, process::Command};

fn check(settings: &str, args: &[&str]) -> (Option<i32>, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "check-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir_all(dir.join("yk-nudge")).unwrap();
    fs::write(dir.join("yk-nudge/config.toml"), settings).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yk-nudge"))
        .arg("check")
        .args(args)
        .env("XDG_CONFIG_HOME", &dir)
        .env_remove("GH_REPO")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    (out.status.code(), text)
}

#[test]
fn prints_the_decision_and_the_rule_behind_it() {
    let settings = "[[repo]]\nmatch = \"me/*\"\npreset = \"internal\"\nrelease = \"block\"\n";
    let (code, text) = check(settings, &["gh pr merge 1 -R me/app"]);
    assert_eq!(code, Some(0));
    assert!(text.starts_with("allow\n"), "{text}");
    assert!(
        text.contains("me/app") && text.contains("me/* (internal)"),
        "{text}"
    );

    let (_, text) = check(settings, &["gh release create v1 -R me/app"]);
    assert!(text.starts_with("block\n"), "{text}");
    let (_, text) = check(settings, &["gh pr merge 1 -R them/app"]);
    assert!(text.starts_with("touch\n"), "{text}");
    let (_, text) = check(settings, &["ls -la"]);
    assert!(text.starts_with("allow\n  no change"), "{text}");
}

#[test]
fn broken_settings_need_a_touch() {
    let (code, text) = check("[[repo]]\nmatch = 1\n", &["gh pr merge 1 -R me/app"]);
    assert_eq!(code, Some(0));
    assert!(
        text.starts_with("touch\n") && text.contains("broken"),
        "{text}"
    );
}

#[test]
fn needs_a_command_and_a_real_folder() {
    assert_eq!(check("", &[]).0, Some(2));
    assert_eq!(
        check("", &["--in", "/no/such/folder", "gh pr merge 1"]).0,
        Some(1)
    );
}
