use anyhow::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardState {
    pub manager: ManagerSummary,
    pub catalog_source: String,
    pub development_warning: Option<String>,
    pub plugins: Vec<PluginStatus>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevelopmentAccessStatus {
    pub product_slug: String,
    pub status: String,
    pub device_id: String,
    pub seats: Option<SeatCounts>,
    pub expires_at: Option<i64>,
    pub development_bundle: Option<String>,
    pub development_bundles: Vec<String>,
    pub grants: Vec<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevelopmentAccessBatchResult {
    pub results: Vec<DevelopmentAccessBatchItem>,
    pub network_wall_ms: u64,
    pub total_ms: u64,
    pub used_legacy_fallback: bool,
    pub server_timings_ms: Option<DevelopmentAccessServerTimings>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevelopmentAccessServerTimings {
    pub authentication: u64,
    pub products: u64,
    #[serde(default, rename(deserialize = "seat_counts", serialize = "seatCounts"))]
    pub seat_counts: Option<u64>,
    pub total: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevelopmentAccessBatchRequestItem {
    pub product_slug: String,
    pub activate: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevelopmentAccessBatchItem {
    pub product_slug: String,
    pub ok: bool,
    pub access: Option<DevelopmentAccessStatus>,
    pub error: Option<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessState {
    pub device_id: String,
    pub products: Vec<AccessProductStatus>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshAccessResult {
    pub state: AccessState,
    pub failures: Vec<RefreshAccessFailure>,
    pub durations: RefreshAccessDurations,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshAccessDurations {
    pub preparation_ms: u64,
    pub network_wall_ms: u64,
    pub persist_ms: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshAccessFailure {
    pub license_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessProductStatus {
    pub product_slug: String,
    pub status: String,
    pub expires_at: Option<i64>,
    pub licenses: Vec<LicenseSourceStatus>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseSourceStatus {
    pub license_id: String,
    pub email: Option<String>,
    pub status: String,
    pub expires_at: Option<i64>,
    pub key_available: bool,
    pub seats: Option<SeatCounts>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatCounts {
    pub used: u32,
    pub allowed: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessProductResult {
    pub product_slug: String,
    pub status: String,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessOperationResult {
    pub license_id: String,
    pub products: Vec<AccessProductResult>,
    pub state: AccessState,
}

/// Catalog access is explicit. Missing or unknown values remain unknown so a
/// future product cannot accidentally inherit paid controls.
pub fn normalize_access_mode(access_mode: Option<&str>) -> String {
    match access_mode
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("free") => "free".to_string(),
        Some("licensed") | Some("watermarked_license") => "licensed".to_string(),
        _ => "unknown".to_string(),
    }
}

/// Use catalog metadata when available and conservative product defaults for
/// existing feeds that predate the explicit access-mode field.
pub fn catalog_access_mode(product_slug: &str, access_mode: Option<&str>) -> String {
    let configured = normalize_access_mode(access_mode);
    if configured != "unknown" {
        return configured;
    }

    match product_slug {
        "chromaspace" | "lensdiff" | "me-opendrt" => "free".to_string(),
        "hyogen" => "licensed".to_string(),
        _ => "unknown".to_string(),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagerSummary {
    pub app_version: String,
    pub platform: String,
    pub arch: String,
    pub updater_configured: bool,
    pub catalog_url: String,
    pub beta_releases_enabled: bool,
    pub development_builds_enabled: bool,
    pub development_invitation_connected: bool,
    pub development_invitation_has_access: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStatus {
    pub plugin_id: String,
    pub display_name: String,
    pub icon_url: Option<String>,
    pub latest_version: String,
    pub beta_release: bool,
    pub release_channel: String,
    pub installed_version: Option<String>,
    pub install_path: String,
    pub bundle_name: String,
    pub installed: bool,
    pub managed_install: bool,
    pub needs_update: bool,
    pub channel_switch_available: bool,
    #[serde(default)]
    pub access_mode: String,
    pub license_url: Option<String>,
    pub channel_switch_mode: Option<String>,
    pub catalog_behind_installed: bool,
    pub status: String,
    pub release_notes_url: String,
    pub release_highlights: Option<String>,
    pub diagnostics: Option<PluginDiagnostics>,
    pub available_versions: Vec<VersionOption>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOperationResult {
    pub plugin_id: String,
    pub action: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDiagnostics {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub log_source_path: BTreeMap<String, DiagnosticsLogSource>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiagnosticsLogSource {
    Single(String),
    Multiple(Vec<String>),
}

impl DiagnosticsLogSource {
    pub fn as_slice(&self) -> &[String] {
        match self {
            Self::Single(value) => std::slice::from_ref(value),
            Self::Multiple(values) => values.as_slice(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCatalogIndex {
    pub plugins: Vec<CatalogEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub plugin_id: String,
    pub display_name: String,
    pub manifest_url: String,
    #[serde(default)]
    pub stable_manifest_url: Option<String>,
    #[serde(default)]
    pub beta_manifest_url: Option<String>,
    pub icon_url: Option<String>,
    #[serde(default)]
    pub access_mode: Option<String>,
    #[serde(default)]
    pub license_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub plugin_id: String,
    pub display_name: String,
    pub icon_url: Option<String>,
    pub version: String,
    #[serde(default)]
    pub channel: Option<String>,
    pub release_date: String,
    pub release_notes_url: String,
    pub release_highlights: Option<String>,
    #[serde(default)]
    pub access_mode: Option<String>,
    #[serde(default)]
    pub license_url: Option<String>,
    #[serde(default)]
    pub diagnostics: Option<PluginDiagnostics>,
    pub platforms: Vec<PlatformPackage>,
    #[serde(default)]
    pub available_versions: Vec<PluginRelease>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRelease {
    pub version: String,
    #[serde(default)]
    pub channel: Option<String>,
    pub release_date: String,
    pub release_notes_url: String,
    pub release_highlights: Option<String>,
    #[serde(default)]
    pub diagnostics: Option<PluginDiagnostics>,
    pub platforms: Vec<PlatformPackage>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionOption {
    pub version: String,
    pub label: String,
    pub release_date: String,
    pub release_notes_url: String,
    pub release_highlights: Option<String>,
    pub is_current_latest: bool,
    pub is_installed: bool,
    pub action_label: String,
    pub channel: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformPackage {
    pub platform: String,
    pub arch: String,
    pub download_url: String,
    pub sha256: String,
    pub package_type: String,
    pub bundle_name: String,
    pub bundle_identifier: String,
    #[serde(default)]
    pub additional_bundles: Vec<AdditionalBundle>,
    pub install_path: String,
    pub min_manager_version: String,
    pub host_processes: Vec<String>,
    #[serde(default)]
    pub protected_artifact_id: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdditionalBundle {
    pub bundle_name: String,
    pub bundle_identifier: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedInstallState {
    pub installs: BTreeMap<String, InstallRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecord {
    pub plugin_id: String,
    pub bundle_path: String,
    pub installed_version: String,
    pub bundle_identifier: String,
    pub installed_at: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedPlugin {
    pub manifest: PluginManifest,
    pub version: String,
    pub package: PlatformPackage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleInstallStamp {
    pub plugin_id: String,
    pub installed_version: String,
    pub bundle_identifier: String,
    pub installed_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiError {
    pub code: String,
    pub summary: String,
    pub details: String,
}

impl UiError {
    pub fn from_error(operation: &str, error: &Error) -> Self {
        let raw_details = error
            .chain()
            .map(|item| item.to_string())
            .collect::<Vec<_>>()
            .join("\nCaused by: ");
        let message = error.to_string();
        let (code, summary) = classify_error(operation, &message, &raw_details);
        let details = safe_diagnostic_details(code, &summary, &raw_details);

        Self {
            code: code.to_string(),
            summary: summary.to_string(),
            details,
        }
    }

    pub fn to_json_string(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            format!(
                r#"{{"code":"unknown","summary":"{}","details":"{}"}}"#,
                escape_json_string(&self.summary),
                escape_json_string(&self.details)
            )
        })
    }
}

fn safe_diagnostic_details(code: &str, summary: &str, raw_details: &str) -> String {
    if matches!(
        code,
        "host_running" | "resolve_running" | "insufficient_disk_space"
    ) {
        return String::new();
    }

    if contains_sensitive_diagnostic_data(raw_details) {
        let reference = format!("PM-{}", code.replace('_', "-").to_ascii_uppercase());
        return format!(
            "Some technical details are hidden. If you need help, share reference {reference} with support."
        );
    }

    let details = raw_details.trim();
    if details.is_empty() || details == summary {
        String::new()
    } else {
        details.to_string()
    }
}

fn contains_sensitive_diagnostic_data(details: &str) -> bool {
    let lower = details.to_ascii_lowercase();
    let bytes = details.as_bytes();
    let has_windows_path = bytes.windows(3).any(|window| {
        window[0].is_ascii_alphabetic() && window[1] == b':' && matches!(window[2], b'\\' | b'/')
    });

    has_windows_path
        || lower.contains("://")
        || lower.contains('@')
        || lower.contains("authorization:")
        || lower.contains("bearer ")
        || lower.contains("invitation key")
        || lower.contains("license key")
        || lower.contains("password=")
        || lower.contains("token=")
        || lower.contains("/users/")
        || lower.contains("/home/")
}

fn classify_error<'a>(
    operation: &'a str,
    message: &'a str,
    details: &'a str,
) -> (&'a str, &'a str) {
    if details.contains("PM-DEV-KEY-MISSING") {
        return (
            "development_key_missing",
            "No invitation key was sent with this request. Reconnect the invitation in Plugin Manager.",
        );
    }

    if details.contains("PM-DEV-KEY-REJECTED") {
        return (
            "development_key_rejected",
            "The saved invitation key was rejected. Reconnect using the current key.",
        );
    }

    if details.contains("PM-DEV-ARTIFACT-DENIED") {
        return (
            "development_artifact_denied",
            "The invitation was accepted, but access to this artifact was denied. Check the invitation’s project access and the release’s availability.",
        );
    }

    if details.contains("PM-DEV-DOWNLOAD-DENIED") {
        return (
            "development_download_denied",
            "The protected artifact download was rejected after a ticket was issued. The ticket or artifact authorization may have expired or changed.",
        );
    }

    if details.contains("PM-DEV-TICKET-FORBIDDEN") {
        return (
            "development_ticket_forbidden",
            "The server denied the protected download-ticket request. The response did not identify a recognized invitation or artifact denial.",
        );
    }

    if details.contains("PM-DEV-TICKET-REST-DENIED")
        || details.contains("PM-DEV-TICKET-WP-REST-DENIED")
    {
        return (
            "development_ticket_rest_denied",
            "Access controls blocked the ticket request before invitation access could be checked. Share the troubleshooting code with support.",
        );
    }

    if details.contains("PM-DEV-TICKET-NON-JSON-403") {
        return (
            "development_ticket_upstream_forbidden",
            "The download service denied the ticket request with an unexpected response. Share the troubleshooting code with support.",
        );
    }

    if details.contains("PM-DEV-TICKET-UNCLASSIFIED-403") {
        return (
            "development_ticket_unclassified_forbidden",
            "The ticket request received an unrecognized forbidden response. The request reference may match server activity if the request reached the download service.",
        );
    }

    if details.contains("PM-DEV-TICKET-SERVER-ERROR") {
        return (
            "development_ticket_server_error",
            "The download service could not issue a protected download ticket. Share the troubleshooting code with support.",
        );
    }

    if details.contains("PM-DEV-DOWNLOAD-FORBIDDEN") {
        return (
            "development_download_forbidden",
            "The server denied the protected artifact download. The response did not identify a recognized ticket or artifact denial.",
        );
    }

    if details.contains("PM-DEV-DOWNLOAD-REST-DENIED")
        || details.contains("PM-DEV-DOWNLOAD-WP-REST-DENIED")
    {
        return (
            "development_download_rest_denied",
            "Access controls blocked the protected artifact request. Share the troubleshooting code with support.",
        );
    }

    if details.contains("PM-DEV-DOWNLOAD-SERVER-ERROR") {
        return (
            "development_download_server_error",
            "The download service could not deliver the protected artifact. Share the troubleshooting code with support.",
        );
    }

    if details.contains("PM-DEV-DOWNLOAD-NON-JSON-403") {
        return (
            "development_download_upstream_forbidden",
            "The download service denied the artifact request with an unexpected response. Share the troubleshooting code with support.",
        );
    }

    if details.contains("PM-DEV-TICKET-HTTP-ERROR") {
        return (
            "development_ticket_http_error",
            "The server could not issue a protected download ticket.",
        );
    }

    if details.contains("PM-DEV-DOWNLOAD-HTTP-ERROR") {
        return (
            "development_download_http_error",
            "The protected development artifact could not be downloaded from the server.",
        );
    }

    if details.contains("Checksum mismatch") {
        return (
            "checksum_mismatch",
            "The downloaded plugin package did not match the expected checksum.",
        );
    }

    if operation == "development_invitation" {
        return (
            "development_invitation_failed",
            "The development invitation could not be connected.",
        );
    }

    if matches!(operation, "license_access" | "hyogen_license")
        && details.contains("Receipt verification is not configured")
    {
        return (
            "license_verification_unconfigured",
            "License verification is not configured in this manager build, so activation was blocked.",
        );
    }

    if matches!(operation, "license_access" | "hyogen_license") && details.contains("receipt") {
        return (
            "license_receipt_invalid",
            "The license service returned a receipt this manager could not verify.",
        );
    }

    if details.contains("Close the running host applications before installing") {
        let lower = details.to_ascii_lowercase();
        let summary = if lower.contains("davinci resolve") || lower.contains(": resolve") {
            "Close DaVinci Resolve before installing or updating this plugin, then try again."
        } else {
            "Close the supported host application before installing or updating this plugin, then try again."
        };
        return ("host_running", summary);
    }

    let lower = details.to_ascii_lowercase();
    if lower.contains("error 112 (0x00000070)")
        || lower.contains("error 112")
        || lower.contains("not enough space on the disk")
        || lower.contains("insufficient disk space")
    {
        return (
            "insufficient_disk_space",
            "There isn’t enough free space to install this plugin. Free up space on the drive where OFX plugins are installed, then try again.",
        );
    }

    if details.contains("Close Resolve before starting a diagnostics session") {
        return (
            "resolve_running",
            "Close Resolve before starting the diagnostics session, then try again.",
        );
    }

    if details.contains("Diagnostics are not enabled") {
        return (
            "diagnostics_unavailable",
            "Diagnostics are not available for this plugin release.",
        );
    }

    if details.contains("Simulated install failure after backup") {
        return (
            "rollback_restored",
            "Installation failed after backup, and the previous plugin version was restored.",
        );
    }

    if details.contains("placeholder checksum") {
        return (
            "placeholder_checksum",
            "This plugin manifest still has a placeholder checksum, so the install was blocked.",
        );
    }

    if details.contains("Local package source was not found") {
        return (
            "package_missing",
            "The plugin package source could not be found on disk.",
        );
    }

    if details.contains("Failed to download")
        || details.contains("Unexpected response while downloading")
    {
        return (
            "download_failed",
            "The plugin package could not be downloaded.",
        );
    }

    if details.contains("Plugin version `") && details.contains("was not found in the manifest") {
        return (
            "version_missing",
            "The selected plugin version is no longer available in the manifest.",
        );
    }

    if details.contains("No supported package found for") {
        return (
            "platform_unsupported",
            "This plugin release does not include a package for your current platform.",
        );
    }

    if details.contains("pkexec executable was not found") {
        return (
            "linux_pkexec_missing",
            "Linux admin authorization is not available. Install or enable PolicyKit and pkexec, then try again.",
        );
    }

    if details.contains("Linux bundle did not contain")
        || details.contains("Archive did not contain an .ofx.bundle")
    {
        return (
            "linux_package_layout_invalid",
            "The Linux plugin package layout was not recognized.",
        );
    }

    if details.contains("cancelled or failed") {
        return (
            "install_failed",
            "The elevated installer did not complete successfully.",
        );
    }

    if details.contains("requires a managed install") {
        return (
            "uninstall_force_required",
            "This detected install was not manager-controlled. Use the explicit force uninstall option to remove it.",
        );
    }

    if details.contains("No installed bundle was found for this plugin") {
        return (
            "bundle_missing",
            "No installed plugin bundle was found to uninstall.",
        );
    }

    if details.contains("uninstall could not start with administrator privileges") {
        return (
            "uninstall_privilege_failed",
            "The uninstall could not start with administrator privileges.",
        );
    }

    if details.contains("Failed to start elevated PowerShell installer") {
        return (
            "install_start_failed",
            "The plugin installer could not be started.",
        );
    }

    if details.contains("Failed to start elevated PowerShell uninstaller") {
        return (
            "uninstall_start_failed",
            "The plugin uninstaller could not be started.",
        );
    }

    if details.contains("uninstall failed") || details.contains("Failed to start elevated") {
        return (
            "uninstall_failed",
            "The plugin uninstall could not be completed.",
        );
    }

    if operation == "dashboard" {
        return (
            "catalog_refresh_failed",
            "Couldn't refresh the plugin catalog right now.",
        );
    }

    if message.is_empty() {
        return ("unknown", "The operation failed for an unknown reason.");
    }

    (
        "operation_failed",
        "The plugin operation could not be completed.",
    )
}

fn escape_json_string(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_deserializes_single_and_multiple_log_sources() {
        let diagnostics: PluginDiagnostics = serde_json::from_str(
            r#"
            {
              "enabled": true,
              "logSourcePath": {
                "windows": "%LOCALAPPDATA%\\LensDiff\\Logs",
                "macos": [
                  "~/Library/Logs/ME_OpenDRT.log",
                  "~/Library/Logs/ME_OpenDRT_CubeViewer.log"
                ]
              },
              "environment": {
                "PLUGIN_LOG": "1"
              }
            }
            "#,
        )
        .unwrap();

        assert_eq!(
            diagnostics
                .log_source_path
                .get("windows")
                .unwrap()
                .as_slice(),
            &["%LOCALAPPDATA%\\LensDiff\\Logs".to_string()]
        );
        assert_eq!(
            diagnostics.log_source_path.get("macos").unwrap().as_slice(),
            &[
                "~/Library/Logs/ME_OpenDRT.log".to_string(),
                "~/Library/Logs/ME_OpenDRT_CubeViewer.log".to_string()
            ]
        );
    }

    #[test]
    fn product_access_mode_is_conservative() {
        assert_eq!(normalize_access_mode(Some("licensed")), "licensed");
        assert_eq!(normalize_access_mode(Some("free")), "free");
        assert_eq!(normalize_access_mode(Some("future-mode")), "unknown");
        assert_eq!(normalize_access_mode(None), "unknown");
    }
}
