use crate::credentials;
use crate::models::{AdditionalBundle, PlatformPackage, PluginDiagnostics, PluginRelease};
use crate::operation_progress::OperationProgressReporter;
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use reqwest::header::AUTHORIZATION;
use reqwest::{Client, Request, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const DEV_API_ORIGIN: &str = "https://moazelgabry.com";
pub const DEV_API_BASE: &str = "https://moazelgabry.com/wp-json/moaz-releases/v1";

const HYOGEN_BUNDLE_IDENTIFIER: &str = "com.moazelgabry.hyogen.dev";
const HYOGEN_BUNDLE_NAME: &str = "Hyogen.ofx.bundle";
const HYOGEN_MODULES_BUNDLE_IDENTIFIER: &str = "com.moazelgabry.hyogen.modules";
const HYOGEN_MODULES_BUNDLE_NAME: &str = "HyogenModules.ofx.bundle";
const HOST_PROCESSES: &[&str] = &[
    "Resolve",
    "DaVinci Resolve",
    "Fusion",
    "Fusion Studio",
    "Nuke",
    "NukeX",
    "NukeStudio",
    "Hiero",
];

#[derive(Debug, Clone)]
pub struct ValidatedDevelopmentRelease {
    pub plugin_slug: String,
    pub plugin_name: String,
    pub access_mode: Option<String>,
    pub license_url: Option<String>,
    pub channel: String,
    pub state: String,
    pub keep_for_rollback: bool,
    pub release: PluginRelease,
}

#[derive(Debug, Clone, Default)]
pub struct ValidatedDevelopmentCatalog {
    pub email: Option<String>,
    pub plugin_grants: Option<Vec<String>>,
    pub private_plugin_icons: HashMap<String, String>,
    pub releases: Vec<ValidatedDevelopmentRelease>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct DevelopmentCatalogResponse {
    schema_version: u32,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    plugin_grants: Option<Vec<String>>,
    // Older WordPress responses serialize an empty PHP array as `[]` even
    // though this field is a map when populated. Accept only that empty
    // legacy form; non-empty arrays remain invalid.
    #[serde(default, deserialize_with = "deserialize_plugin_icons")]
    plugin_icons: HashMap<String, String>,
    releases: Vec<DevelopmentRelease>,
}

fn deserialize_plugin_icons<'de, D>(
    deserializer: D,
) -> std::result::Result<HashMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum PluginIcons {
        Object(HashMap<String, String>),
        Sequence(Vec<serde::de::IgnoredAny>),
    }

    match PluginIcons::deserialize(deserializer)? {
        PluginIcons::Object(icons) => Ok(icons),
        PluginIcons::Sequence(icons) if icons.is_empty() => Ok(HashMap::new()),
        PluginIcons::Sequence(_) => Err(serde::de::Error::custom(
            "plugin_icons must be an object or an empty array",
        )),
    }
}

#[derive(Debug, Deserialize)]
struct DevelopmentRelease {
    plugin: DevelopmentPlugin,
    version: String,
    channel: String,
    state: String,
    #[serde(default)]
    highlights: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    diagnostics: Option<PluginDiagnostics>,
    #[serde(default)]
    keep_for_rollback: bool,
    published_at: Option<String>,
    artifacts: Vec<DevelopmentArtifact>,
}

#[derive(Debug, Deserialize)]
struct DevelopmentPlugin {
    slug: String,
    name: String,
    bundle_identifier: String,
    #[serde(default)]
    access_mode: Option<String>,
    #[serde(default)]
    license_url: Option<String>,
    #[serde(default)]
    bundle_metadata: Vec<DevelopmentBundleMetadata>,
}

#[derive(Debug, Deserialize, Clone)]
struct DevelopmentBundleMetadata {
    bundle_name: String,
    bundle_identifier: String,
}

#[derive(Debug, Deserialize)]
struct DevelopmentArtifact {
    id: u64,
    platform: String,
    architecture: String,
    filename: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct DownloadTicketResponse {
    ticket: String,
    download_path: String,
}

#[derive(Debug, Serialize)]
struct DownloadTicketRequest {
    artifact_id: u64,
}

pub async fn validate_token_and_catalog(token: &str) -> Result<ValidatedDevelopmentCatalog> {
    let token = credentials::validate_invitation_token(token)?;
    let client = catalog_client()?;
    fetch_catalog(&client, token).await
}

pub async fn catalog_from_credential() -> Result<Option<ValidatedDevelopmentCatalog>> {
    let token = match credentials::invitation_token() {
        Ok(Some(token)) => token,
        Ok(None) => {
            let _ = crate::invitation_status::write(
                crate::invitation_status::InvitationStatus::Disconnected,
            );
            crate::access::forget_development_receipts()?;
            return Ok(None);
        }
        Err(error) => {
            let _ = crate::invitation_status::write(
                crate::invitation_status::InvitationStatus::Unknown,
            );
            return Err(error);
        }
    };
    let _ = crate::invitation_status::write(crate::invitation_status::InvitationStatus::Connected);
    let client = catalog_client()?;
    match fetch_catalog(&client, &token).await {
        Ok(catalog) => Ok(Some(catalog)),
        Err(error) if invitation_was_rejected(&error) => {
            crate::access::forget_development_receipts()?;
            if let Err(store_error) = credentials::forget_invitation_token() {
                let _ = crate::invitation_status::write(
                    crate::invitation_status::InvitationStatus::Unknown,
                );
                return Err(store_error);
            }
            let _ = crate::invitation_status::write(
                crate::invitation_status::InvitationStatus::Disconnected,
            );
            Err(anyhow!("The development invitation was revoked or expired. Its local development receipts were cleared; connect a valid invitation to restore access."))
        }
        Err(error) => Err(error),
    }
}

pub fn invitation_was_rejected(error: &anyhow::Error) -> bool {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .and_then(reqwest::Error::status)
        .is_some_and(|status| {
            status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN
        })
}

async fn fetch_catalog(client: &Client, token: &str) -> Result<ValidatedDevelopmentCatalog> {
    let response = client
        .get(format!("{DEV_API_BASE}/dev/catalog"))
        .header(
            reqwest::header::USER_AGENT,
            concat!("MoazElgabryPlugins/", env!("CARGO_PKG_VERSION")),
        )
        .timeout(std::time::Duration::from_secs(10))
        .bearer_auth(token)
        .send()
        .await
        .context("Failed to contact the development catalog")?
        .error_for_status()
        .context("The development invitation was rejected or the catalog is unavailable")?;
    let catalog = response
        .json::<DevelopmentCatalogResponse>()
        .await
        .context("The development catalog response was invalid")?;
    validate_catalog(catalog)
}

fn validate_catalog(catalog: DevelopmentCatalogResponse) -> Result<ValidatedDevelopmentCatalog> {
    if catalog.schema_version != 1 {
        bail!(
            "Unsupported development catalog schema version {}.",
            catalog.schema_version
        );
    }

    let private_plugin_icons =
        validate_private_plugin_icons(catalog.plugin_icons, catalog.plugin_grants.as_deref());
    let mut validated = ValidatedDevelopmentCatalog {
        email: catalog.email,
        plugin_grants: catalog.plugin_grants,
        private_plugin_icons,
        ..Default::default()
    };
    for raw in catalog.releases {
        if let Some(grants) = validated.plugin_grants.as_ref() {
            if !grants.iter().any(|grant| grant == &raw.plugin.slug) {
                continue;
            }
        }
        match validate_release(raw) {
            Ok(release) => validated.releases.push(release),
            Err(warning) => validated.warnings.push(warning.to_string()),
        }
    }
    Ok(validated)
}

fn validate_private_plugin_icons(
    icons: HashMap<String, String>,
    grants: Option<&[String]>,
) -> HashMap<String, String> {
    const MAX_ICON_BYTES: usize = 4 * 1024 * 1024;
    const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

    let Some(grants) = grants else {
        return HashMap::new();
    };
    icons
        .into_iter()
        .filter_map(|(plugin_slug, encoded)| {
            if !grants.iter().any(|grant| grant == &plugin_slug) {
                return None;
            }
            let bytes = BASE64_STANDARD.decode(encoded).ok()?;
            if bytes.len() < PNG_SIGNATURE.len()
                || bytes.len() > MAX_ICON_BYTES
                || !bytes.starts_with(PNG_SIGNATURE)
            {
                return None;
            }
            Some((
                plugin_slug,
                format!("data:image/png;base64,{}", BASE64_STANDARD.encode(bytes)),
            ))
        })
        .collect()
}

fn validate_release(raw: DevelopmentRelease) -> Result<ValidatedDevelopmentRelease> {
    if !valid_product_slug(&raw.plugin.slug) {
        bail!(
            "Ignored an invalid development grant for plugin '{}'.",
            raw.plugin.slug
        );
    }
    if raw.state != "published" && !(raw.state == "retired" && raw.keep_for_rollback) {
        bail!("Ignored a development release that is not available for installation.");
    }
    let version = semver::Version::parse(raw.version.trim_start_matches('v'))
        .context("Ignored a development release with an invalid semantic version")?;
    if !version_matches_channel(&version, &raw.channel) {
        bail!("Ignored a development release whose version did not match its channel.");
    }
    if raw.plugin.name.trim().is_empty() {
        bail!("Ignored a development grant with a missing display name.");
    }

    let bundle_metadata = development_bundle_metadata(&raw.plugin);
    validate_bundle_metadata(&bundle_metadata)?;
    if bundle_metadata
        .first()
        .map(|bundle| bundle.bundle_identifier.as_str())
        != Some(raw.plugin.bundle_identifier.as_str())
    {
        bail!(
            "Ignored a development release whose primary bundle metadata did not match the plugin."
        );
    }

    let mut targets = HashSet::new();
    let mut packages = Vec::new();
    for artifact in raw.artifacts {
        let target = (artifact.platform.as_str(), artifact.architecture.as_str());
        let (package_type, install_path, required_suffix) = match target {
            ("windows", "x86_64") => ("zip", r"C:\Program Files\Common Files\OFX\Plugins", ".zip"),
            ("macos", "universal") => ("zip", "/Library/OFX/Plugins", ".zip"),
            ("linux", "x86_64") => ("tar.gz", "/usr/OFX/Plugins", ".tar.gz"),
            _ => bail!("Ignored a development release containing an unsupported artifact target."),
        };
        if !artifact
            .filename
            .to_ascii_lowercase()
            .ends_with(required_suffix)
        {
            bail!("Ignored a development release containing an unexpected package type.");
        }
        if artifact.sha256.len() != 64
            || !artifact.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            bail!("Ignored a development release containing an invalid artifact checksum.");
        }
        if !targets.insert(format!("{}/{}", artifact.platform, artifact.architecture)) {
            bail!("Ignored a development release containing duplicate artifact targets.");
        }
        let primary = bundle_metadata
            .first()
            .ok_or_else(|| anyhow!("Ignored a development release with no bundle metadata."))?;
        packages.push(PlatformPackage {
            platform: artifact.platform,
            arch: artifact.architecture,
            download_url: String::new(),
            sha256: artifact.sha256.to_ascii_lowercase(),
            package_type: package_type.to_string(),
            bundle_name: primary.bundle_name.clone(),
            bundle_identifier: primary.bundle_identifier.clone(),
            additional_bundles: bundle_metadata.iter().skip(1).cloned().collect(),
            install_path: install_path.to_string(),
            min_manager_version: "0.1.25".to_string(),
            host_processes: HOST_PROCESSES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            protected_artifact_id: Some(artifact.id),
        });
    }

    if packages.is_empty() {
        bail!("Ignored a development release with no supported platform artifacts.");
    }

    Ok(ValidatedDevelopmentRelease {
        plugin_slug: raw.plugin.slug,
        plugin_name: raw.plugin.name,
        access_mode: raw.plugin.access_mode,
        license_url: raw.plugin.license_url,
        channel: raw.channel.clone(),
        state: raw.state,
        keep_for_rollback: raw.keep_for_rollback,
        release: PluginRelease {
            version: raw.version,
            channel: Some(raw.channel.clone()),
            release_date: raw.published_at.unwrap_or_default(),
            release_notes_url: String::new(),
            release_highlights: first_nonempty(raw.highlights, raw.notes),
            diagnostics: raw.diagnostics,
            platforms: packages,
        },
    })
}

fn version_matches_channel(version: &semver::Version, channel: &str) -> bool {
    match channel {
        "stable" => version.pre.is_empty(),
        "beta" => numbered_prerelease(version.pre.as_str(), "beta."),
        "dev" => version.build.is_empty() && numbered_prerelease(version.pre.as_str(), "dev."),
        "private" => version.pre.is_empty() && version.build.is_empty(),
        _ => false,
    }
}

fn valid_product_slug(slug: &str) -> bool {
    let slug = slug.trim();
    !slug.is_empty()
        && slug.len() <= 100
        && slug.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || (index > 0 && byte == b'-')
        })
}

fn development_bundle_metadata(plugin: &DevelopmentPlugin) -> Vec<AdditionalBundle> {
    if !plugin.bundle_metadata.is_empty() {
        return plugin
            .bundle_metadata
            .iter()
            .map(|bundle| AdditionalBundle {
                bundle_name: bundle.bundle_name.clone(),
                bundle_identifier: bundle.bundle_identifier.clone(),
            })
            .collect();
    }
    if plugin.slug == "hyogen" && plugin.bundle_identifier == HYOGEN_BUNDLE_IDENTIFIER {
        return vec![
            AdditionalBundle {
                bundle_name: HYOGEN_BUNDLE_NAME.to_string(),
                bundle_identifier: HYOGEN_BUNDLE_IDENTIFIER.to_string(),
            },
            AdditionalBundle {
                bundle_name: HYOGEN_MODULES_BUNDLE_NAME.to_string(),
                bundle_identifier: HYOGEN_MODULES_BUNDLE_IDENTIFIER.to_string(),
            },
        ];
    }
    vec![AdditionalBundle {
        bundle_name: format!("{}.ofx.bundle", plugin.name.trim()),
        bundle_identifier: plugin.bundle_identifier.clone(),
    }]
}

fn validate_bundle_metadata(metadata: &[AdditionalBundle]) -> Result<()> {
    if metadata.is_empty() {
        bail!("Ignored a development release with no bundle metadata.");
    }
    let mut names = HashSet::new();
    let mut identifiers = HashSet::new();
    for bundle in metadata {
        if bundle.bundle_name.trim().is_empty()
            || !bundle.bundle_name.ends_with(".ofx.bundle")
            || bundle.bundle_name.contains('/')
            || bundle.bundle_name.contains('\\')
            || bundle.bundle_identifier.trim().is_empty()
            || !names.insert(bundle.bundle_name.clone())
            || !identifiers.insert(bundle.bundle_identifier.clone())
        {
            bail!("Ignored a development release with invalid bundle metadata.");
        }
    }
    Ok(())
}

fn numbered_prerelease(value: &str, prefix: &str) -> bool {
    let Some(number) = value.strip_prefix(prefix) else {
        return false;
    };
    !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && (number == "0" || !number.starts_with('0'))
}

fn first_nonempty(highlights: String, notes: String) -> Option<String> {
    if !highlights.trim().is_empty() {
        Some(highlights)
    } else if !notes.trim().is_empty() {
        Some(notes)
    } else {
        None
    }
}

pub async fn download_protected_artifact(
    artifact_id: u64,
    progress: &OperationProgressReporter,
) -> Result<Vec<u8>> {
    let token = credentials::invitation_token()?.ok_or_else(|| {
        anyhow!("Connect a development invitation before downloading this build.")
    })?;
    let client = production_client()?;
    let request_id = uuid::Uuid::new_v4().to_string();
    progress.update(Some(10), "Requesting protected package", None);
    let response = client
        .post(format!("{DEV_API_BASE}/download-tickets"))
        .bearer_auth(&token)
        .header("X-Moaz-Request-ID", &request_id)
        .json(&DownloadTicketRequest { artifact_id })
        .send()
        .await
        .context("Failed to request a protected download ticket")?;
    let response =
        require_development_success(response, DevelopmentRequestStage::Ticket, &request_id).await?;
    let ticket = response
        .json::<DownloadTicketResponse>()
        .await
        .context("The protected download ticket response was invalid")?;

    let download_url = ticket_download_url(&ticket.download_path, artifact_id, &ticket.ticket)?;
    let mut request = build_ticket_download_request(&client, download_url)?;
    request.headers_mut().insert(
        reqwest::header::HeaderName::from_static("x-moaz-request-id"),
        reqwest::header::HeaderValue::from_bytes(request_id.as_bytes())
            .context("Failed to prepare the protected artifact request reference")?,
    );
    let response = client
        .execute(request)
        .await
        .context("Failed to download the protected development artifact")?;
    let response =
        require_development_success(response, DevelopmentRequestStage::Artifact, &request_id)
            .await?;
    progress
        .download_response(response, 12, 70, "Downloading plugin package")
        .await
        .context("Failed to read the protected development artifact")
}

#[derive(Clone, Copy)]
enum DevelopmentRequestStage {
    Ticket,
    Artifact,
}

async fn require_development_success(
    response: Response,
    stage: DevelopmentRequestStage,
    request_id: &str,
) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }

    // Parse only the structured WordPress error code. Never echo a response
    // body, message, URL, or request credential into the UI error chain.
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let response_body = limited_error_body(response, 16 * 1024).await;
    let server_code = serde_json::from_slice::<serde_json::Value>(&response_body)
        .ok()
        .and_then(|body| body.get("code")?.as_str().map(str::to_owned));
    let (code, safe_server_code) = match (stage, server_code.as_deref()) {
        (_, Some("moaz_er_invitation_key_required")) => {
            ("PM-DEV-KEY-MISSING", "moaz_er_invitation_key_required")
        }
        (_, Some("moaz_er_invitation_rejected")) => {
            ("PM-DEV-KEY-REJECTED", "moaz_er_invitation_rejected")
        }
        (DevelopmentRequestStage::Ticket, Some("moaz_er_artifact_access_denied")) => {
            ("PM-DEV-ARTIFACT-DENIED", "moaz_er_artifact_access_denied")
        }
        (DevelopmentRequestStage::Artifact, Some("moaz_er_download_ticket_rejected")) => {
            ("PM-DEV-DOWNLOAD-DENIED", "moaz_er_download_ticket_rejected")
        }
        (DevelopmentRequestStage::Artifact, Some("moaz_er_protected_download_failed")) => (
            "PM-DEV-DOWNLOAD-SERVER-ERROR",
            "moaz_er_protected_download_failed",
        ),
        (DevelopmentRequestStage::Ticket, Some("moaz_er_ticket_issue_failed")) => {
            ("PM-DEV-TICKET-SERVER-ERROR", "moaz_er_ticket_issue_failed")
        }
        (
            DevelopmentRequestStage::Ticket,
            Some("rest_forbidden" | "rest_cannot_access" | "rest_cookie_invalid_nonce"),
        ) => ("PM-DEV-TICKET-REST-DENIED", "rest_access_denied"),
        (
            DevelopmentRequestStage::Artifact,
            Some("rest_forbidden" | "rest_cannot_access" | "rest_cookie_invalid_nonce"),
        ) => ("PM-DEV-DOWNLOAD-REST-DENIED", "rest_access_denied"),
        (DevelopmentRequestStage::Ticket, _)
            if status == StatusCode::FORBIDDEN && !content_type.contains("json") =>
        {
            ("PM-DEV-TICKET-NON-JSON-403", "non_json_forbidden")
        }
        (DevelopmentRequestStage::Artifact, _)
            if status == StatusCode::FORBIDDEN && !content_type.contains("json") =>
        {
            ("PM-DEV-DOWNLOAD-NON-JSON-403", "non_json_forbidden")
        }
        (DevelopmentRequestStage::Ticket, _) if status == StatusCode::FORBIDDEN => {
            ("PM-DEV-TICKET-UNCLASSIFIED-403", "unclassified_forbidden")
        }
        (DevelopmentRequestStage::Artifact, _) if status == StatusCode::FORBIDDEN => {
            ("PM-DEV-DOWNLOAD-UNCLASSIFIED-403", "unclassified_forbidden")
        }
        (DevelopmentRequestStage::Ticket, _) => {
            ("PM-DEV-TICKET-HTTP-ERROR", "unclassified_http_error")
        }
        (DevelopmentRequestStage::Artifact, _) => {
            ("PM-DEV-DOWNLOAD-HTTP-ERROR", "unclassified_http_error")
        }
    };
    let safe_server_code = if matches!(
        safe_server_code,
        "unclassified_forbidden" | "unclassified_http_error"
    ) {
        server_code
            .as_deref()
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 80
                    && value.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                    })
            })
            .unwrap_or(safe_server_code)
    } else {
        safe_server_code
    };
    bail!(
        "{code} HTTP-{} SERVER-CODE-{safe_server_code} REQUEST-ID-{request_id}",
        status.as_u16()
    )
}

async fn limited_error_body(mut response: Response, limit: usize) -> Vec<u8> {
    let mut body = Vec::with_capacity(limit.min(4096));
    while body.len() < limit {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = limit - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) | Err(_) => break,
        }
    }
    body
}

fn production_client() -> Result<Client> {
    if !DEV_API_ORIGIN.starts_with("https://") {
        bail!("The production development service must use HTTPS.");
    }
    Client::builder()
        .user_agent(concat!("MoazElgabryPlugins/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("Failed to create the development service client")
}

fn catalog_client() -> Result<Client> {
    if !DEV_API_ORIGIN.starts_with("https://") {
        bail!("The production development service must use HTTPS.");
    }
    crate::shared_http::service_client()
        .map_err(anyhow::Error::msg)
        .context("Failed to create the development catalog client")
}

fn ticket_download_url(download_path: &str, artifact_id: u64, ticket: &str) -> Result<Url> {
    const DOWNLOAD_PREFIX: &str = "/wp-json/moaz-releases/v1/downloads/";
    let artifact_segment = download_path.strip_prefix(DOWNLOAD_PREFIX).ok_or_else(|| {
        anyhow!("The protected download path was not a same-origin relative path.")
    })?;
    if artifact_segment.is_empty()
        || !artifact_segment.bytes().all(|byte| byte.is_ascii_digit())
        || artifact_segment.parse::<u64>().ok() != Some(artifact_id)
    {
        bail!("The protected download path was not a same-origin relative path.");
    }
    let origin = Url::parse(DEV_API_ORIGIN)?;
    let mut url = origin
        .join(download_path)
        .context("The protected download path was invalid")?;
    if url.scheme() != "https"
        || url.host_str() != origin.host_str()
        || url.port_or_known_default() != origin.port_or_known_default()
    {
        bail!("The protected download path changed origin.");
    }
    url.query_pairs_mut().append_pair("ticket", ticket);
    Ok(url)
}

fn build_ticket_download_request(client: &Client, url: Url) -> Result<Request> {
    let request = client
        .get(url)
        .build()
        .context("Failed to prepare the protected artifact request")?;
    if request.headers().contains_key(AUTHORIZATION) {
        bail!("Protected artifact downloads must not contain bearer credentials.");
    }
    Ok(request)
}

pub fn releases_by_plugin(
    catalog: ValidatedDevelopmentCatalog,
) -> HashMap<String, Vec<ValidatedDevelopmentRelease>> {
    let mut result: HashMap<String, Vec<ValidatedDevelopmentRelease>> = HashMap::new();
    for release in catalog.releases {
        result
            .entry(release.plugin_slug.clone())
            .or_default()
            .push(release);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_catalog_json() -> String {
        format!(
            r#"{{
              "schema_version": 1,
              "plugin_grants": ["hyogen"],
              "releases": [{{
                "plugin": {{"slug":"hyogen","name":"Hyogen","bundle_identifier":"com.moazelgabry.hyogen.dev"}},
                "version":"2.0.0-dev.7","channel":"dev","state":"published",
                "highlights":"New controls","notes":"","keep_for_rollback":true,
                "published_at":"2026-08-16 12:00:00",
                "artifacts":[
                  {{"id":1,"platform":"windows","architecture":"x86_64","filename":"Hyogen-windows.zip","sha256":"{hash}"}},
                  {{"id":2,"platform":"macos","architecture":"universal","filename":"Hyogen-macos.zip","sha256":"{hash}"}},
                  {{"id":3,"platform":"linux","architecture":"x86_64","filename":"Hyogen-linux.tar.gz","sha256":"{hash}"}}
                ]
              }}]
            }}"#,
            hash = "a".repeat(64)
        )
    }

    #[test]
    fn invitation_catalog_accepts_a_valid_hyogen_grant_and_targets() {
        let raw: DevelopmentCatalogResponse = serde_json::from_str(&valid_catalog_json()).unwrap();
        let catalog = validate_catalog(raw).unwrap();
        assert_eq!(catalog.releases.len(), 1);
        assert!(catalog.warnings.is_empty());
        assert_eq!(catalog.releases[0].release.platforms.len(), 3);
        assert!(catalog.releases[0]
            .release
            .platforms
            .iter()
            .all(|package| package.protected_artifact_id.is_some()));
        assert!(catalog.releases[0]
            .release
            .platforms
            .iter()
            .all(|package| package.additional_bundles.len() == 1
                && package.additional_bundles[0].bundle_name == HYOGEN_MODULES_BUNDLE_NAME
                && package.additional_bundles[0].bundle_identifier
                    == HYOGEN_MODULES_BUNDLE_IDENTIFIER));
    }

    #[test]
    fn ungranted_products_are_ignored() {
        let json = valid_catalog_json()
            .replace("\"hyogen\"", "\"unknown-plugin\"")
            .replace(
                "\"plugin_grants\": [\"unknown-plugin\"]",
                "\"plugin_grants\": [\"hyogen\"]",
            )
            .replace("mer_", "should-never-appear_");
        let raw: DevelopmentCatalogResponse = serde_json::from_str(&json).unwrap();
        let catalog = validate_catalog(raw).unwrap();
        assert!(catalog.releases.is_empty());
        assert!(catalog.warnings.is_empty());
    }

    #[test]
    fn retired_release_requires_the_rollback_marker() {
        let json = valid_catalog_json()
            .replace("\"state\":\"published\"", "\"state\":\"retired\"")
            .replace("\"keep_for_rollback\":true", "\"keep_for_rollback\":false");
        let raw: DevelopmentCatalogResponse = serde_json::from_str(&json).unwrap();
        let catalog = validate_catalog(raw).unwrap();
        assert!(catalog.releases.is_empty());
    }

    #[test]
    fn private_stable_and_beta_channels_require_matching_semver() {
        let stable_json = valid_catalog_json()
            .replace("2.0.0-dev.7", "2.0.0")
            .replace("\"channel\":\"dev\"", "\"channel\":\"stable\"");
        let stable: DevelopmentCatalogResponse = serde_json::from_str(&stable_json).unwrap();
        assert_eq!(
            validate_catalog(stable).unwrap().releases[0].channel,
            "stable"
        );

        let beta_json = valid_catalog_json()
            .replace("2.0.0-dev.7", "2.0.0-beta.3")
            .replace("\"channel\":\"dev\"", "\"channel\":\"beta\"");
        let beta: DevelopmentCatalogResponse = serde_json::from_str(&beta_json).unwrap();
        assert_eq!(validate_catalog(beta).unwrap().releases[0].channel, "beta");

        let mismatch_json =
            valid_catalog_json().replace("\"channel\":\"dev\"", "\"channel\":\"stable\"");
        let mismatch: DevelopmentCatalogResponse = serde_json::from_str(&mismatch_json).unwrap();
        assert!(validate_catalog(mismatch).unwrap().releases.is_empty());
    }

    #[test]
    fn private_channel_accepts_numeric_versions_for_any_granted_project() {
        let json = valid_catalog_json()
            .replace("\"hyogen\"", "\"bgrade\"")
            .replace("\"Hyogen\"", "\"B-Grade\"")
            .replace("com.moazelgabry.hyogen.dev", "com.moazelgabry.bgrade")
            .replace("2.0.0-dev.7", "0.1.0")
            .replace("\"channel\":\"dev\"", "\"channel\":\"private\"");
        let raw: DevelopmentCatalogResponse = serde_json::from_str(&json).unwrap();
        let catalog = validate_catalog(raw).unwrap();
        assert_eq!(catalog.releases.len(), 1);
        assert_eq!(catalog.releases[0].plugin_slug, "bgrade");
        assert_eq!(catalog.releases[0].channel, "private");
        assert_eq!(
            catalog.releases[0].release.channel.as_deref(),
            Some("private")
        );

        let invalid = json.replace("0.1.0", "0.1.0-private.1");
        let raw: DevelopmentCatalogResponse = serde_json::from_str(&invalid).unwrap();
        assert!(validate_catalog(raw).unwrap().releases.is_empty());
    }

    #[test]
    fn ticket_download_is_same_origin_https_and_has_no_bearer_header() {
        let client = Client::new();
        let url = ticket_download_url(
            "/wp-json/moaz-releases/v1/downloads/12",
            12,
            "short-lived-ticket",
        )
        .unwrap();
        let request = build_ticket_download_request(&client, url).unwrap();
        assert_eq!(request.url().scheme(), "https");
        assert_eq!(request.url().host_str(), Some("moazelgabry.com"));
        assert!(!request.headers().contains_key(AUTHORIZATION));
        assert!(request.url().query().unwrap().contains("ticket="));
    }

    #[test]
    fn ticket_download_rejects_absolute_or_cross_origin_paths() {
        assert!(ticket_download_url("https://evil.example/file", 12, "ticket").is_err());
        assert!(ticket_download_url("//evil.example/file", 12, "ticket").is_err());
        assert!(
            ticket_download_url("/wp-json/moaz-releases/v1/downloads/../12", 12, "ticket").is_err()
        );
        assert!(
            ticket_download_url("/wp-json/moaz-releases/v1/downloads/12/extra", 12, "ticket")
                .is_err()
        );
        assert!(
            ticket_download_url("/wp-json/moaz-releases/v1/downloads/13", 12, "ticket").is_err()
        );
    }
}
