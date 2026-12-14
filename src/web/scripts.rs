//! Scripts: the public listing, a script's page and its versions, and the
//! upload forms.

use askama::Template;
use axum::extract::{Multipart, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use uuid::Uuid;

use super::auth::{CurrentUser, Nav, SignedIn};
use super::error::page;
use super::{AppState, WebError};
use crate::domains::icons::image_type;
use crate::domains::scripts::{
    Actor, DeleteScript, ListingStatus, ReviewStatus, SCRIPT_TYPES, ScriptParameterType,
    ScriptSummary, ScriptsError, Upload, UploadVersion, VersionDetails, manifest,
};
use crate::domains::users::User;
use crate::tools::time::date;

pub fn actor(user: &User) -> Actor {
    Actor {
        id: user.id,
        is_admin: user.is_admin(),
    }
}

fn listing_label(status: ListingStatus) -> (&'static str, &'static str) {
    match status {
        ListingStatus::Approved => ("approved", "Approved"),
        ListingStatus::UpdatePending => ("update-pending", "Approved · update pending review"),
        ListingStatus::Pending => ("pending", "Pending review"),
        ListingStatus::Rejected => ("rejected", "Rejected"),
    }
}

struct ScriptRow {
    id: Uuid,
    name: String,
    short_description: String,
    script_type: String,
    owner: String,
    icon_id: Option<Uuid>,
    live_version: Option<u64>,
    status_class: &'static str,
    status_label: &'static str,
}

impl From<ScriptSummary> for ScriptRow {
    fn from(summary: ScriptSummary) -> Self {
        let (status_class, status_label) = listing_label(summary.status);
        // What fyde serves if anything, else the latest upload.
        let shown = summary.live.as_ref().unwrap_or(&summary.latest);
        Self {
            id: summary.script.id,
            name: shown.name.clone(),
            short_description: shown.short_description.clone(),
            script_type: shown.script_type.clone(),
            owner: summary.script.owner_username,
            icon_id: summary.live.as_ref().and_then(|live| live.icon_id),
            live_version: summary.live.as_ref().map(|live| live.version),
            status_class,
            status_label,
        }
    }
}

#[derive(Template)]
#[template(path = "scripts.html")]
struct ScriptsPage {
    nav: Nav,
    title: &'static str,
    intro: &'static str,
    scripts: Vec<ScriptRow>,
}

/// The public listing: every script, whatever its status.
pub async fn list(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
) -> Result<Response, WebError> {
    let scripts = state.scripts.list().await?;
    page(
        StatusCode::OK,
        &ScriptsPage {
            nav: Nav::of(user.as_ref()),
            title: "Scripts",
            intro: "Every script published to the store. Fyde only offers the approved ones.",
            scripts: scripts.into_iter().map(ScriptRow::from).collect(),
        },
    )
}

pub async fn list_mine(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
) -> Result<Response, WebError> {
    let scripts = state.scripts.list_owned(user.id).await?;
    page(
        StatusCode::OK,
        &ScriptsPage {
            nav: Nav::of(Some(&user)),
            title: "My scripts",
            intro: "The scripts you uploaded.",
            scripts: scripts.into_iter().map(ScriptRow::from).collect(),
        },
    )
}

struct VersionRow {
    number: u64,
    name: String,
    uploaded_at: String,
    status: &'static str,
    note: String,
    viewable: bool,
}

#[derive(Template)]
#[template(path = "script.html")]
struct ScriptPage {
    nav: Nav,
    id: Uuid,
    name: String,
    short_description: String,
    script_type: String,
    owner: String,
    icon_id: Option<Uuid>,
    live_version: Option<u64>,
    status_class: &'static str,
    status_label: &'static str,
    versions: Vec<VersionRow>,
    can_manage: bool,
}

pub async fn show(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(script_id): Path<Uuid>,
) -> Result<Response, WebError> {
    let details = state
        .scripts
        .details(user.as_ref().map(actor), script_id)
        .await?
        .ok_or(WebError::NotFound)?;
    let can_manage = details.can_manage;
    let versions = details
        .versions
        .into_iter()
        .map(|version| VersionRow {
            number: version.version,
            name: version.name,
            uploaded_at: date(version.uploaded_at),
            status: version.status.as_str(),
            note: version.note,
            viewable: can_manage || version.status == ReviewStatus::Approved,
        })
        .collect();
    let row = ScriptRow::from(details.summary);
    page(
        StatusCode::OK,
        &ScriptPage {
            nav: Nav::of(user.as_ref()),
            id: row.id,
            name: row.name,
            short_description: row.short_description,
            script_type: row.script_type,
            owner: row.owner,
            icon_id: row.icon_id,
            live_version: row.live_version,
            status_class: row.status_class,
            status_label: row.status_label,
            versions,
            can_manage,
        },
    )
}

struct ParameterRow {
    key: String,
    label: String,
    kind: &'static str,
    required: bool,
    secret: bool,
    choices: String,
}

#[derive(Template)]
#[template(path = "version.html")]
pub struct VersionPage {
    nav: Nav,
    id: Uuid,
    version: u64,
    name: String,
    short_description: String,
    description: String,
    script_type: String,
    icon_id: Option<Uuid>,
    uses_browser: bool,
    allowed_domains: Vec<String>,
    parameters: Vec<ParameterRow>,
    source: String,
    uploaded_at: String,
    status: &'static str,
    note: String,
    can_review: bool,
    review_error: Option<String>,
}

/// A version's page, with the review form for an admin while it's the
/// latest and pending. `review_error` explains a review just refused.
pub async fn version_page(
    state: &AppState,
    user: Option<&User>,
    script_id: Uuid,
    version: u64,
    review_error: Option<String>,
) -> Result<VersionPage, WebError> {
    let VersionDetails {
        version: found,
        can_review,
    } = state
        .scripts
        .fetch_version(user.map(actor), script_id, version)
        .await?;
    let content = found.content;
    Ok(VersionPage {
        nav: Nav::of(user),
        id: script_id,
        version,
        name: content.name,
        short_description: content.short_description,
        description: content.description,
        script_type: content.script_type,
        icon_id: content.icon_id,
        uses_browser: content.uses_browser,
        allowed_domains: content.allowed_domains,
        parameters: content
            .parameters
            .into_iter()
            .map(|(key, parameter)| ParameterRow {
                key,
                label: parameter.label,
                kind: match parameter.parameter_type {
                    ScriptParameterType::String => "text",
                    ScriptParameterType::Number => "number",
                    ScriptParameterType::Boolean => "yes/no",
                },
                required: parameter.required,
                secret: parameter.secret,
                choices: parameter
                    .choices
                    .into_iter()
                    .map(|choice| choice.value)
                    .collect::<Vec<_>>()
                    .join(", "),
            })
            .collect(),
        source: content.source,
        uploaded_at: date(found.uploaded_at),
        status: found.review.status.as_str(),
        note: found.review.note,
        can_review,
        review_error,
    })
}

pub async fn show_version(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((script_id, version)): Path<(Uuid, u64)>,
) -> Result<Response, WebError> {
    let version = version_page(&state, user.as_ref(), script_id, version, None).await?;
    page(StatusCode::OK, &version)
}

#[derive(Template)]
#[template(path = "upload.html")]
struct UploadPage {
    nav: Nav,
    title: String,
    action: String,
    is_update: bool,
    script_types: &'static [&'static str],
    error: Option<String>,
}

pub async fn new_form(SignedIn(user): SignedIn) -> Result<Response, WebError> {
    page(
        StatusCode::OK,
        &UploadPage {
            nav: Nav::of(Some(&user)),
            title: "Upload a script".to_string(),
            action: "/scripts".to_string(),
            is_update: false,
            script_types: &SCRIPT_TYPES,
            error: None,
        },
    )
}

pub async fn new_version_form(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
    Path(script_id): Path<Uuid>,
) -> Result<Response, WebError> {
    let details = state
        .scripts
        .details(Some(actor(&user)), script_id)
        .await?
        .ok_or(WebError::NotFound)?;
    if !details.can_manage {
        return Err(WebError::Forbidden(
            "Only its owner or an admin can update a script.".to_string(),
        ));
    }
    page(
        StatusCode::OK,
        &UploadPage {
            nav: Nav::of(Some(&user)),
            title: format!("New version of {}", details.summary.latest.name),
            action: format!("/scripts/{script_id}/versions"),
            is_update: true,
            script_types: &SCRIPT_TYPES,
            error: None,
        },
    )
}

/// The files of an upload form.
pub(super) struct UploadedFiles {
    pub manifest: Vec<u8>,
    pub source: String,
    pub icon: Option<Vec<u8>>,
    pub script_type: String,
}

/// Reads the upload form. Fails with a message for the uploader.
pub(super) async fn read_upload(mut multipart: Multipart) -> Result<UploadedFiles, String> {
    let mut manifest = None;
    let mut source = None;
    let mut icon = None;
    let mut script_type = String::from(SCRIPT_TYPES[0]);
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| format!("couldn't read the form: {err}"))?
    {
        let name = field.name().unwrap_or_default().to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|err| format!("couldn't read {name}: {err}"))?;
        match name.as_str() {
            "manifest" => manifest = Some(bytes.to_vec()),
            "script" => {
                source = Some(
                    String::from_utf8(bytes.to_vec())
                        .map_err(|_| "script.lua must be UTF-8 text".to_string())?,
                )
            }
            // An empty file input still sends a part, with no content.
            "icon" if !bytes.is_empty() => icon = Some(bytes.to_vec()),
            "type" => script_type = String::from_utf8_lossy(&bytes).into_owned(),
            _ => {}
        }
    }
    Ok(UploadedFiles {
        manifest: manifest.ok_or("manifest.json is missing")?,
        source: source.ok_or("script.lua is missing")?,
        icon,
        script_type,
    })
}

fn upload_error_page(
    user: &User,
    action: String,
    is_update: bool,
    error: String,
) -> Result<Response, WebError> {
    page(
        StatusCode::UNPROCESSABLE_ENTITY,
        &UploadPage {
            nav: Nav::of(Some(user)),
            title: if is_update {
                "Upload a new version".to_string()
            } else {
                "Upload a script".to_string()
            },
            action,
            is_update,
            script_types: &SCRIPT_TYPES,
            error: Some(error),
        },
    )
}

pub async fn upload(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
    multipart: Multipart,
) -> Result<Response, WebError> {
    let action = "/scripts".to_string();
    let files = match read_upload(multipart).await {
        Ok(files) => files,
        Err(error) => return upload_error_page(&user, action, false, error),
    };
    let content = match manifest::parse(&files.manifest, files.source, &files.script_type) {
        Ok(content) => content,
        Err(error) => return upload_error_page(&user, action, false, error),
    };
    let uploaded = state
        .scripts
        .upload(Upload {
            actor: actor(&user),
            content,
            icon: files.icon,
        })
        .await;
    match uploaded {
        Ok(script_id) => Ok(Redirect::to(&format!("/scripts/{script_id}")).into_response()),
        Err(ScriptsError::InvalidInput(error)) => upload_error_page(&user, action, false, error),
        Err(err) => Err(err.into()),
    }
}

pub async fn upload_version(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
    Path(script_id): Path<Uuid>,
    multipart: Multipart,
) -> Result<Response, WebError> {
    let action = format!("/scripts/{script_id}/versions");
    let files = match read_upload(multipart).await {
        Ok(files) => files,
        Err(error) => return upload_error_page(&user, action, true, error),
    };
    let content = match manifest::parse(&files.manifest, files.source, &files.script_type) {
        Ok(content) => content,
        Err(error) => return upload_error_page(&user, action, true, error),
    };
    let uploaded = state
        .scripts
        .upload_version(UploadVersion {
            actor: actor(&user),
            script_id,
            content,
            icon: files.icon,
        })
        .await;
    match uploaded {
        Ok(version) => {
            Ok(Redirect::to(&format!("/scripts/{script_id}/versions/{version}")).into_response())
        }
        Err(ScriptsError::InvalidInput(error)) => upload_error_page(&user, action, true, error),
        Err(err) => Err(err.into()),
    }
}

pub async fn delete(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
    Path(script_id): Path<Uuid>,
) -> Result<Response, WebError> {
    state
        .scripts
        .delete(DeleteScript {
            actor: actor(&user),
            script_id,
        })
        .await?;
    Ok(Redirect::to("/my/scripts").into_response())
}

/// An icon, typed by its own magic bytes. Icons never change, so browsers
/// may keep them for good.
pub async fn icon(
    State(state): State<AppState>,
    Path(icon_id): Path<Uuid>,
) -> Result<Response, WebError> {
    let icon = state
        .icons
        .fetch(icon_id)
        .await?
        .ok_or(WebError::NotFound)?;
    let content_type = image_type(&icon.content).unwrap_or("application/octet-stream");
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        icon.content,
    )
        .into_response())
}
