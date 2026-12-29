//! A command's pack checks (Fáze 4): its shape converts, every static rule of
//! `command::check_def` holds, and every setup instance travels with it. Whether that
//! instance's authorization is `token` or `app` is not in a pack; `resolve` checks it. `vars`
//! are only names: the values are set in the importing scope.

use crate::model::Scope;
use crate::pack::{Pack, PackCommand};

use super::super::convert;
use super::ValidationError;

pub(super) fn validate_command(
    errors: &mut Vec<ValidationError>,
    pack: &Pack,
    slug: &str,
    command: &PackCommand,
) {
    let push = |errors: &mut Vec<ValidationError>, message: String| {
        errors.push(ValidationError::Command {
            slug: slug.to_owned(),
            message,
        })
    };
    if let Some(message) = command.removed_key() {
        push(errors, message.to_owned());
    }
    let setup = crate::model::setup::setup_instances(&command.setup);
    for instance in &setup {
        if !pack.instances.contains_key(instance) {
            push(
                errors,
                format!("setup names instance {instance:?}, which is not in this pack"),
            );
        }
    }
    let Ok(parsed) = convert::parse_slug(slug) else {
        return; // `check_slug` already reported it.
    };
    match convert::command_from_pack(Scope::Space, parsed, command) {
        Ok(def) => {
            for message in crate::command::check_def(&def) {
                push(errors, message);
            }
        }
        Err(e) => push(errors, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use crate::pack::{Pack, validate};

    fn pack(extra: &str) -> Pack {
        let yaml = format!(
            r#"
version: 2
services:
  svc: {{base_url: "https://svc.example.com/", origin_allowlist: ["https://svc.example.com"], timeout_ms: 1000, max_concurrency: 1, max_response_bytes: 1000}}
instances:
  svc-inst: {{service: svc}}
{extra}
"#
        );
        serde_norway::from_str(&yaml).expect("pack yaml")
    }

    #[test]
    fn a_command_round_trips_and_validates() {
        let p = pack(
            r#"
commands:
  dig:
    script: ["dig +short \"$name\""]
    runner: {labels: [linux]}
    params: [{name: name, type: string, required: true, pattern: "[a-z.]+"}]
    vars: [TOKEN]
    max_duration_ms: 5000
    queue_ttl_ms: 5000
    output_schema: {}
    setup:
      - checkout: {url: "https://svc.example.com/r.git", ref: main, path: app, auth: svc-inst}
    state: {read: [ci/last], write: [ci/last]}
endpoints:
  ops: {write_ceiling: write, items: [{command: dig}]}
scripts:
  s: {source: "1", commands: [dig], output_schema: {}}
"#,
        );
        assert_eq!(validate(&p), Ok(()));
        let yaml = serde_norway::to_string(&p).expect("yaml");
        let again: Pack = serde_norway::from_str(&yaml).expect("again");
        assert_eq!(again, p);
    }

    #[test]
    fn command_errors_are_reported() {
        let p = pack(
            r#"
commands:
  bad:
    script: []
    runner: {labels: ["Bad"]}
    params: [{name: PATH, type: string}]
    vars: [LD_PRELOAD]
    setup:
      - checkout: {url: "https://svc.example.com/r.git", ref: main, path: app, auth: ghost}
    max_duration_ms: 10
    queue_ttl_ms: 5000
    output_schema: {}
endpoints:
  ro: {items: [{command: bad}]}
scripts:
  s: {source: "1", commands: [missing], output_schema: {}}
"#,
        );
        let errors: Vec<String> = validate(&p)
            .unwrap_err()
            .iter()
            .map(|e| e.to_string())
            .collect();
        let all = errors.join("\n");
        for needle in [
            "commands.bad: setup names instance \"ghost\"",
            "at least one line",
            "runner: label",
            "param \"PATH\" is a reserved",
            "LD_*",
            "max_duration",
            "endpoints.ro: command \"bad\" is declared \"write\", above",
            "scripts.s: commands names \"missing\"",
        ] {
            assert!(all.contains(needle), "{needle:?} not in:\n{all}");
        }
    }

    /// Rozhodnutí 12/Q1: `env_from` is refused by name, never silently dropped.
    #[test]
    fn a_command_with_env_from_is_refused() {
        let p = pack(
            r#"
commands:
  old:
    script: ["true"]
    runner: {labels: []}
    env_from: {TOKEN: svc-inst}
    max_duration_ms: 5000
    queue_ttl_ms: 5000
    output_schema: {}
"#,
        );
        let errors: Vec<String> = validate(&p)
            .unwrap_err()
            .iter()
            .map(|e| e.to_string())
            .collect();
        let all = errors.join("\n");
        assert!(
            all.contains("commands.old: `env_from` was removed") && all.contains("`vars`"),
            "{all}"
        );
        let yaml = serde_norway::to_string(&p).expect("yaml");
        assert!(!yaml.contains("env_from"), "never written back: {yaml}");
    }

    #[test]
    fn unknown_command_fields_in_a_param_are_refused() {
        let yaml = r#"{script: ["true"], runner: {labels: []}, params: [{name: x, type: string, sneaky: 1}], max_duration_ms: 1000, queue_ttl_ms: 1000, output_schema: {}}"#;
        assert!(serde_norway::from_str::<crate::pack::PackCommand>(yaml).is_err());
    }

    #[test]
    fn a_command_without_an_output_schema_is_refused() {
        let yaml = r#"{script: ["true"], runner: {labels: []}, max_duration_ms: 1000, queue_ttl_ms: 1000}"#;
        assert!(serde_norway::from_str::<crate::pack::PackCommand>(yaml).is_err());
    }

    #[test]
    fn a_command_without_a_runner_is_refused() {
        let yaml = r#"{script: ["true"], max_duration_ms: 1000, queue_ttl_ms: 1000}"#;
        assert!(serde_norway::from_str::<crate::pack::PackCommand>(yaml).is_err());
    }

    /// Issue #52: a declared access is checked against every listing endpoint's ceiling, an agent
    /// in a `read` script's manifest is refused, and only `read` is written back.
    #[test]
    fn declared_access_is_checked_against_ceilings_and_agents() {
        let p = pack(
            r#"
commands:
  uname: {access: read, script: ["uname"], runner: {labels: []}, max_duration_ms: 1000, queue_ttl_ms: 1000, output_schema: {}}
  rm: {script: ["rm x"], runner: {labels: []}, max_duration_ms: 1000, queue_ttl_ms: 1000, output_schema: {}}
scripts:
  r: {access: read, source: "1", output_schema: {}}
  w: {source: "1", output_schema: {}}
  ra: {access: read, source: "1", agents: [bot], output_schema: {}}
  rc: {access: read, source: "1", commands: [uname, rm], output_schema: {}}
  odd: {access: sometimes, source: "1", output_schema: {}}
endpoints:
  ro: {items: [{command: uname}, {command: rm}, {script: r}, {script: w}]}
  rw: {write_ceiling: write, items: [{command: uname}, {command: rm}, {script: r}, {script: w}]}
"#,
        );
        let all = validate(&p)
            .unwrap_err()
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "endpoints.ro: command \"rm\" is declared \"write\"",
            "endpoints.ro: script \"w\" is declared \"write\"",
            "scripts.ra: is declared \"read\" but names agents",
            "scripts.rc: is declared \"read\" but its commands names \"rm\", declared \"write\"",
            "scripts.odd: access \"sometimes\"",
        ] {
            assert!(all.contains(needle), "{needle:?} not in:\n{all}");
        }
        for absent in [
            "\"uname\" is declared",
            "script \"r\" is declared",
            "endpoints.rw",
            "names \"uname\"",
        ] {
            assert!(!all.contains(absent), "{absent:?} in:\n{all}");
        }
        let yaml = serde_norway::to_string(&p).expect("yaml");
        assert_eq!(yaml.matches("access: read").count(), 4, "{yaml}");
        assert!(!yaml.contains("access: write"), "{yaml}");
    }
}
