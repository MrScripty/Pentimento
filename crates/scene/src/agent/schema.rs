//! The same Serde definitions drive the parser and the published JSON contracts.
use super::{Cancellation, Progress, Request, Response};
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Select a message sent to the engine or received from it.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SchemaKind {
    #[default]
    Request,
    Response,
    Progress,
    Cancellation,
}

impl SchemaKind {
    /// Generate a self-contained schema without starting a session or loading a project.
    pub fn document(self) -> Value {
        let settings = SchemaSettings::draft2020_12();
        let schema = match self {
            Self::Request => settings
                .for_deserialize()
                .into_generator()
                .into_root_schema_for::<Request>(),
            Self::Response => settings
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<Response>(),
            Self::Cancellation => settings
                .for_deserialize()
                .into_generator()
                .into_root_schema_for::<Cancellation>(),
            Self::Progress => settings
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<Progress<'_>>(),
        };
        schema.into()
    }
}

/// Missing values must never clear an existing graph, rig, pose or color set.
/// A schema function keeps the field required while allowing explicit null.
pub(super) fn nullable<T: JsonSchema>(
    generator: &mut schemars::SchemaGenerator,
) -> schemars::Schema {
    generator.subschema_for::<Option<T>>()
}
