//! Commands (roadmap Fáze 4, reshaped in Fáze 6), the pure half: the static checks
//! ([`check`]), arguments to the shell's argv and the parameters' variables ([`render`]), and
//! bounded, masked output ([`output`]). Running a command is [`crate::exec`] on a runner; this
//! module never spawns anything.

pub mod check;
pub mod output;
mod output_json;
pub mod render;

pub use check::check_def;
pub use output::{Captured, MASK, Output};
pub use render::{ArgError, Rendered, render};

/// A command's input schema: its params' (`schema::input_schema`) plus each param's `pattern`,
/// so a caller can see what will be refused.
pub fn input_schema(def: &crate::model::CommandDef) -> serde_json::Value {
    let mut schema = crate::schema::input_schema(&def.plain_params());
    if let Some(props) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        for p in &def.params {
            let (Some(pattern), Some(prop)) = (&p.pattern, props.get_mut(&p.param.name)) else {
                continue;
            };
            let target = match prop.get_mut("items") {
                Some(items) => items,
                None => prop,
            };
            if let Some(obj) = target.as_object_mut() {
                obj.insert(
                    "pattern".into(),
                    serde_json::Value::String(format!("^(?:{pattern})$")),
                );
            }
        }
    }
    schema
}
