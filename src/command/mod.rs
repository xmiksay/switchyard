//! Commands (roadmap Fáze 4), the pure half: the argv template and its static checks
//! ([`template`]), arguments to the exact argv ([`render`]), and bounded, masked output
//! ([`output`]). Running a command is [`crate::exec`]; this module never spawns anything.

pub mod output;
pub mod render;
pub mod template;

pub use output::{Captured, MASK, Output};
pub use render::{ArgError, render};
pub use template::check_def;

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
