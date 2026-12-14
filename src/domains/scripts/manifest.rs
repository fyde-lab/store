//! Reads a script's `manifest.json`, the format of fyde-scripts'
//! `scrapers/<name>/manifest.json`, into a [`ScriptContent`]. Fields the
//! store doesn't keep (`status`, `homepage`, ...) are ignored.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{ScriptContent, ScriptParameter};

#[derive(Debug, Deserialize)]
struct Manifest {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    short_description: String,
    #[serde(default, rename = "type")]
    script_type: Option<String>,
    #[serde(default)]
    uses_browser: bool,
    #[serde(default)]
    allowed_domains: Vec<String>,
    #[serde(default)]
    parameters: BTreeMap<String, ScriptParameter>,
}

/// `manifest` (JSON) with `source`, as a version's content. Its `type`
/// defaults to `default_type` when the manifest has none. Fails with a
/// message for the uploader if the JSON doesn't fit; the content itself is
/// validated by the service.
pub fn parse(manifest: &[u8], source: String, default_type: &str) -> Result<ScriptContent, String> {
    let manifest: Manifest =
        serde_json::from_slice(manifest).map_err(|err| format!("manifest.json: {err}"))?;
    Ok(ScriptContent {
        name: manifest.name,
        description: manifest.description,
        short_description: manifest.short_description,
        script_type: manifest
            .script_type
            .unwrap_or_else(|| default_type.to_string()),
        source,
        allowed_domains: manifest.allowed_domains,
        parameters: manifest.parameters,
        uses_browser: manifest.uses_browser,
        icon_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::scripts::ScriptParameterType;

    #[test]
    fn reads_a_fyde_scripts_manifest() {
        let manifest = r#"{
            "name": "Alan",
            "short_description": "Décomptes",
            "description": "Se connecte au compte Alan.",
            "homepage": "https://alan.com",
            "uses_browser": true,
            "allowed_domains": ["alan.com", "alan.eu"],
            "parameters": {
                "username": {"label": "Identifiant", "placeholder": "email@example.com", "type": "string", "required": true},
                "password": {"label": "Mot de passe", "type": "string", "required": true, "secret": true}
            },
            "status": {"state": "wip"}
        }"#
        .as_bytes();

        let content = parse(manifest, "return {}".to_string(), "scraper").unwrap();

        assert_eq!(content.name, "Alan");
        assert_eq!(content.script_type, "scraper");
        assert!(content.uses_browser);
        assert_eq!(content.allowed_domains, vec!["alan.com", "alan.eu"]);
        let password = &content.parameters["password"];
        assert!(password.secret && password.required);
        assert_eq!(password.parameter_type, ScriptParameterType::String);
        assert_eq!(content.source, "return {}");
    }

    #[test]
    fn the_manifests_own_type_wins() {
        let content = parse(
            br#"{"name": "X", "type": "parser"}"#,
            String::new(),
            "scraper",
        )
        .unwrap();

        assert_eq!(content.script_type, "parser");
    }

    #[test]
    fn explains_a_bad_manifest() {
        let err = parse(br#"{"description": "no name"}"#, String::new(), "scraper").unwrap_err();

        assert!(
            err.contains("manifest.json") && err.contains("name"),
            "{err}"
        );
    }
}
