use super::*;
use crate::exec::workspace::TestDir;
use std::os::unix::fs::symlink;
use std::path::Path;

/// `ws/` with no second path (its work directory is no symlink).
fn at(ws: &Path) -> WsRoot {
    WsRoot {
        path: ws.to_owned(),
        real: None,
    }
}

fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// `ws/` beside an `outside/` holding `keep`.
fn setup() -> (TestDir, PathBuf, PathBuf) {
    let dir = TestDir::new("sy-wsfs");
    let ws = dir.0.join("ws");
    let outside = dir.0.join("outside");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep"), "keep").unwrap();
    (dir, ws, outside)
}

fn untouched(outside: &Path) {
    let names: Vec<_> = std::fs::read_dir(outside)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["keep"], "something was written outside");
    assert_eq!(
        std::fs::read_to_string(outside.join("keep")).unwrap(),
        "keep"
    );
}

/// The error names the link that leads out.
fn refused(r: Result<impl std::fmt::Debug, String>, link: &str) {
    let e = r.expect_err(link);
    assert!(
        e.contains(&format!(
            "{link} is a symlink pointing outside the workspace"
        )),
        "{link}: {e}"
    );
}

#[test]
fn files_and_directories_are_created_and_rewritten() {
    let (_d, ws, _) = setup();
    write_file(&at(&ws), "./.claude/agents/r.md", b"one").unwrap();
    write_file(&at(&ws), ".claude/agents/r.md", b"two").unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.join(".claude/agents/r.md")).unwrap(),
        "two"
    );
    assert_eq!(create_dirs(&at(&ws), "a/b").unwrap(), ws.join("a/b"));
    assert_eq!(create_dirs(&at(&ws), ".").unwrap(), ws);
    assert_eq!(existing_dir(&at(&ws), "").unwrap(), ws);
    assert!(is_real_dir(&ws.join("a/b")));
    assert!(existing_dir(&at(&ws), "nope").is_err());
    for bad in ["../x", "/etc/x", "a/../../x", "", "."] {
        assert!(write_file(&at(&ws), bad, b"x").is_err(), "{bad}");
    }
    assert!(create_dirs(&at(&ws), "../x").is_err());
    assert!(existing_dir(&at(&ws), "/etc").is_err());
}

#[test]
fn links_inside_the_workspace_are_used_and_kept() {
    let (_d, ws, _) = setup();
    // `.claude -> config/claude` (made on the way), `.claude/skills -> ../skills`.
    symlink("config/claude", ws.join(".claude")).unwrap();
    write_file(&at(&ws), ".claude/agents/r.md", b"r").unwrap();
    std::fs::create_dir_all(ws.join("skills")).unwrap();
    symlink("../../skills", ws.join("config/claude/skills")).unwrap();
    write_file(&at(&ws), ".claude/skills/x/SKILL.md", b"s").unwrap();
    assert!(ws.join("config/claude/agents/r.md").is_file());
    assert!(ws.join("skills/x/SKILL.md").is_file());
    // An absolute link under `ws/`, a file link, a checkout target and a cwd through a link.
    symlink(ws.join("data"), ws.join("abs")).unwrap();
    symlink("real.json", ws.join(".mcp.json")).unwrap();
    symlink("sub", ws.join("repo")).unwrap();
    write_file(&at(&ws), "abs/f", b"f").unwrap();
    write_file(&at(&ws), ".mcp.json", b"{}").unwrap();
    assert_eq!(create_dirs(&at(&ws), "repo/a").unwrap(), ws.join("sub/a"));
    assert_eq!(existing_dir(&at(&ws), "repo").unwrap(), ws.join("sub"));
    assert!(ws.join("data/f").is_file());
    assert_eq!(std::fs::read_to_string(ws.join("real.json")).unwrap(), "{}");
    for l in [
        ".claude",
        "config/claude/skills",
        "abs",
        ".mcp.json",
        "repo",
    ] {
        assert!(is_link(&ws.join(l)), "{l} is still a link");
    }
}

#[test]
fn links_out_of_the_workspace_are_refused_and_kept() {
    let (_d, ws, outside) = setup();
    symlink("../outside", ws.join(".claude")).unwrap();
    refused(write_file(&at(&ws), ".claude/agents/r.md", b"r"), ".claude");
    refused(
        remove_entries(&at(&ws), ".claude", &["settings.json"]),
        ".claude",
    );
    std::fs::remove_file(ws.join(".claude")).unwrap();
    std::fs::create_dir_all(ws.join(".claude/skills")).unwrap();
    symlink(&outside, ws.join(".claude/agents")).unwrap();
    symlink("../../../outside", ws.join(".claude/skills/x")).unwrap();
    refused(
        write_file(&at(&ws), ".claude/agents/r.md", b"r"),
        ".claude/agents",
    );
    refused(
        write_file(&at(&ws), ".claude/skills/x/SKILL.md", b"s"),
        ".claude/skills/x",
    );
    // A file link, a dangling one (`O_CREAT` would create its target), a chain that leaves
    // only at its second link, a checkout target and a cwd.
    symlink(outside.join("keep"), ws.join(".mcp.json")).unwrap();
    symlink(outside.join("new"), ws.join("dangling")).unwrap();
    symlink("hop", ws.join("chain")).unwrap();
    symlink("..", ws.join("hop")).unwrap();
    symlink(&outside, ws.join("repo")).unwrap();
    refused(write_file(&at(&ws), ".mcp.json", b"{}"), ".mcp.json");
    refused(write_file(&at(&ws), "dangling", b"x"), "dangling");
    refused(write_file(&at(&ws), "chain/x", b"x"), "hop");
    refused(create_dirs(&at(&ws), "repo/sub"), "repo");
    refused(existing_dir(&at(&ws), "repo"), "repo");
    untouched(&outside);
    for l in [
        ".claude/agents",
        ".claude/skills/x",
        ".mcp.json",
        "dangling",
        "repo",
    ] {
        assert!(is_link(&ws.join(l)), "{l} is still a link");
    }
    // A loop ends.
    symlink("loop", ws.join("loop")).unwrap();
    assert!(write_file(&at(&ws), "loop/x", b"x").is_err());
}

#[test]
fn settings_entries_are_removed_and_never_followed() {
    let (_d, ws, outside) = setup();
    remove_entries(&at(&ws), ".claude", &["settings.json"]).unwrap();
    let claude = ws.join(".claude");
    // `settings.json` a directory holding a link out; `settings.local.json` a link out.
    std::fs::create_dir_all(claude.join("settings.json/sub")).unwrap();
    symlink(&outside, claude.join("settings.json/sub/out")).unwrap();
    symlink(outside.join("keep"), claude.join("settings.local.json")).unwrap();
    std::fs::write(claude.join("other"), "x").unwrap();
    let names = ["settings.json", "settings.local.json"];
    remove_entries(&at(&ws), ".claude", &names).unwrap();
    for n in names {
        assert!(std::fs::symlink_metadata(claude.join(n)).is_err(), "{n}");
    }
    assert!(claude.join("other").is_file());
    untouched(&outside);
    // Through an inside `.claude` link: removed from its target.
    std::fs::remove_dir_all(&claude).unwrap();
    std::fs::create_dir_all(ws.join("cfg")).unwrap();
    std::fs::write(ws.join("cfg/settings.json"), "{}").unwrap();
    symlink("cfg", &claude).unwrap();
    remove_entries(&at(&ws), ".claude", &names).unwrap();
    assert!(!ws.join("cfg/settings.json").exists() && is_link(&claude));
}

#[test]
fn what_is_in_the_way_is_refused() {
    let (_d, ws, _) = setup();
    std::fs::write(ws.join("f"), "x").unwrap();
    assert!(
        write_file(&at(&ws), "f/x", b"x").is_err(),
        "a file as a directory"
    );
    std::fs::create_dir_all(ws.join("d/sub")).unwrap();
    assert!(
        write_file(&at(&ws), "d", b"x").is_err(),
        "a directory as the file"
    );
    symlink("d", ws.join("to-d")).unwrap();
    assert!(
        write_file(&at(&ws), "to-d", b"x").is_err(),
        "a link to a directory"
    );
    assert!(ws.join("d/sub").is_dir());
}

#[test]
fn an_absolute_link_by_the_canonical_path_works_under_a_symlinked_work_directory() {
    // `work -> real`: the workspace is known as `work/ws`, a process in it sees `real/ws`.
    let dir = TestDir::new("sy-wsfs");
    let real = dir.0.join("real");
    std::fs::create_dir_all(real.join("ws/data")).unwrap();
    symlink(&real, dir.0.join("work")).unwrap();
    let ws = dir.0.join("work/ws");
    let canonical = real.canonicalize().unwrap().join("ws");
    symlink(canonical.join("data"), ws.join("abs")).unwrap();
    let root = WsRoot {
        path: ws.clone(),
        real: Some(canonical),
    };
    write_file(&root, "abs/f", b"f").unwrap();
    assert!(real.join("ws/data/f").is_file());
    assert!(is_link(&ws.join("abs")));
    // Without the canonical path the same link reads as leading out.
    refused(write_file(&at(&ws), "abs/g", b"g"), "abs");
}
