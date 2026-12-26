//! `CommandDef` <-> [`PackCommand`] (Fáze 4).

use std::time::Duration;

use crate::model::{CommandDef, CommandParam, Param, ParamLocation, RunnerSelector, Scope, Slug};
use crate::pack::{PackCommand, PackCommandParam, PackRunner};

use super::{ConvertError, param_type_from_str, param_type_to_str, parse_slug};

pub(crate) fn command_to_pack(c: &CommandDef) -> PackCommand {
    PackCommand {
        description: c.description.clone(),
        script: c.script.clone(),
        params: c
            .params
            .iter()
            .map(|p| PackCommandParam {
                name: p.param.name.clone(),
                ty: param_type_to_str(p.param.ty).to_owned(),
                required: p.param.required,
                default: p.param.default.clone(),
                enum_values: p.param.enum_values.clone(),
                description: p.param.description.clone(),
                pattern: p.pattern.clone(),
            })
            .collect(),
        env: c.env.clone(),
        env_from: c
            .env_from
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().to_owned()))
            .collect(),
        runner: PackRunner {
            labels: c.runner.labels.clone(),
            image: c.runner.image.clone(),
        },
        max_duration_ms: c.max_duration.as_millis() as u64,
        queue_ttl_ms: c.queue_ttl.as_millis() as u64,
        max_output_bytes: c.max_output_bytes,
        setup: c.setup.clone(),
        output_schema: c.output_schema.clone(),
        state: c.state.clone(),
    }
}

/// Command (and agent) params from their pack shape, positions by order.
pub(crate) fn command_params_from_pack(
    params: &[PackCommandParam],
) -> Result<Vec<CommandParam>, ConvertError> {
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Ok(CommandParam {
                param: Param {
                    name: p.name.clone(),
                    location: ParamLocation::Local,
                    ty: param_type_from_str(&p.ty)?,
                    required: p.required,
                    default: p.default.clone(),
                    fixed: None,
                    enum_values: p.enum_values.clone(),
                    description: p.description.clone(),
                    position: i as i32,
                },
                pattern: p.pattern.clone(),
            })
        })
        .collect()
}

pub(crate) fn command_from_pack(
    scope: Scope,
    slug: Slug,
    c: &PackCommand,
) -> Result<CommandDef, ConvertError> {
    let params = command_params_from_pack(&c.params)?;
    let env_from = c
        .env_from
        .iter()
        .map(|(k, v)| Ok((k.clone(), parse_slug(v)?)))
        .collect::<Result<_, ConvertError>>()?;
    Ok(CommandDef {
        scope,
        slug,
        description: c.description.clone(),
        script: c.script.clone(),
        params,
        env: c.env.clone(),
        env_from,
        runner: RunnerSelector {
            labels: c.runner.labels.clone(),
            image: c.runner.image.clone(),
        },
        max_duration: Duration::from_millis(c.max_duration_ms),
        queue_ttl: Duration::from_millis(c.queue_ttl_ms),
        max_output_bytes: c.max_output_bytes,
        setup: c.setup.clone(),
        output_schema: c.output_schema.clone(),
        state: c.state.clone(),
    })
}
