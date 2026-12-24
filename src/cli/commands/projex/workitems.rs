//! Work-item sub-operations for `projex workitems`.

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::time::{sleep, Instant};

use super::condition::ConditionBuilder;
use super::labels::{
    invalidate_label_cache, parse_label_references, resolve_label_references, ResolvedLabel,
};
use super::{
    format_type_to_api, parse_dynamic_fields, print_pagination_info, require_org,
    resolve_description, DescriptionFormat,
};
use crate::cache::{read_cache_with_ttl, write_cache_with_ttl};
use crate::client::ApiClient;
use crate::config::types::OutputFormat;
use crate::error::{CliError, Result};
use crate::output;

/// Standard fields that should be placed in the body top-level.
const STANDARD_FIELDS: &[&str] = &[
    "subject",
    "description",
    "assignedTo",
    "sprint",
    "spaceId",
    "workitemTypeId",
    "formatType",
    "status",
    "labels",
    "participants",
    "trackers",
    "verifier",
    "versions",
    "parentId",
];

const FIELD_CONFIG_CACHE_TTL_SECONDS: u64 = 3600;
const LABEL_RETRY_ERROR_CODES: &[&str] = &["InvaildData.Failed", "InvalidData.Failed"];
const POLL_DELAYS: &[Duration] = &[
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(5),
];

/// Field configuration from the GetWorkitemTypeFieldConfig API.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct FieldConfig {
    field_id: String,
    #[serde(default)]
    field_identifier: String,
    field_name: String,
    field_format: String,
    required: bool,
    #[serde(default)]
    default_value: Option<serde_json::Value>,
}

/// Cache key for field configurations.
fn field_config_cache_key(org_id: &str, space_id: &str, type_id: &str) -> String {
    format!("field_config_v2_{}_{}_{}", org_id, space_id, type_id)
}

/// Fetch field configurations from API or cache.
///
/// Cache TTL: 1 hour (3600 seconds).
async fn get_field_configs(
    client: &ApiClient,
    org_id: &str,
    space_id: &str,
    type_id: &str,
) -> Result<HashMap<String, FieldConfig>> {
    let cache_key = field_config_cache_key(org_id, space_id, type_id);

    // Try to read from cache first
    if let Some(cached) = read_cache_with_ttl::<HashMap<String, FieldConfig>>(&cache_key)? {
        return Ok(cached);
    }

    // Fetch from API
    let data = client
        .get(
            &format!(
                "/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/workitemTypes/{type_id}/fields"
            ),
            &[],
        )
        .await?;

    log::debug!(
        "Field configs API response: {}",
        serde_json::to_string_pretty(&data).unwrap()
    );
    let mut configs = std::collections::HashMap::new();

    if let Some(fields) = data.as_array() {
        for field in fields {
            let field_id = field.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let field_identifier = field
                .get("fieldIdentifier")
                .and_then(|v| v.as_str())
                .unwrap_or(field_id);

            let config = FieldConfig {
                field_id: field_id.to_string(),
                field_identifier: field_identifier.to_string(),
                field_name: field
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                field_format: field
                    .get("format")
                    .and_then(|v| v.as_str())
                    .unwrap_or("string")
                    .to_string(),
                required: field
                    .get("required")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                default_value: field
                    .get("defaultValue")
                    .filter(|value| !value.is_null())
                    .cloned(),
            };

            configs.insert(field_identifier.to_string(), config);
        }
    }

    // Write to cache with 1 hour TTL
    write_cache_with_ttl(&cache_key, &configs, Some(FIELD_CONFIG_CACHE_TTL_SECONDS))?;

    Ok(configs)
}

/// Parse comma-separated string into a JSON array.
fn parse_array_field(value: &str) -> serde_json::Value {
    let items: Vec<&str> = value.split(',').map(|s| s.trim()).collect();
    serde_json::Value::Array(items.iter().map(|s| json!(s)).collect())
}

fn label_ids(labels: &[ResolvedLabel]) -> Vec<String> {
    labels.iter().map(|label| label.id.clone()).collect()
}

fn label_details(labels: &[ResolvedLabel]) -> String {
    labels
        .iter()
        .map(|label| format!("{} ({})", label.name, label.id))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why `--field workitemType=...` is rejected on `create` and `update`.
///
/// `workitemType` is absent from the field configuration, yet the update endpoint accepts it
/// without validation: a cross-category target leaves `categoryId` stale, and an unknown ID is
/// stored as-is and makes every later update of the work item fail. `workitems convert` checks
/// the target before sending it.
const WORKITEM_TYPE_FIELD_UNSUPPORTED: &str = "--field workitemType=... is not supported: the API accepts this key without validation, and a wrong value can leave the work item with a missing type or a stale category. To switch to another type of the same category, run: yunxiao projex workitems convert. Types of another category can only be changed in the YunXiao web UI.";

fn validate_dynamic_field_overrides(
    fields: &[(String, String)],
    reserved_fields: &HashSet<&str>,
) -> Result<()> {
    for (field_id, _) in fields {
        if field_id == "labels" {
            return Err(CliError::Config(
                "Use --labels for labels; --field labels=... bypasses label validation and is not supported."
                    .into(),
            ));
        }
        if field_id == "workitemType" {
            return Err(CliError::Config(WORKITEM_TYPE_FIELD_UNSUPPORTED.into()));
        }
        if reserved_fields.contains(field_id.as_str()) {
            return Err(CliError::Config(format!(
                "Field '{field_id}' was supplied by both a dedicated option and --field. Use only one input source."
            )));
        }
    }
    Ok(())
}

fn required_field_hint(field_id: &str) -> String {
    match field_id {
        "assignedTo" => "--assignee <member.userId>".into(),
        "description" => "--description <text> or --description-file <path>".into(),
        "labels" => "--labels <label ID or exact label name>".into(),
        "priority" => "--priority <priority ID>".into(),
        "sprint" => "--sprint-id <sprint ID>".into(),
        _ => format!("--field {field_id}=<value>"),
    }
}

fn validate_required_create_fields(
    field_configs: &HashMap<String, FieldConfig>,
    provided_fields: &HashSet<String>,
) -> Result<()> {
    let mut missing: Vec<&FieldConfig> = field_configs
        .values()
        .filter(|field| {
            field.required
                && field.default_value.is_none()
                && !provided_fields.contains(&field.field_identifier)
        })
        .collect();
    missing.sort_by(|left, right| left.field_identifier.cmp(&right.field_identifier));

    if missing.is_empty() {
        return Ok(());
    }

    let details = missing
        .iter()
        .map(|field| {
            format!(
                "{} (fieldIdentifier: {}, id: {}, format: {}): {}",
                field.field_name,
                field.field_identifier,
                field.field_id,
                field.field_format,
                required_field_hint(&field.field_identifier)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    Err(CliError::Config(format!(
        "Missing required work-item fields: {details}"
    )))
}

fn create_provided_fields(
    args: &WiCreateArgs,
    description: &Option<String>,
    dynamic_fields: &[(String, String)],
) -> HashSet<String> {
    let mut provided = dynamic_fields
        .iter()
        .map(|(field_id, _)| field_id.clone())
        .collect::<HashSet<_>>();
    provided.extend([
        "subject".to_string(),
        "spaceId".to_string(),
        "workitemTypeId".to_string(),
    ]);
    if args.assignee.is_some() {
        provided.insert("assignedTo".into());
    }
    if args.sprint_id.is_some() {
        provided.insert("sprint".into());
    }
    if args.labels.is_some() {
        provided.insert("labels".into());
    }
    if description.is_some() {
        provided.extend(["description".to_string(), "formatType".to_string()]);
    }
    if args.priority.is_some() {
        provided.insert("priority".into());
    }
    provided
}

fn create_reserved_fields(
    args: &WiCreateArgs,
    description: &Option<String>,
) -> HashSet<&'static str> {
    let mut reserved = HashSet::from(["subject", "spaceId", "workitemTypeId"]);
    if args.assignee.is_some() {
        reserved.insert("assignedTo");
    }
    if args.sprint_id.is_some() {
        reserved.insert("sprint");
    }
    if description.is_some() {
        reserved.extend(["description", "formatType"]);
    }
    if args.priority.is_some() {
        reserved.insert("priority");
    }
    reserved
}

fn update_reserved_fields(
    args: &WiUpdateArgs,
    description: &Option<String>,
) -> HashSet<&'static str> {
    let mut reserved = HashSet::new();
    if args.subject.is_some() {
        reserved.insert("subject");
    }
    if args.assignee.is_some() {
        reserved.insert("assignedTo");
    }
    if args.status.is_some() {
        reserved.insert("status");
    }
    if description.is_some() {
        reserved.extend(["description", "formatType"]);
    }
    if args.priority.is_some() {
        reserved.insert("priority");
    }
    reserved
}

/// Reject `update --type-id` values that differ from the work item's current type.
///
/// `--type-id` only scopes field validation. A type change goes through `workitems convert`,
/// which checks the target first; a different ID would otherwise exit 0 without changing
/// anything.
fn ensure_update_type_is_current(
    detail: &serde_json::Value,
    space_id: &str,
    workitem_id: &str,
    type_id: &str,
) -> Result<()> {
    let current = detail.get("workitemType");
    let current_id = current
        .and_then(|t| t.get("id"))
        .and_then(serde_json::Value::as_str);
    if current_id == Some(type_id) {
        return Ok(());
    }
    let unknown = "<unknown>";
    let current_name = current
        .and_then(|t| t.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(unknown);
    Err(CliError::Config(format!(
        "update cannot change the type of work item '{workitem_id}' (current type: {current_name} ({})); \
         --type-id names {type_id}. To switch to another type of the same category, run: \
         yunxiao projex workitems convert --space-id {space_id} --workitem-id {workitem_id} --type-id {type_id}. \
         Types of another category can only be changed in the Yunxiao web UI. \
         Pass the current type ID with --type-id or omit the option.",
        current_id.unwrap_or(unknown)
    )))
}

/// Reject an `update` that would send an empty body.
///
/// The API answers an empty `PUT` with success, so an update without any value would otherwise
/// exit 0 without changing anything.
fn ensure_update_has_changes(body: &serde_json::Value) -> Result<()> {
    let is_empty = match body.as_object() {
        Some(object) => object.is_empty(),
        None => true,
    };
    if is_empty {
        return Err(CliError::Config(
            "Nothing to update: pass at least one change, e.g. --subject, --assignee, --status, --priority, --labels, --description, or --field."
                .into(),
        ));
    }
    Ok(())
}

/// The type and category a work item has before a conversion.
#[derive(Debug, Clone, Copy)]
struct CurrentWorkitemType<'a> {
    type_id: &'a str,
    type_name: &'a str,
    category_id: &'a str,
}

/// A work-item type as listed by the type endpoints.
#[derive(Debug, Clone, Copy)]
struct WorkitemTypeInfo<'a> {
    id: &'a str,
    name: &'a str,
    category_id: &'a str,
}

/// Read the current type and category of a work item from its detail.
fn current_workitem_type(detail: &serde_json::Value) -> Result<CurrentWorkitemType<'_>> {
    let text = |key: &str| {
        detail
            .get("workitemType")
            .and_then(|t| t.get(key))
            .and_then(serde_json::Value::as_str)
    };
    let category_id = detail.get("categoryId").and_then(serde_json::Value::as_str);
    let (Some(type_id), Some(category_id)) = (text("id"), category_id) else {
        return Err(CliError::Config(
            "The work item has no work-item type or category, so there is no category to convert within. Repair the work item in the YunXiao web UI."
                .into(),
        ));
    };
    Ok(CurrentWorkitemType {
        type_id,
        type_name: text("name").unwrap_or("<unnamed>"),
        category_id,
    })
}

/// Find a type by ID in a type listing.
fn find_workitem_type<'a>(
    types: &'a serde_json::Value,
    type_id: &'a str,
) -> Option<WorkitemTypeInfo<'a>> {
    types.as_array()?.iter().find_map(|entry| {
        let listed_id = entry.get("id").and_then(serde_json::Value::as_str);
        (listed_id == Some(type_id)).then(|| WorkitemTypeInfo {
            id: type_id,
            name: entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<unnamed>"),
            category_id: entry
                .get("categoryId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default(),
        })
    })
}

/// Explain why `convert --type-id` is not another enabled type of the work item's category.
///
/// The API stores any type ID without checking the project, so the target has to be validated
/// here: another category would leave `categoryId` stale, and a disabled type cannot be used in
/// the space.
fn reject_convert_target(
    workitem_id: &str,
    current: &CurrentWorkitemType<'_>,
    target_id: &str,
    space_types: &serde_json::Value,
    org_types: &serde_json::Value,
) -> CliError {
    let Some(target) = find_workitem_type(org_types, target_id) else {
        return CliError::Config(format!(
            "Unknown work-item type ID '{target_id}'. List the types of a category via: yunxiao projex workitems types --space-id <SPACE_ID> --category <CATEGORY>"
        ));
    };
    if target.category_id != current.category_id {
        return CliError::Config(format!(
            "Cannot convert work item '{workitem_id}' from type '{}' (category {}) to type '{}' ({}): \
             convert only switches between types of the same category. YunXiao's API keeps categoryId unchanged \
             when the type belongs to another category, so the work item would stay in the {} lists. \
             Change the category in the YunXiao web UI.",
            current.type_name, current.category_id, target.name, target.id, current.category_id
        ));
    }
    let enabled = space_types
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("name").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join(", ");
    CliError::Config(format!(
        "Type '{}' ({}) is a {} type but is not enabled in this space, so work item '{workitem_id}' cannot use it. \
         Enable the type in the project settings first. Enabled {} types: {}",
        target.name, target.id, target.category_id, target.category_id, enabled
    ))
}

/// Statuses (ID, name) of every workflow in a `workitems flow --type-id` response.
///
/// The response holds a single workflow or a list of workflows.
fn workflow_status_ids(workflow: &serde_json::Value) -> Vec<(String, String)> {
    let workflows = match workflow {
        serde_json::Value::Array(list) => list.iter().collect(),
        single => vec![single],
    };
    workflows
        .iter()
        .filter_map(|entry| entry.get("statuses").and_then(serde_json::Value::as_array))
        .flatten()
        .map(|status| {
            let text = |key: &str| {
                status
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (text("id"), text("name"))
        })
        .collect()
}

/// Reject a conversion while the work item is in a status the target type's workflow lacks.
///
/// The API keeps the status as-is when the type changes, so the work item would be left outside
/// the target workflow.
fn ensure_status_in_target_workflow(
    workitem_id: &str,
    status_id: &str,
    status_name: &str,
    target: WorkitemTypeInfo<'_>,
    statuses: &[(String, String)],
) -> Result<()> {
    if statuses.is_empty() || statuses.iter().any(|(id, _)| id == status_id) {
        return Ok(());
    }
    let options = statuses
        .iter()
        .map(|(id, name)| format!("{name} ({id})"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(CliError::Config(format!(
        "Work item '{workitem_id}' is in status '{status_name}' ({status_id}), which the workflow of type '{}' does not have; \
         converting now would leave it outside that workflow. Move it to one of these statuses first, then convert again: {options}.",
        target.name
    )))
}

/// Whether a JSON value from a work-item detail counts as a set field.
fn value_is_set(value: Option<&serde_json::Value>) -> bool {
    match value {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::String(text)) => !text.is_empty(),
        Some(serde_json::Value::Array(items)) => !items.is_empty(),
        Some(serde_json::Value::Object(fields)) => {
            match fields.get("id").and_then(serde_json::Value::as_str) {
                Some(id) => !id.is_empty(),
                None => !fields.is_empty(),
            }
        }
        Some(_) => true,
    }
}

/// Whether a work item has a value for a field: a custom field value entry or a top-level field.
fn workitem_field_is_set(detail: &serde_json::Value, field_id: &str) -> bool {
    let custom = detail
        .get("customFieldValues")
        .and_then(serde_json::Value::as_array)
        .and_then(|entries| {
            entries.iter().find(|entry| {
                entry.get("fieldId").and_then(serde_json::Value::as_str) == Some(field_id)
            })
        })
        .and_then(|entry| entry.get("values"))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|values| {
            values.iter().any(|value| {
                value_is_set(value.get("identifier")) || value_is_set(value.get("displayValue"))
            })
        });
    custom || value_is_set(detail.get(field_id))
}

/// Required fields of a target type, without defaults, that the work item has no value for.
fn missing_required_target_fields<'a>(
    field_configs: &'a HashMap<String, FieldConfig>,
    detail: &serde_json::Value,
) -> Vec<&'a FieldConfig> {
    let mut missing: Vec<&FieldConfig> = field_configs
        .values()
        .filter(|field| {
            field.required
                && field.default_value.is_none()
                && !workitem_field_is_set(detail, &field.field_identifier)
        })
        .collect();
    missing.sort_by(|left, right| left.field_identifier.cmp(&right.field_identifier));
    missing
}

/// Reject a conversion that would leave the work item without a required field of the target type.
fn ensure_required_target_fields(
    workitem_id: &str,
    target: WorkitemTypeInfo<'_>,
    missing: &[&FieldConfig],
) -> Result<()> {
    if missing.is_empty() {
        return Ok(());
    }
    let details = missing
        .iter()
        .map(|field| {
            format!(
                "{} (fieldIdentifier: {}, id: {}, format: {})",
                field.field_name, field.field_identifier, field.field_id, field.field_format
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    Err(CliError::Config(format!(
        "Type '{}' ({}) requires fields that work item '{workitem_id}' has no value for: {details}. \
         Set them on the work item first, or convert it in the YunXiao web UI.",
        target.name, target.id
    )))
}

/// Confirm that the converted work item has the target type and nothing else moved.
fn ensure_conversion_applied(
    before: &serde_json::Value,
    after: &serde_json::Value,
    workitem_id: &str,
    target: WorkitemTypeInfo<'_>,
) -> Result<()> {
    let text = |value: Option<&serde_json::Value>| {
        value
            .map(ToString::to_string)
            .unwrap_or_else(|| "<absent>".into())
    };
    let actual_type = after
        .get("workitemType")
        .and_then(|t| t.get("id"))
        .and_then(serde_json::Value::as_str);
    let mut mismatches = Vec::new();
    if actual_type != Some(target.id) {
        mismatches.push(format!(
            "type is {} (expected {})",
            actual_type.unwrap_or("<none>"),
            target.id
        ));
    }
    for key in ["categoryId", "serialNumber", "parentId"] {
        if before.get(key) != after.get(key) {
            mismatches.push(format!(
                "{key} is {} (expected {})",
                text(after.get(key)),
                text(before.get(key))
            ));
        }
    }
    if mismatches.is_empty() {
        return Ok(());
    }
    Err(CliError::Api(format!(
        "Work item '{workitem_id}' was not converted as requested: {}. Check it in the YunXiao web UI before retrying.",
        mismatches.join("; ")
    )))
}

/// Arguments for `projex workitems`.
#[derive(Debug, Args)]
pub struct WorkitemsArgs {
    #[command(subcommand)]
    pub command: WorkitemsCmds,
}

/// Work-item operations.
#[derive(Debug, Subcommand)]
pub enum WorkitemsCmds {
    /// Search work items in a project space.
    Search(WiSearchArgs),
    /// Get a single work item.
    Get(WiGetArgs),
    /// Create a new work item.
    Create(WiCreateArgs),
    /// Update an existing work item.
    Update(WiUpdateArgs),
    /// Change a work item's type to another type of the same category.
    ///
    /// The work item stays in place: serial number, parent, status and field values are unchanged.
    /// The target type must be enabled in the project and its workflow must contain the work
    /// item's current status. Types of another category cannot be converted; change those in the
    /// YunXiao web UI.
    Convert(WiConvertArgs),
    /// List work-item types in a space.
    Types(WiTypesArgs),
    /// Get field configuration for a work-item type.
    Fields(WiFieldsArgs),
    /// Manage work-item comments.
    Comments(WiCommentsArgs),
    /// Manage work-item attachments.
    Attachments(WiAttachmentsArgs),
    /// Get workflow information for a work item.
    Flow(WiFlowArgs),
    /// Manage work-item relations (parent, sub, associated, depend_on, depended_by).
    Relations(WiRelationsArgs),
}

/// Arguments for `projex workitems search`.
#[derive(Debug, Args)]
pub struct WiSearchArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work-item category, can be specified multiple times (e.g. -c Req -c Task).
    /// Defaults to Req, Task, and Bug when omitted.
    /// Get available categories via: yunxiao projex workitems types --space-id <SPACE_ID>
    #[arg(short = 'c', long = "category")]
    pub category: Vec<String>,
    /// Optional keyword filter.
    #[arg(short = 'k', long)]
    pub keyword: Option<String>,
    /// Filter by full exact match on work-item serial number (format: <project code>-<number>).
    #[arg(short = 'n', long)]
    pub serial_number: Option<String>,
    /// Filter by version ID. Get via: yunxiao projex versions list --space-id <SPACE_ID>
    #[arg(short = 'v', long)]
    pub version_id: Option<String>,
    /// Filter by sprint ID. Get via: yunxiao projex sprints list --space-id <SPACE_ID>
    #[arg(short = 'S', long)]
    pub sprint_id: Option<String>,
    /// Page size.
    #[arg(short = 'P', long, default_value = "20")]
    pub page_size: u32,
    /// Page number.
    #[arg(short = 'p', long, default_value = "1")]
    pub page: u32,
}

/// Arguments for `projex workitems get`.
#[derive(Debug, Args)]
#[command(group(
    clap::ArgGroup::new("workitem_identifier")
        .required(true)
        .multiple(false)
        .args(["workitem_id", "serial_number"])
))]
pub struct WiGetArgs {
    /// Project space ID. Optional; only used with --serial-number to skip project auto-resolution. Ignored with --workitem-id.
    /// Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: Option<String>,
    /// Work item internal ID (24-character hex). Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: Option<String>,
    /// Work-item serial number (full exact match on work-item serial number, format: <project code>-<number>). Can be used with or without --space-id.
    #[arg(short = 'n', long)]
    pub serial_number: Option<String>,
}

/// Arguments for `projex workitems create`.
#[derive(Debug, Args)]
pub struct WiCreateArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work-item type ID (required). Get via: yunxiao projex workitems types --space-id <SPACE_ID>
    #[arg(long)]
    pub type_id: String,
    /// Work-item subject / title.
    #[arg(long)]
    pub subject: String,
    /// Assignee account user ID. Use the `userId` from `yunxiao org members search`, not the membership `id`.
    #[arg(long)]
    pub assignee: Option<String>,
    /// Sprint ID. Get via: yunxiao projex sprints list --space-id <SPACE_ID>
    #[arg(long)]
    pub sprint_id: Option<String>,
    /// Priority. Get via: yunxiao projex workitems fields --space-id <SPACE_ID> --type-id <TYPE_ID>
    #[arg(long)]
    pub priority: Option<String>,
    /// Labels (comma-separated IDs or exact names). Each value is resolved and validated in the project space.
    #[arg(long)]
    pub labels: Option<String>,
    /// Work item description (optional, directly input).
    #[arg(long)]
    pub description: Option<String>,
    /// Work item description file path (optional, read from file).
    #[arg(long)]
    pub description_file: Option<String>,
    /// Description format: text (richtext) or markdown (default: markdown).
    #[arg(long, value_enum, default_value = "markdown")]
    pub description_format: DescriptionFormat,
    /// Seconds to wait for the created work item to reach a stable readable state. Set to 0 to return the raw create response.
    #[arg(long, default_value_t = 15)]
    pub wait_timeout: u64,
    /// Dynamic field in format "fieldId=value", can be used multiple times.
    /// Use "yunxiao projex workitems fields --space-id <SPACE_ID> --type-id <TYPE_ID>" to get available field IDs. Labels must use --labels.
    #[arg(long = "field")]
    pub fields: Vec<String>,
}

/// Arguments for `projex workitems update`.
#[derive(Debug, Args)]
pub struct WiUpdateArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
    /// Work-item type ID (optional). Must be the work item's current type; to change the type use `workitems convert`.
    /// Get via: yunxiao projex workitems get --space-id <SPACE_ID> --workitem-id <ID>
    #[arg(long)]
    pub type_id: Option<String>,
    /// New subject (optional).
    #[arg(long)]
    pub subject: Option<String>,
    /// New assignee account user ID. Use the `userId` from `yunxiao org members search`, not the membership `id`.
    #[arg(long)]
    pub assignee: Option<String>,
    /// New status ID (not display name). Get via: yunxiao projex workitems flow --space-id <SPACE_ID> --type-id <TYPE_ID>
    #[arg(long)]
    pub status: Option<String>,
    /// New priority. Get via: yunxiao projex workitems fields --space-id <SPACE_ID> --type-id <TYPE_ID>
    #[arg(long)]
    pub priority: Option<String>,
    /// New labels (comma-separated IDs or exact names). This replaces the work item's label set.
    #[arg(long)]
    pub labels: Option<String>,
    /// New description (optional, directly input).
    #[arg(long)]
    pub description: Option<String>,
    /// New description file path (optional, read from file).
    #[arg(long)]
    pub description_file: Option<String>,
    /// New description format: text (richtext) or markdown (default: markdown).
    /// Applied whenever a new description is provided; pass `text` to keep richtext.
    #[arg(long, value_enum, default_value = "markdown")]
    pub description_format: DescriptionFormat,
    /// Dynamic field in format "fieldId=value", can be used multiple times.
    /// Use "yunxiao projex workitems fields --space-id <SPACE_ID> --type-id <TYPE_ID>" to get available field IDs. Labels must use --labels; to change the type use `workitems convert`.
    #[arg(long = "field")]
    pub fields: Vec<String>,
}

/// Arguments for `projex workitems convert`.
#[derive(Debug, Args)]
pub struct WiConvertArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
    /// Target work-item type ID. Get via: yunxiao projex workitems types --space-id <SPACE_ID> --category <CATEGORY>
    #[arg(long)]
    pub type_id: String,
}

/// Arguments for `projex workitems types`.
#[derive(Debug, Args)]
pub struct WiTypesArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Filter by work-item category (e.g. Req, Task, Bug).
    #[arg(long)]
    pub category: Option<String>,
    /// Filter results locally by type name (case-insensitive substring).
    #[arg(long)]
    pub keyword: Option<String>,
}

/// Arguments for `projex workitems fields`.
#[derive(Debug, Args)]
pub struct WiFieldsArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long, required_unless_present = "project_id")]
    pub space_id: Option<String>,
    /// Compatibility alias for --space-id.
    #[arg(long, hide = true, required_unless_present = "space_id")]
    pub project_id: Option<String>,
    /// Work-item type ID. Get via: yunxiao projex workitems types --space-id <SPACE_ID>
    #[arg(long)]
    pub type_id: String,
}

/// Arguments for `projex workitems comments`.
#[derive(Debug, Args)]
pub struct WiCommentsArgs {
    #[command(subcommand)]
    pub command: WiCommentsCmds,
}

/// Comment operations.
#[derive(Debug, Subcommand)]
pub enum WiCommentsCmds {
    /// List comments on a work item.
    List(WiCommentsListArgs),
    /// Add a comment to a work item.
    Create(WiCommentsCreateArgs),
}

/// Arguments for comment listing.
#[derive(Debug, Args)]
pub struct WiCommentsListArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
}

/// Arguments for comment creation.
#[derive(Debug, Args)]
pub struct WiCommentsCreateArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
    /// Comment content.
    #[arg(long)]
    pub content: String,
}

/// Arguments for `projex workitems attachments`.
#[derive(Debug, Args)]
pub struct WiAttachmentsArgs {
    #[command(subcommand)]
    pub command: WiAttachmentsCmds,
}

/// Attachment operations.
#[derive(Debug, Subcommand)]
pub enum WiAttachmentsCmds {
    /// List attachments on a work item.
    List(WiAttachmentsListArgs),
}

/// Arguments for attachment listing.
#[derive(Debug, Args)]
pub struct WiAttachmentsListArgs {
    /// Project space ID. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: String,
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
}

/// Arguments for `projex workitems flow`.
#[derive(Debug, Args)]
pub struct WiFlowArgs {
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: Option<String>,
    /// Project space ID. Required when using --type-id. Get via: yunxiao projex projects search
    #[arg(long)]
    pub space_id: Option<String>,
    /// Work-item type ID. Required when using --space-id. Get via: yunxiao projex workitems types --space-id <SPACE_ID>
    #[arg(long)]
    pub type_id: Option<String>,
}

/// Arguments for `projex workitems relations`.
#[derive(Debug, Args)]
pub struct WiRelationsArgs {
    #[command(subcommand)]
    pub command: WiRelationsCmds,
}

/// Relation operations.
#[derive(Debug, Subcommand)]
pub enum WiRelationsCmds {
    /// List relation records for a work item.
    List(WiRelationsListArgs),
    /// Create a relation between two work items.
    Create(WiRelationsCreateArgs),
    /// Delete a relation between two work items.
    Delete(WiRelationsDeleteArgs),
}

/// Arguments for `projex workitems relations list`.
#[derive(Debug, Args)]
pub struct WiRelationsListArgs {
    /// Work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
    /// Relation type: PARENT, SUB, ASSOCIATED, DEPEND_ON, DEPENDED_BY.
    #[arg(long)]
    pub relation_type: String,
}

/// Arguments for `projex workitems relations create`.
#[derive(Debug, Args)]
pub struct WiRelationsCreateArgs {
    /// Source work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
    /// Target work item ID to relate to.
    #[arg(long)]
    pub target_workitem_id: String,
    /// Relation type: PARENT, SUB, ASSOCIATED, DEPEND_ON, DEPENDED_BY.
    #[arg(long)]
    pub relation_type: String,
}

/// Arguments for `projex workitems relations delete`.
#[derive(Debug, Args)]
pub struct WiRelationsDeleteArgs {
    /// Source work item ID. Get via: yunxiao projex workitems search --space-id <SPACE_ID>
    #[arg(long)]
    pub workitem_id: String,
    /// Target work item ID to remove relation from.
    #[arg(long)]
    pub target_workitem_id: String,
    /// Relation type: PARENT, SUB, ASSOCIATED, DEPEND_ON, DEPENDED_BY.
    #[arg(long)]
    pub relation_type: String,
}

fn build_create_body(
    args: &WiCreateArgs,
    description: &Option<String>,
    dynamic_fields: &[(String, String)],
    labels: &[ResolvedLabel],
) -> serde_json::Value {
    let mut body = json!({
        "subject": args.subject,
        "spaceId": args.space_id,
        "workitemTypeId": args.type_id,
    });

    if let Some(assignee) = &args.assignee {
        body["assignedTo"] = json!(assignee);
    }
    if let Some(sprint_id) = &args.sprint_id {
        body["sprint"] = json!(sprint_id);
    }
    if !labels.is_empty() {
        body["labels"] = json!(label_ids(labels));
    }
    if let Some(description) = description {
        body["description"] = json!(description);
        body["formatType"] = json!(format_type_to_api(args.description_format));
    }

    let mut custom_field_values = serde_json::Map::new();
    if let Some(priority) = &args.priority {
        custom_field_values.insert("priority".into(), json!(priority));
    }

    for (key, value) in dynamic_fields {
        if STANDARD_FIELDS.contains(&key.as_str()) {
            if ["participants", "trackers", "versions"].contains(&key.as_str()) {
                body[key] = parse_array_field(value);
            } else {
                body[key] = json!(value);
            }
        } else {
            custom_field_values.insert(key.clone(), json!(value));
        }
    }

    if !custom_field_values.is_empty() {
        body["customFieldValues"] = json!(custom_field_values);
    }
    body
}

fn build_update_body(
    args: &WiUpdateArgs,
    description: &Option<String>,
    dynamic_fields: &[(String, String)],
    labels: &[ResolvedLabel],
) -> serde_json::Value {
    let mut body = json!({});
    if let Some(subject) = &args.subject {
        body["subject"] = json!(subject);
    }
    if let Some(assignee) = &args.assignee {
        body["assignedTo"] = json!(assignee);
    }
    if let Some(status) = &args.status {
        body["status"] = json!(status);
    }
    if args.labels.is_some() {
        body["labels"] = json!(label_ids(labels));
    }
    if let Some(description) = description {
        body["description"] = json!(description);
        body["formatType"] = json!(format_type_to_api(args.description_format));
    }
    if let Some(priority) = &args.priority {
        body["priority"] = json!(priority);
    }

    for (key, value) in dynamic_fields {
        if ["participants", "trackers", "versions"].contains(&key.as_str()) {
            body[key] = parse_array_field(value);
        } else {
            body[key] = json!(value);
        }
    }
    body
}

fn create_response_id(data: &serde_json::Value) -> Result<&str> {
    data.get("id")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            CliError::Api("Create work-item response did not include a usable 'id'.".into())
        })
}

fn detail_label_ids(detail: &serde_json::Value) -> HashSet<String> {
    detail
        .get("labels")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|label| {
            label.as_str().map(ToOwned::to_owned).or_else(|| {
                label
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .map(ToOwned::to_owned)
            })
        })
        .collect()
}

fn workitem_detail_mismatches(
    detail: &serde_json::Value,
    workitem_id: &str,
    subject: &str,
    assignee: Option<&str>,
    labels: &[ResolvedLabel],
) -> Vec<String> {
    let mut mismatches = Vec::new();
    if detail.get("id").and_then(serde_json::Value::as_str) != Some(workitem_id) {
        mismatches.push("work item ID does not match the create response".into());
    }
    if detail.get("subject").and_then(serde_json::Value::as_str) != Some(subject) {
        mismatches.push("subject has not reached its requested value".into());
    }
    if let Some(assignee) = assignee {
        let actual = detail
            .get("assignedTo")
            .and_then(|value| value.get("id"))
            .and_then(serde_json::Value::as_str);
        if actual != Some(assignee) {
            mismatches.push("assignee has not reached its requested value".into());
        }
    }

    let actual_labels = detail_label_ids(detail);
    let missing_labels: Vec<String> = labels
        .iter()
        .filter(|label| !actual_labels.contains(&label.id))
        .map(|label| format!("{} ({})", label.name, label.id))
        .collect();
    if !missing_labels.is_empty() {
        mismatches.push(format!("missing labels: {}", missing_labels.join(", ")));
    }
    mismatches
}

fn is_not_found(error: &CliError) -> bool {
    matches!(error, CliError::ApiResponse(api_error) if api_error.status == 404)
}

fn is_label_validation_error(error: &CliError) -> bool {
    matches!(
        error,
        CliError::ApiResponse(api_error)
            if api_error
                .code
                .as_deref()
                .is_some_and(|code| LABEL_RETRY_ERROR_CODES.contains(&code))
    )
}

fn label_update_error(workitem_id: &str, labels: &[ResolvedLabel], error: CliError) -> CliError {
    CliError::Api(format!(
        "Failed to set labels [{}] on work item '{workitem_id}': {error}",
        label_details(labels)
    ))
}

async fn replace_workitem_labels(
    client: &ApiClient,
    org_id: &str,
    workitem_id: &str,
    labels: &[ResolvedLabel],
) -> Result<()> {
    client
        .put(
            &format!("/oapi/v1/projex/organizations/{org_id}/workitems/{workitem_id}"),
            &json!({"labels": label_ids(labels)}),
        )
        .await
        .map(|_| ())
}

async fn repair_created_labels(
    client: &ApiClient,
    org_id: &str,
    space_id: &str,
    workitem_id: &str,
    original_references: &[String],
    labels: Vec<ResolvedLabel>,
) -> Result<Vec<ResolvedLabel>> {
    match replace_workitem_labels(client, org_id, workitem_id, &labels).await {
        Ok(()) => Ok(labels),
        Err(error) if is_label_validation_error(&error) => {
            invalidate_label_cache(org_id, space_id)?;
            let refreshed_labels =
                resolve_label_references(client, org_id, space_id, original_references).await?;
            replace_workitem_labels(client, org_id, workitem_id, &refreshed_labels)
                .await
                .map_err(|error| label_update_error(workitem_id, &refreshed_labels, error))?;
            Ok(refreshed_labels)
        }
        Err(error) => Err(label_update_error(workitem_id, &labels, error)),
    }
}

async fn wait_for_stable_workitem(
    client: &ApiClient,
    org_id: &str,
    args: &WiCreateArgs,
    workitem_id: &str,
    original_label_references: &[String],
    mut labels: Vec<ResolvedLabel>,
) -> Result<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(args.wait_timeout);
    let mut delay_index = 0;
    let mut labels_repaired = false;
    let mut last_observation: String;

    loop {
        match client
            .get(
                &format!("/oapi/v1/projex/organizations/{org_id}/workitems/{workitem_id}"),
                &[],
            )
            .await
        {
            Ok(detail) => {
                let mismatches = workitem_detail_mismatches(
                    &detail,
                    workitem_id,
                    &args.subject,
                    args.assignee.as_deref(),
                    &labels,
                );
                if mismatches.is_empty() {
                    return Ok(detail);
                }

                let labels_missing = !labels.is_empty()
                    && !labels
                        .iter()
                        .all(|label| detail_label_ids(&detail).contains(&label.id));
                last_observation = mismatches.join("; ");
                if labels_missing && !labels_repaired {
                    labels = repair_created_labels(
                        client,
                        org_id,
                        &args.space_id,
                        workitem_id,
                        original_label_references,
                        labels,
                    )
                    .await?;
                    labels_repaired = true;
                    continue;
                }
            }
            Err(error) if is_not_found(&error) => {
                last_observation = "work item returned HTTP 404".into();
            }
            Err(error) => return Err(error),
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(CliError::Api(format!(
                "Work item '{workitem_id}' was created but did not become stable within {} seconds: {}",
                args.wait_timeout,
                last_observation
            )));
        }
        let delay = POLL_DELAYS[delay_index.min(POLL_DELAYS.len() - 1)].min(remaining);
        delay_index += 1;
        sleep(delay).await;
    }
}

async fn create_workitem(
    args: &WiCreateArgs,
    client: &ApiClient,
    org_id: &str,
) -> Result<serde_json::Value> {
    let description =
        resolve_description(args.description.as_ref(), args.description_file.as_ref())?;
    let dynamic_fields = parse_dynamic_fields(&args.fields);
    validate_dynamic_field_overrides(&dynamic_fields, &create_reserved_fields(args, &description))?;

    let field_configs = get_field_configs(client, org_id, &args.space_id, &args.type_id).await?;
    validate_required_create_fields(
        &field_configs,
        &create_provided_fields(args, &description, &dynamic_fields),
    )?;

    let label_references = args
        .labels
        .as_deref()
        .map(parse_label_references)
        .transpose()?;
    let labels = match &label_references {
        Some(references) => {
            resolve_label_references(client, org_id, &args.space_id, references).await?
        }
        None => Vec::new(),
    };
    let body = build_create_body(args, &description, &dynamic_fields, &labels);

    log::debug!(
        "Creating workitem with body: {}",
        serde_json::to_string_pretty(&body).unwrap()
    );
    let data = client
        .post(
            &format!("/oapi/v1/projex/organizations/{org_id}/workitems"),
            &body,
        )
        .await
        .map_err(|error| {
            if label_references.is_some() && is_label_validation_error(&error) {
                CliError::Api(format!(
                    "Work-item creation failed while applying labels. YunXiao may have created a work item without returning its ID; do not retry automatically. Original error: {error}"
                ))
            } else {
                error
            }
        })?;

    if args.wait_timeout == 0 {
        return Ok(data);
    }

    let workitem_id = create_response_id(&data)?.to_string();
    wait_for_stable_workitem(
        client,
        org_id,
        args,
        &workitem_id,
        label_references.as_deref().unwrap_or_default(),
        labels,
    )
    .await
}

async fn update_workitem(
    args: &WiUpdateArgs,
    client: &ApiClient,
    org_id: &str,
) -> Result<serde_json::Value> {
    let description =
        resolve_description(args.description.as_ref(), args.description_file.as_ref())?;
    let dynamic_fields = parse_dynamic_fields(&args.fields);
    validate_dynamic_field_overrides(&dynamic_fields, &update_reserved_fields(args, &description))?;

    if let Some(type_id) = &args.type_id {
        let detail = client
            .get(
                &format!(
                    "/oapi/v1/projex/organizations/{org_id}/workitems/{}",
                    args.workitem_id
                ),
                &[],
            )
            .await?;
        ensure_update_type_is_current(&detail, &args.space_id, &args.workitem_id, type_id)?;
        let _field_configs = get_field_configs(client, org_id, &args.space_id, type_id).await?;
    }

    let label_references = args
        .labels
        .as_deref()
        .map(parse_label_references)
        .transpose()?;
    let mut labels = match &label_references {
        Some(references) => {
            resolve_label_references(client, org_id, &args.space_id, references).await?
        }
        None => Vec::new(),
    };

    let path = format!(
        "/oapi/v1/projex/organizations/{org_id}/workitems/{}",
        args.workitem_id
    );
    let mut body = build_update_body(args, &description, &dynamic_fields, &labels);
    ensure_update_has_changes(&body)?;
    match client.put(&path, &body).await {
        Ok(data) => Ok(data),
        Err(error) if label_references.is_some() && is_label_validation_error(&error) => {
            invalidate_label_cache(org_id, &args.space_id)?;
            labels = resolve_label_references(
                client,
                org_id,
                &args.space_id,
                label_references.as_deref().unwrap_or_default(),
            )
            .await?;
            body = build_update_body(args, &description, &dynamic_fields, &labels);
            client
                .put(&path, &body)
                .await
                .map_err(|error| label_update_error(&args.workitem_id, &labels, error))
        }
        Err(error) => Err(error),
    }
}

/// Change a work item's type to another type of the same category.
///
/// The update endpoint takes the new type as an undocumented `workitemType` key and stores it
/// without validation, so every precondition is checked here first and the result is read back.
async fn convert_workitem(
    args: &WiConvertArgs,
    client: &ApiClient,
    org_id: &str,
) -> Result<serde_json::Value> {
    let base = format!("/oapi/v1/projex/organizations/{org_id}");
    let path = format!("{base}/workitems/{}", args.workitem_id);
    let before = client.get(&path, &[]).await?;
    let current = current_workitem_type(&before)?;

    let actual_space = before
        .get("space")
        .and_then(|space| space.get("id"))
        .and_then(serde_json::Value::as_str);
    if let Some(actual_space) = actual_space.filter(|space| *space != args.space_id) {
        return Err(CliError::Config(format!(
            "Work item '{}' belongs to space '{}', not '{}'.",
            args.workitem_id, actual_space, args.space_id
        )));
    }
    if current.type_id == args.type_id {
        return Err(CliError::Config(format!(
            "Work item '{}' already has type '{}' ({}); nothing to convert.",
            args.workitem_id, current.type_name, current.type_id
        )));
    }

    let space_types = client
        .get(
            &format!("{base}/projects/{}/workitemTypes", args.space_id),
            &[("category", current.category_id)],
        )
        .await?;
    let target = match find_workitem_type(&space_types, &args.type_id) {
        Some(target) => target,
        None => {
            let org_types = client.get(&format!("{base}/workitemTypes"), &[]).await?;
            return Err(reject_convert_target(
                &args.workitem_id,
                &current,
                &args.type_id,
                &space_types,
                &org_types,
            ));
        }
    };

    let workflow = client
        .get(
            &format!(
                "{base}/projects/{}/workitemTypes/{}/workflows",
                args.space_id, target.id
            ),
            &[],
        )
        .await?;
    let status = before.get("status");
    if let Some(status_id) = status
        .and_then(|status| status.get("id"))
        .and_then(serde_json::Value::as_str)
    {
        let status_name = status
            .and_then(|status| status.get("name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("<unnamed>");
        ensure_status_in_target_workflow(
            &args.workitem_id,
            status_id,
            status_name,
            target,
            &workflow_status_ids(&workflow),
        )?;
    }

    let field_configs = get_field_configs(client, org_id, &args.space_id, target.id).await?;
    ensure_required_target_fields(
        &args.workitem_id,
        target,
        &missing_required_target_fields(&field_configs, &before),
    )?;

    client
        .put(&path, &json!({"workitemType": target.id}))
        .await?;
    let after = client.get(&path, &[]).await?;
    ensure_conversion_applied(&before, &after, &args.workitem_id, target)?;
    Ok(after)
}

fn resolve_fields_space_id(args: &WiFieldsArgs) -> Result<&str> {
    match (args.space_id.as_deref(), args.project_id.as_deref()) {
        (Some(space_id), Some(project_id)) if space_id != project_id => Err(CliError::Config(
            format!(
                "--space-id ('{space_id}') and --project-id ('{project_id}') must match when both are supplied."
            ),
        )),
        (Some(space_id), _) => Ok(space_id),
        (_, Some(project_id)) => Ok(project_id),
        (None, None) => Err(CliError::Config(
            "Either --space-id or --project-id must be provided.".into(),
        )),
    }
}

/// Execute work-item sub-operations.
pub(super) async fn exec_workitems(
    args: &WorkitemsArgs,
    client: &ApiClient,
    org_id: &Option<String>,
    format: &OutputFormat,
) -> Result<()> {
    let oid = require_org(org_id)?;
    match &args.command {
        WorkitemsCmds::Search(s) => exec_workitems_search(s, oid, client, format).await?,
        WorkitemsCmds::Get(g) => {
            let data = exec_workitems_get(g, oid, client).await?;
            output::print_output(&data, format)?;
        }
        WorkitemsCmds::Create(c) => {
            let data = create_workitem(c, client, oid).await?;
            output::print_output(&data, format)?;
        }
        WorkitemsCmds::Update(u) => {
            let data = update_workitem(u, client, oid).await?;
            output::print_output(&data, format)?;
        }
        WorkitemsCmds::Convert(c) => {
            let data = convert_workitem(c, client, oid).await?;
            output::print_output(&data, format)?;
        }
        WorkitemsCmds::Types(t) => {
            let mut params: Vec<(&str, &str)> = Vec::new();
            let path = if let Some(ref c) = t.category {
                params.push(("category", c.as_str()));
                format!(
                    "/oapi/v1/projex/organizations/{oid}/projects/{}/workitemTypes",
                    t.space_id
                )
            } else {
                format!("/oapi/v1/projex/organizations/{oid}/workitemTypes")
            };

            let data = client.get(&path, &params).await?;

            let filtered = if let Some(ref kw) = t.keyword {
                let kw_lower = kw.to_lowercase();
                if let Some(arr) = data.as_array() {
                    let kept: Vec<serde_json::Value> = arr
                        .iter()
                        .filter(|item| {
                            item.get("name")
                                .and_then(|v| v.as_str())
                                .map(|name| name.to_lowercase().contains(&kw_lower))
                                .unwrap_or(false)
                        })
                        .cloned()
                        .collect();
                    serde_json::Value::Array(kept)
                } else {
                    data
                }
            } else {
                data
            };

            output::print_output(&filtered, format)?;
        }
        WorkitemsCmds::Fields(f) => {
            let space_id = resolve_fields_space_id(f)?;
            let data = client
                .get(
                    &format!(
                        "/oapi/v1/projex/organizations/{oid}/projects/{}/workitemTypes/{}/fields",
                        space_id, f.type_id
                    ),
                    &[],
                )
                .await?;
            output::print_output(&data, format)?;
        }
        WorkitemsCmds::Comments(c) => match &c.command {
            WiCommentsCmds::List(l) => {
                let data = client
                    .get(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/comments",
                            l.workitem_id
                        ),
                        &[],
                    )
                    .await?;
                output::print_output(&data, format)?;
            }
            WiCommentsCmds::Create(cr) => {
                let body = json!({"content": cr.content});
                let data = client
                    .post(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/comments",
                            cr.workitem_id
                        ),
                        &body,
                    )
                    .await?;
                output::print_output(&data, format)?;
            }
        },
        WorkitemsCmds::Attachments(a) => match &a.command {
            WiAttachmentsCmds::List(l) => {
                let data = client
                    .get(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/attachments",
                            l.workitem_id
                        ),
                        &[],
                    )
                    .await?;
                output::print_output(&data, format)?;
            }
        },
        WorkitemsCmds::Flow(f) => {
            if let Some(ref workitem_id) = f.workitem_id {
                let data = client
                    .get(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/workflow",
                            workitem_id
                        ),
                        &[],
                    )
                    .await?;
                output::print_output(&data, format)?;
            } else if let (Some(ref space_id), Some(ref type_id)) = (&f.space_id, &f.type_id) {
                let data = client
                    .get(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/projects/{}/workitemTypes/{}/workflows",
                            space_id, type_id
                        ),
                        &[],
                    )
                    .await?;
                output::print_output(&data, format)?;
            } else {
                return Err(crate::error::CliError::Config(
                    "Either --workitem-id or both --space-id and --type-id must be provided."
                        .into(),
                ));
            }
        }
        WorkitemsCmds::Relations(r) => match &r.command {
            WiRelationsCmds::List(l) => {
                let data = client
                    .get(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/relationRecords",
                            l.workitem_id
                        ),
                        &[("relationType", l.relation_type.as_str())],
                    )
                    .await?;
                output::print_output(&data, format)?;
            }
            WiRelationsCmds::Create(c) => {
                let body = json!({
                    "relationType": c.relation_type,
                    "workitemId": c.target_workitem_id,
                });
                let data = client
                    .post(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/relationRecords",
                            c.workitem_id
                        ),
                        &body,
                    )
                    .await?;
                output::print_output(&data, format)?;
            }
            WiRelationsCmds::Delete(d) => {
                let body = json!({
                    "relationType": d.relation_type,
                    "workitemId": d.target_workitem_id,
                });
                let data = client
                    .delete_with_body(
                        &format!(
                            "/oapi/v1/projex/organizations/{oid}/workitems/{}/relationRecords",
                            d.workitem_id
                        ),
                        &body,
                    )
                    .await?;
                output::print_output(&data, format)?;
            }
        },
    }
    Ok(())
}

fn resolve_search_categories(categories: &[String]) -> String {
    if categories.is_empty() {
        "Req,Task,Bug".to_string()
    } else {
        categories.join(",")
    }
}

fn build_workitems_search_body(s: &WiSearchArgs) -> serde_json::Value {
    let categories = resolve_search_categories(&s.category);
    let conditions_str = ConditionBuilder::new()
        .opt_string_contains("subject", s.keyword.as_deref())
        .opt_string_contains("serialNumber", s.serial_number.as_deref())
        .opt_multi_list_contains("version", "version", s.version_id.as_deref())
        .opt_list_contains("sprint", "sprint", s.sprint_id.as_deref())
        .build();

    let mut body = json!({
        "category": categories,
        "spaceId": s.space_id,
        "page": s.page,
        "perPage": s.page_size,
    });

    if let Some(conds) = conditions_str {
        body["conditions"] = json!(conds);
    }

    body
}

/// Execute work-item search.
///
/// API docs: <https://help.aliyun.com/zh/yunxiao/developer-reference/searchworkitems>
async fn exec_workitems_search(
    s: &WiSearchArgs,
    oid: &str,
    client: &ApiClient,
    format: &OutputFormat,
) -> Result<()> {
    let body = build_workitems_search_body(s);

    let resp = client
        .post_with_headers(
            &format!("/oapi/v1/projex/organizations/{oid}/workitems:search"),
            &body,
        )
        .await?;

    print_pagination_info(&resp.headers);
    output::print_output(&resp.body, format)?;
    Ok(())
}

/// Parse serial number prefix from a serial number like "MMCL-1162".
/// Returns the prefix (part before the last '-'), supporting customCode with hyphens like "AB-CD-12" → "AB-CD".
fn parse_serial_number_prefix(serial_number: &str) -> Option<&str> {
    let last_dash_pos = serial_number.rfind('-')?;
    if last_dash_pos == 0 || last_dash_pos == serial_number.len() - 1 {
        return None;
    }
    let (prefix, _) = serial_number.split_at(last_dash_pos);
    Some(prefix)
}

/// Search for a project by customCode in the organization.
/// Returns the project ID if exactly one match is found.
async fn find_project_by_custom_code(
    client: &ApiClient,
    org_id: &str,
    target_custom_code: &str,
) -> Result<String> {
    let mut all_projects = Vec::new();
    let mut page = 1;
    let per_page = 100;

    loop {
        let body = json!({
            "page": page,
            "perPage": per_page,
        });

        let resp = client
            .post_with_headers(
                &format!("/oapi/v1/projex/organizations/{org_id}/projects:search"),
                &body,
            )
            .await?;

        if let Some(projects) = resp.body.as_array() {
            if projects.is_empty() {
                break;
            }
            all_projects.extend(projects.clone());

            if projects.len() < per_page as usize {
                break;
            }
        } else {
            break;
        }

        page += 1;
        if page > 100 {
            log::warn!("Reached maximum page limit (100), stopping pagination");
            break;
        }
    }

    let matches: Vec<_> = all_projects
        .iter()
        .filter(|p| {
            p.get("customCode")
                .and_then(|v| v.as_str())
                .map(|code| code == target_custom_code)
                .unwrap_or(false)
        })
        .collect();

    match matches.as_slice() {
        [project] => project
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| CliError::Api("Project match found but no ID field present.".into())),
        [] => {
            let available_codes: Vec<String> = all_projects
                .iter()
                .filter_map(|p| p.get("customCode").and_then(|v| v.as_str()))
                .map(|s| s.to_string())
                .collect();
            Err(CliError::Config(format!(
                "No project found with customCode '{}'. Available customCodes: {}",
                target_custom_code,
                available_codes.join(", ")
            )))
        }
        _ => {
            let candidate_ids: Vec<String> = matches
                .iter()
                .filter_map(|p| p.get("id").and_then(|v| v.as_str()))
                .map(|s| s.to_string())
                .collect();
            Err(CliError::Config(format!(
                "Multiple projects found with customCode '{}'. Matching project IDs: {}",
                target_custom_code,
                candidate_ids.join(", ")
            )))
        }
    }
}

/// Build search body for finding work item by serial number.
fn build_get_by_serial_number_body(serial_number: &str, space_id: &str) -> serde_json::Value {
    let categories = resolve_search_categories(&[]);
    let conditions_str = ConditionBuilder::new()
        .string_contains("serialNumber", serial_number)
        .build()
        .unwrap_or_default();

    json!({
        "category": categories,
        "spaceId": space_id,
        "page": 1,
        "perPage": 5,
        "conditions": conditions_str,
    })
}

/// Execute work-items get with support for both internal ID and serial number.
async fn exec_workitems_get(
    args: &WiGetArgs,
    org_id: &str,
    client: &ApiClient,
) -> Result<serde_json::Value> {
    // Path 1: --workitem-id provided (internal ID)
    if let Some(ref workitem_id) = args.workitem_id {
        let data = client
            .get(
                &format!(
                    "/oapi/v1/projex/organizations/{org_id}/workitems/{}",
                    workitem_id
                ),
                &[],
            )
            .await?;
        return Ok(data);
    }

    // Path 2 & 3: --serial-number provided (ArgGroup ensures mutual exclusion with --workitem-id)
    let serial_number = args
        .serial_number
        .as_ref()
        .expect("ArgGroup guarantees that either workitem_id or serial_number is present");

    let space_id = if let Some(ref space_id) = args.space_id {
        // Path 2: serial number + space-id provided
        space_id.clone()
    } else {
        // Path 3: only serial number, need to resolve space-id from customCode prefix
        let prefix = parse_serial_number_prefix(serial_number).ok_or_else(|| {
            CliError::Config(format!(
                "Invalid serial number format '{}'. Expected format: <project code>-<number>.",
                serial_number
            ))
        })?;

        find_project_by_custom_code(client, org_id, prefix).await?
    };

    // Search for the work item by serial number
    let search_body = build_get_by_serial_number_body(serial_number, &space_id);

    let resp = client
        .post_with_headers(
            &format!("/oapi/v1/projex/organizations/{org_id}/workitems:search"),
            &search_body,
        )
        .await?;

    let workitems = resp
        .body
        .as_array()
        .ok_or_else(|| CliError::Api("Search response did not return an array.".into()))?;

    if workitems.is_empty() {
        return Err(CliError::Config(format!(
            "No work item found with serial number '{}'. Serial number matching is exact; please verify the complete number.",
            serial_number
        )));
    }

    if workitems.len() > 1 {
        let matched_ids: Vec<String> = workitems
            .iter()
            .filter_map(|w| w.get("id").and_then(|v| v.as_str()).map(String::from))
            .collect();
        return Err(CliError::Config(format!(
            "Multiple work items found with serial number '{}': {}. Serial number should be unique within a project.",
            serial_number,
            matched_ids.join(", ")
        )));
    }

    let workitem_id = workitems[0]
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CliError::Api("Search result did not include a usable 'id'.".into()))?;

    // Fetch the full work item details
    let data = client
        .get(
            &format!(
                "/oapi/v1/projex/organizations/{org_id}/workitems/{}",
                workitem_id
            ),
            &[],
        )
        .await?;

    Ok(data)
}

#[cfg(test)]
#[path = "workitems_tests.rs"]
mod tests;
