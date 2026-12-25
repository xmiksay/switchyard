//! A command's pack checks (Fáze 4): its shape converts, every static rule of
//! `command::check_def` holds, and every `env_from` instance travels with it. Whether that
//! instance's authorization is `token` or `app` is not in a pack; `resolve` checks it.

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
    for instance in command.env_from.values() {
        if !pack.instances.contains_key(instance) {
            push(
                errors,
                format!("env_from names instance {instance:?}, which is not in this pack"),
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
