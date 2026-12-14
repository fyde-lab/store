use std::collections::{BTreeMap, HashSet};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::{Validate, ValidationError};

// The same bounds as fyde-server's `admin::ScriptContent`, so whatever the
// store serves, the server and its clients accept.
pub const MAX_SCRIPT_NAME_LEN: u64 = 128;
pub const MAX_SCRIPT_DESCRIPTION_LEN: u64 = 4096;
pub const MAX_SCRIPT_SHORT_DESCRIPTION_LEN: u64 = 256;
pub const MAX_SCRIPT_SOURCE_SIZE: usize = 1024 * 1024;
pub const MAX_ALLOWED_DOMAINS: usize = 64;
pub const MAX_DOMAIN_LEN: usize = 253;
pub const MAX_PARAMETERS: usize = 64;
pub const MAX_PARAMETER_KEY_LEN: usize = 64;
pub const MAX_PARAMETER_LABEL_LEN: usize = 128;
pub const MAX_PARAMETER_PLACEHOLDER_LEN: usize = 256;
pub const MAX_PARAMETER_CHOICES: usize = 32;
pub const MAX_PARAMETER_CHOICE_LEN: usize = 128;
pub const MAX_REVIEW_NOTE_LEN: u64 = 4096;

/// Every script type fyde knows: `scraper` (logs into a site and fetches
/// documents) and `parser` (classifies uploaded documents).
pub const SCRIPT_TYPES: [&str; 2] = ["scraper", "parser"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptParameterType {
    String,
    Number,
    Boolean,
}

/// A value a script needs from its user before it can run, as fyde-server
/// carries it (`scripts.v1.ScriptParameter`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptParameter {
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    /// `type` in manifests and the store's JSON; `parameter_type` in
    /// fyde-server's database, read by the import.
    #[serde(rename = "type", alias = "parameter_type")]
    pub parameter_type: ScriptParameterType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub choices: Vec<ScriptParameterChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptParameterChoice {
    pub value: String,
    pub label: String,
}

/// Everything one version of a script holds.
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct ScriptContent {
    #[validate(length(min = 1, max = MAX_SCRIPT_NAME_LEN))]
    pub name: String,
    #[validate(length(max = MAX_SCRIPT_DESCRIPTION_LEN))]
    pub description: String,
    #[validate(length(max = MAX_SCRIPT_SHORT_DESCRIPTION_LEN))]
    pub short_description: String,
    #[validate(custom(function = "known_type"))]
    pub script_type: String,
    /// The Lua source.
    #[validate(custom(function = "source_size"))]
    pub source: String,
    /// The only hosts (and their subdomains) the script may reach.
    #[validate(custom(function = "allowed_domains_bounds"))]
    pub allowed_domains: Vec<String>,
    /// Keyed by the parameter's machine name.
    #[validate(custom(function = "parameters_bounds"))]
    pub parameters: BTreeMap<String, ScriptParameter>,
    pub uses_browser: bool,
    /// Set by the service from the uploaded icon, never by a client.
    pub icon_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    /// Waiting for an admin.
    Pending,
    /// Served to fyde, until a later version is approved.
    Approved,
    /// Refused by an admin, with a note.
    Rejected,
    /// Replaced by a newer upload before anyone reviewed it.
    Superseded,
}

impl ReviewStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewStatus::Pending => "pending",
            ReviewStatus::Approved => "approved",
            ReviewStatus::Rejected => "rejected",
            ReviewStatus::Superseded => "superseded",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(ReviewStatus::Pending),
            "approved" => Some(ReviewStatus::Approved),
            "rejected" => Some(ReviewStatus::Rejected),
            "superseded" => Some(ReviewStatus::Superseded),
            _ => None,
        }
    }
}

/// A script's identity and owner. Its name and everything else live in its
/// versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub owner_username: String,
    pub created_at: SystemTime,
}

/// One upload of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptVersion {
    pub script_id: Uuid,
    /// From 1, one more than the script's previous version.
    pub version: u64,
    pub content: ScriptContent,
    /// `None` once its uploader is deleted.
    pub uploaded_by: Option<Uuid>,
    pub uploaded_at: SystemTime,
    pub review: Review,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub status: ReviewStatus,
    pub note: String,
    /// `None` until reviewed, or once its reviewer is deleted.
    pub reviewed_by: Option<Uuid>,
    pub reviewed_at: Option<SystemTime>,
}

impl Review {
    pub fn pending() -> Self {
        Self {
            status: ReviewStatus::Pending,
            note: String::new(),
            reviewed_by: None,
            reviewed_at: None,
        }
    }
}

/// What listings show of one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSummary {
    pub version: u64,
    pub name: String,
    pub short_description: String,
    pub script_type: String,
    pub icon_id: Option<Uuid>,
    pub uploaded_at: SystemTime,
    pub status: ReviewStatus,
    pub note: String,
    pub reviewed_at: Option<SystemTime>,
}

/// Where a script stands, as the public listing shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListingStatus {
    /// An approved version is served, and nothing newer awaits review.
    Approved,
    /// An approved version is served, and a newer one awaits review.
    UpdatePending,
    /// No version was ever approved; the latest awaits review.
    Pending,
    /// No version was ever approved; the latest was rejected.
    Rejected,
}

/// A script in a listing: its latest version and, if any, the version
/// served (the latest approved one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptSummary {
    pub script: Script,
    pub latest: VersionSummary,
    pub live: Option<VersionSummary>,
    pub status: ListingStatus,
}

/// A script with its whole history, newest version first, as one viewer
/// may see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptDetails {
    pub summary: ScriptSummary,
    pub versions: Vec<VersionSummary>,
    /// Whether the viewer may update or delete it, see unapproved
    /// versions, and read review notes.
    pub can_manage: bool,
}

/// A version with its content, as one viewer may see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDetails {
    pub version: ScriptVersion,
    /// Whether the viewer may review it now: an admin, while it's the
    /// latest version and pending.
    pub can_review: bool,
}

/// A version awaiting review, as the admins' queue lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingVersion {
    pub script_id: Uuid,
    pub version: u64,
    pub name: String,
    pub owner_username: String,
    pub uploaded_at: SystemTime,
    /// Whether an earlier version is already served (an update rather than
    /// a new script).
    pub is_update: bool,
}

/// Who is acting, from its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actor {
    pub id: Uuid,
    pub is_admin: bool,
}

/// A new script, its first version pending review.
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct Upload {
    pub actor: Actor,
    #[validate(nested)]
    pub content: ScriptContent,
    /// An image for the script's icon, if any.
    pub icon: Option<Vec<u8>>,
}

/// A script published by a program (fyde-scripts' `publish`): a new
/// version of `actor`'s own script with the same name, or a new script.
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct Publish {
    pub actor: Actor,
    #[validate(nested)]
    pub content: ScriptContent,
    /// An image for the script's icon. `None` keeps the previous version's.
    pub icon: Option<Vec<u8>>,
}

/// What [`super::ScriptsService::publish`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub script_id: Uuid,
    /// The version now latest: the new one, or the unchanged latest.
    pub version: u64,
    pub status: ReviewStatus,
    /// Whether a version was added. `false` when the latest version already
    /// held this very content, whatever its status.
    pub changed: bool,
}

/// A new version of `script_id`, pending review. Any version of it still
/// pending is superseded.
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct UploadVersion {
    pub actor: Actor,
    pub script_id: Uuid,
    #[validate(nested)]
    pub content: ScriptContent,
    /// An image for the script's icon. `None` keeps the previous version's.
    pub icon: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Reject,
}

/// An admin's review of `script_id`'s `version`.
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct ReviewVersion {
    pub actor: Actor,
    pub script_id: Uuid,
    pub version: u64,
    pub decision: Decision,
    /// Shown to the author. Required to reject.
    #[validate(length(max = MAX_REVIEW_NOTE_LEN))]
    pub note: String,
}

/// A script's live version: its latest approved one, what fyde is served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveScript {
    pub script_id: Uuid,
    pub version: u64,
    /// Without its source ([`ScriptContent::source`] empty) when listed.
    pub content: ScriptContent,
    /// When this version was approved.
    pub last_updated: SystemTime,
}

/// A script copied from fyde-server's database by the import, keeping its
/// id and version number, which fyde clients refer to it by.
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct ImportScript {
    pub script_id: Uuid,
    pub version: u64,
    /// Was public on the server: imported approved, else pending.
    pub approved: bool,
    #[validate(nested)]
    pub content: ScriptContent,
    /// The admin running the import, made its owner and reviewer.
    pub owner_id: Uuid,
    pub last_updated: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteScript {
    pub actor: Actor,
    pub script_id: Uuid,
}

fn invalid(code: &'static str, message: String) -> ValidationError {
    ValidationError::new(code).with_message(message.into())
}

fn known_type(script_type: &str) -> Result<(), ValidationError> {
    if SCRIPT_TYPES.contains(&script_type) {
        Ok(())
    } else {
        Err(invalid(
            "type",
            format!("must be one of {}", SCRIPT_TYPES.join(", ")),
        ))
    }
}

fn source_size(source: &str) -> Result<(), ValidationError> {
    if source.trim().is_empty() || source.len() > MAX_SCRIPT_SOURCE_SIZE {
        return Err(invalid(
            "length",
            format!("must be from 1 to {MAX_SCRIPT_SOURCE_SIZE} bytes"),
        ));
    }
    Ok(())
}

fn allowed_domains_bounds(domains: &[String]) -> Result<(), ValidationError> {
    if domains.len() > MAX_ALLOWED_DOMAINS {
        return Err(invalid(
            "length",
            format!("must hold at most {MAX_ALLOWED_DOMAINS} domains"),
        ));
    }
    if domains
        .iter()
        .any(|domain| domain.is_empty() || domain.chars().count() > MAX_DOMAIN_LEN)
    {
        return Err(invalid(
            "length",
            format!("each domain must be from 1 to {MAX_DOMAIN_LEN} characters"),
        ));
    }
    Ok(())
}

fn parameters_bounds(
    parameters: &BTreeMap<String, ScriptParameter>,
) -> Result<(), ValidationError> {
    if parameters.len() > MAX_PARAMETERS {
        return Err(invalid(
            "length",
            format!("must hold at most {MAX_PARAMETERS} parameters"),
        ));
    }
    for (key, parameter) in parameters {
        if key.is_empty() || key.chars().count() > MAX_PARAMETER_KEY_LEN {
            return Err(invalid(
                "length",
                format!("each name must be from 1 to {MAX_PARAMETER_KEY_LEN} characters"),
            ));
        }
        if parameter.label.is_empty() || parameter.label.chars().count() > MAX_PARAMETER_LABEL_LEN {
            return Err(invalid(
                "length",
                format!(
                    "the label of {key:?} must be from 1 to {MAX_PARAMETER_LABEL_LEN} characters"
                ),
            ));
        }
        if parameter.placeholder.chars().count() > MAX_PARAMETER_PLACEHOLDER_LEN {
            return Err(invalid(
                "length",
                format!(
                    "the placeholder of {key:?} must be at most {MAX_PARAMETER_PLACEHOLDER_LEN} characters"
                ),
            ));
        }
        choices_bounds(key, parameter)?;
    }
    Ok(())
}

/// A parameter's choices: only on a string parameter, at most
/// [`MAX_PARAMETER_CHOICES`], each value and label from 1 to
/// [`MAX_PARAMETER_CHOICE_LEN`] characters and each value unique.
fn choices_bounds(key: &str, parameter: &ScriptParameter) -> Result<(), ValidationError> {
    if parameter.choices.is_empty() {
        return Ok(());
    }
    if parameter.parameter_type != ScriptParameterType::String {
        return Err(invalid(
            "choices",
            format!("only a string parameter can have choices, not {key:?}"),
        ));
    }
    if parameter.choices.len() > MAX_PARAMETER_CHOICES {
        return Err(invalid(
            "length",
            format!("{key:?} must have at most {MAX_PARAMETER_CHOICES} choices"),
        ));
    }
    let within_bounds =
        |text: &str| !text.is_empty() && text.chars().count() <= MAX_PARAMETER_CHOICE_LEN;
    let mut values = HashSet::new();
    for choice in &parameter.choices {
        if !within_bounds(&choice.value) || !within_bounds(&choice.label) {
            return Err(invalid(
                "length",
                format!(
                    "each choice of {key:?} must have a value and a label from 1 to {MAX_PARAMETER_CHOICE_LEN} characters"
                ),
            ));
        }
        if !values.insert(choice.value.as_str()) {
            return Err(invalid(
                "choices",
                format!("{key:?} has the choice {:?} more than once", choice.value),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) struct FakeContent {
    content: ScriptContent,
}

#[cfg(test)]
impl FakeContent {
    pub(crate) fn new() -> Self {
        Self {
            content: ScriptContent {
                name: "Example".to_string(),
                description: "Fetches example documents.".to_string(),
                short_description: "Example documents".to_string(),
                script_type: "scraper".to_string(),
                source: "return { run = function() end }".to_string(),
                allowed_domains: vec!["example.com".to_string()],
                parameters: BTreeMap::from([(
                    "username".to_string(),
                    ScriptParameter {
                        label: "Username".to_string(),
                        placeholder: String::new(),
                        parameter_type: ScriptParameterType::String,
                        required: true,
                        secret: false,
                        choices: vec![],
                    },
                )]),
                uses_browser: false,
                icon_id: None,
            },
        }
    }

    pub(crate) fn with_name(mut self, name: impl Into<String>) -> Self {
        self.content.name = name.into();
        self
    }

    pub(crate) fn with_icon_id(mut self, icon_id: Option<Uuid>) -> Self {
        self.content.icon_id = icon_id;
        self
    }

    pub(crate) fn build(self) -> ScriptContent {
        self.content
    }
}

#[cfg(test)]
pub(crate) struct FakeScriptVersion {
    version: ScriptVersion,
}

#[cfg(test)]
impl FakeScriptVersion {
    pub(crate) fn new(script_id: Uuid) -> Self {
        Self {
            version: ScriptVersion {
                script_id,
                version: 1,
                content: FakeContent::new().build(),
                uploaded_by: None,
                uploaded_at: crate::testing::time(1_700_000_000),
                review: Review::pending(),
            },
        }
    }

    pub(crate) fn with_version(mut self, version: u64) -> Self {
        self.version.version = version;
        self
    }

    pub(crate) fn with_content(mut self, content: ScriptContent) -> Self {
        self.version.content = content;
        self
    }

    pub(crate) fn with_uploaded_by(mut self, user_id: Uuid) -> Self {
        self.version.uploaded_by = Some(user_id);
        self
    }

    pub(crate) fn with_uploaded_at(mut self, at: SystemTime) -> Self {
        self.version.uploaded_at = at;
        self
    }

    pub(crate) fn with_review(mut self, review: Review) -> Self {
        self.version.review = review;
        self
    }

    pub(crate) fn build(self) -> ScriptVersion {
        self.version
    }
}

#[cfg(test)]
pub(crate) struct FakeScript {
    script: Script,
}

#[cfg(test)]
impl FakeScript {
    pub(crate) fn new() -> Self {
        Self {
            script: Script {
                id: Uuid::now_v7(),
                owner_id: Uuid::now_v7(),
                owner_username: crate::testing::random_username(),
                created_at: crate::testing::time(1_700_000_000),
            },
        }
    }

    pub(crate) fn with_owner(mut self, id: Uuid, username: impl Into<String>) -> Self {
        self.script.owner_id = id;
        self.script.owner_username = username.into();
        self
    }

    pub(crate) fn build(self) -> Script {
        self.script
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(content: ScriptContent) -> Result<(), validator::ValidationErrors> {
        content.validate()
    }

    #[test]
    fn accepts_a_valid_content() {
        assert!(validate(FakeContent::new().build()).is_ok());
    }

    #[test]
    fn refuses_unknown_types_and_empty_sources() {
        let mut content = FakeContent::new().build();
        content.script_type = "virus".to_string();
        assert!(validate(content).is_err());

        let mut content = FakeContent::new().build();
        content.source = "  \n".to_string();
        assert!(validate(content).is_err());
    }

    #[test]
    fn refuses_choices_on_a_non_string_parameter() {
        let mut content = FakeContent::new().build();
        content.parameters.insert(
            "count".to_string(),
            ScriptParameter {
                label: "Count".to_string(),
                placeholder: String::new(),
                parameter_type: ScriptParameterType::Number,
                required: false,
                secret: false,
                choices: vec![ScriptParameterChoice {
                    value: "1".to_string(),
                    label: "One".to_string(),
                }],
            },
        );

        assert!(validate(content).is_err());
    }

    #[test]
    fn refuses_duplicate_choices_and_empty_labels() {
        let mut content = FakeContent::new().build();
        let choice = ScriptParameterChoice {
            value: "sms".to_string(),
            label: "SMS".to_string(),
        };
        content.parameters.insert(
            "otp".to_string(),
            ScriptParameter {
                label: "Code".to_string(),
                placeholder: String::new(),
                parameter_type: ScriptParameterType::String,
                required: false,
                secret: false,
                choices: vec![choice.clone(), choice],
            },
        );
        assert!(validate(content).is_err());

        let mut content = FakeContent::new().build();
        if let Some(parameter) = content.parameters.get_mut("username") {
            parameter.label.clear();
        }
        assert!(validate(content).is_err());
    }

    #[test]
    fn statuses_round_trip() {
        for status in [
            ReviewStatus::Pending,
            ReviewStatus::Approved,
            ReviewStatus::Rejected,
            ReviewStatus::Superseded,
        ] {
            assert_eq!(ReviewStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(ReviewStatus::parse("lost"), None);
    }
}
