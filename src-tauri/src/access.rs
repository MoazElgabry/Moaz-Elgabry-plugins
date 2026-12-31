//! Product access, signed receipts, and per-product device activation.
//!
//! Paid access is deliberately independent from development invitations. A
//! license key can return several product entitlements, and each entitlement
//! is persisted under the response's stable license id so overlapping keys
//! remain independently manageable.

use crate::credentials;
use crate::models::{
    AccessOperationResult, AccessProductResult, AccessProductStatus, AccessState,
    DevelopmentAccessStatus, LicenseSourceStatus, SeatCounts,
};
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use futures_util::stream::{self, StreamExt};
use std::future::Future;
use machine_uid::get as machine_uid;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const ACCESS_API_BASE: &str = "https://moazelgabry.com/wp-json/moaz-releases/v1";
pub const HYOGEN_DEV_BUNDLE_IDENTIFIER: &str = "com.moazelgabry.hyogen.dev";
const HYOGEN_PRODUCT_SLUG: &str = "hyogen";

pub const HYOGEN_ACCESS_PUBLIC_KEY_BASE64URL: &str =
    match option_env!("MOAZ_ER_ACCESS_PUBLIC_KEY_BASE64URL") {
        Some(key) => key,
        None => "",
    };

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptEnvelope {
    pub payload: String,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub struct ReceiptPayload {
    pub version: u32,
    pub product_slug: String,
    pub device_id: String,
    pub issued_at: i64,
    pub expires_at: i64,
    #[serde(default)]
    pub license_id: Option<serde_json::Value>,
    #[serde(default)]
    pub development_bundle: Option<String>,
    #[serde(default)]
    pub development_bundles: Option<Vec<String>>,
    #[serde(default)]
    pub grants: Vec<String>,
    #[serde(default)]
    pub activation_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
struct ProductResponse {
    product_slug: String,
    status: String,
    #[serde(default)]
    expires_at: Option<i64>,
    #[serde(default)]
    receipt: Option<ReceiptEnvelope>,
    #[serde(default)]
    seats_used: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_seat_limit")]
    seats_allowed: Option<Option<u32>>,
}

fn deserialize_seat_limit<'de, D>(deserializer: D) -> Result<Option<Option<u32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<u32>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
struct AccessResponse {
    license_id: FlexibleLicenseId,
    #[serde(default)]
    email: Option<String>,
    products: Vec<ProductResponse>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum FlexibleLicenseId {
    String(String),
    Number(u64),
}

impl FlexibleLicenseId {
    fn as_string(&self) -> String {
        match self {
            Self::String(value) => value.clone(),
            Self::Number(value) => value.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
struct AccessRequest<'a> {
    include_seat_counts: bool,
    key: &'a str,
    device_id: &'a str,
    product_slug: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt_version: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
struct ReactivateRequest<'a> {
    include_seat_counts: bool,
    key: &'a str,
    device_id: &'a str,
    product_slug: &'a str,
    receipt_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
struct DevelopmentBatchProduct<'a> {
    product_slug: &'a str,
    action: &'a str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
struct DevelopmentBatchRequest<'a> {
    key: &'a str,
    device_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
    receipt_version: u32,
    include_seat_counts: bool,
    products: Vec<DevelopmentBatchProduct<'a>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DevelopmentBatchResponse {
    results: Vec<DevelopmentBatchResponseItem>,
    #[serde(default)]
    timings_ms: Option<crate::models::DevelopmentAccessServerTimings>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DevelopmentBatchResponseItem {
    product_slug: String,
    ok: bool,
    #[serde(default)]
    response: Option<AccessResponse>,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    error: Option<String>,
    duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProductAccess {
    license_id: String,
    #[serde(default)]
    email: Option<String>,
    product_slug: String,
    status: String,
    expires_at: Option<i64>,
    receipt: Option<ReceiptEnvelope>,
    #[serde(default)]
    seats: Option<SeatCounts>,
}

#[derive(Debug, Clone)]
struct VerifiedStoredProduct {
    stored: StoredProductAccess,
    message: Option<String>,
}

pub fn status() -> Result<AccessState> {
    let device_id = device_id()?;
    let mut records = read_stored_records(&device_id)?;
    match read_legacy_hyogen_receipt(&device_id, false) {
        Ok(Some(legacy)) => records.push(VerifiedStoredProduct {
            stored: StoredProductAccess {
                seats: None,
                license_id: "legacy-hyogen".to_string(),
                email: None,
                product_slug: HYOGEN_PRODUCT_SLUG.to_string(),
                status: if legacy.expires_at > unix_now()? { "active".to_string() } else { "expired".to_string() },
                expires_at: Some(legacy.expires_at),
                receipt: Some(legacy.envelope),
            },
            message: None,
        }),
        Ok(None) => {}
        Err(error) => records.push(VerifiedStoredProduct {
            stored: StoredProductAccess {
                seats: None,
                license_id: "legacy-hyogen".to_string(),
                email: None,
                product_slug: HYOGEN_PRODUCT_SLUG.to_string(),
                status: "invalid".to_string(),
                expires_at: None,
                receipt: None,
            },
            message: Some(error.to_string()),
        }),
    }
    Ok(build_state(device_id, records))
}

/// Remove cached development-invitation receipts without touching paid
/// product-license receipts or their credentials.
pub fn forget_development_receipts() -> Result<()> {
    retain_development_receipts(&[])
}

/// Report whether a locally cached development receipt is currently trusted
/// and unexpired. Invitation connectivity is intentionally not required here:
/// a valid receipt remains usable during the offline grace period.
pub fn development_receipt_status(product_slug: &str) -> Result<String> {
    let product_slug = valid_product_slug(product_slug)?;
    let device_id = device_id()?;
    let path = legacy_receipt_path(product_slug, true)?;
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok("inactive".to_string());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("Failed to read {}", path.display()))
        }
    };
    let envelope = serde_json::from_str::<ReceiptEnvelope>(&raw)
        .context("The stored development receipt is invalid JSON")?;
    let payload = verified_payload(&envelope, &device_id, Some(product_slug), None, true, true)?;
    Ok(if payload.expires_at > unix_now()? {
        "active".to_string()
    } else {
        "expired".to_string()
    })
}

/// Return the last server-reported seat snapshot for a development invitation.
/// The count is presentation metadata only and never participates in receipt
/// verification or entitlement decisions.
pub fn development_seat_counts(product_slug: &str) -> Result<Option<SeatCounts>> {
    let path = development_seat_counts_path(product_slug)?;
    match fs::read(&path) {
        Ok(raw) => serde_json::from_slice(&raw)
            .with_context(|| format!("The cached seat count for {product_slug} is invalid.")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Failed to read {}", path.display())),
    }
}

/// Keep only receipts for products that the currently connected invitation
/// still grants. This is called after a successful online catalog refresh;
/// network failures do not reach this path, preserving offline access.
pub fn retain_development_receipts(allowed_products: &[String]) -> Result<()> {
    let directory = access_dir()?;
    if !directory.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(&directory)
        .with_context(|| format!("Failed to inspect {}", directory.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let filename = entry.file_name();
        let filename = filename.to_string_lossy();
        let (product_slug, is_receipt) =
            if let Some(product_slug) = filename.strip_suffix(".development.receipt.json") {
                (product_slug, true)
            } else if let Some(product_slug) = filename.strip_suffix(".development.seats.json") {
                (product_slug, false)
            } else {
                continue;
            };
        if valid_product_slug(product_slug).is_err()
            || allowed_products
                .iter()
                .any(|allowed| allowed == product_slug)
        {
            continue;
        }
        remove_receipt(&entry.path())
            .with_context(|| {
                if is_receipt {
                    format!("Failed to clear the {product_slug} development receipt")
                } else {
                    format!("Failed to clear the {product_slug} development seat snapshot")
                }
            })?;
    }
    Ok(())
}

pub async fn activate(key: &str, product_slug: &str) -> Result<AccessOperationResult> {
    let key = credentials::validate_license_key(key)?;
    let product_slug = valid_product_slug(product_slug)?;
    let response = request_access("/access/activate", key, product_slug, None).await?;
    let device_id = device_id()?;
    let records = persist_response(key, &response, &device_id)?;
    Ok(AccessOperationResult {
        license_id: response.license_id.as_string(),
        products: response
            .products
            .iter()
            .map(|product| AccessProductResult {
                product_slug: product.product_slug.clone(),
                status: product.status.clone(),
                expires_at: product.expires_at,
            })
            .collect(),
        state: build_state(device_id, records),
    })
}

pub async fn refresh(_product_slugs: &[String]) -> Result<crate::models::RefreshAccessResult> {
    let total_started = std::time::Instant::now();
    let device_id = device_id()?;
    let mut ids = credentials::license_ids()?;
    if credentials::hyogen_license_key()?.is_some() && !ids.iter().any(|id| id == "legacy-hyogen") {
        ids.push("legacy-hyogen".to_string());
    }
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("Unable to prepare the access service connection")?;
    let mut requests = Vec::new();
    let mut failures = Vec::new();
    for license_id in ids {
        let key = if license_id == "legacy-hyogen" {
            credentials::hyogen_license_key()
                .and_then(|key| key.ok_or_else(|| anyhow!("The stored Hyogen license key is unavailable.")))
        } else {
            credentials::license_key(&license_id)
                .and_then(|key| key.ok_or_else(|| anyhow!("The stored license key is unavailable.")))
        };
        let key = match key {
            Ok(key) => key,
            Err(_) => {
                failures.push(crate::models::RefreshAccessFailure {
                    license_id,
                    reason: "stored_key_unavailable".to_string(),
                });
                continue;
            }
        };
        let product_slug = if license_id == "legacy-hyogen" {
            HYOGEN_PRODUCT_SLUG.to_string()
        } else {
            let covered_products = match stored_product_slugs(&license_id) {
                Ok(products) => products,
                Err(_) => {
                    failures.push(crate::models::RefreshAccessFailure {
                        license_id,
                        reason: "stored_access_unavailable".to_string(),
                    });
                    continue;
                }
            };
            let Some(product_slug) = covered_product_for_refresh(&covered_products) else {
                continue;
            };
            product_slug.to_string()
        };
        requests.push((license_id, key, product_slug));
    }
    let preparation_ms = total_started.elapsed().as_millis() as u64;

    let network_started = std::time::Instant::now();
    let mut responses = run_bounded(requests, 3, |(license_id, key, product_slug)| {
        let client = &client;
        let device_id = &device_id;
        async move {
            let response = request_access_with_client(
                client,
                device_id,
                "/access/refresh",
                &key,
                &product_slug,
                Some(3),
            )
            .await;
            (license_id, key, response)
        }
    })
    .await;
    let network_wall_ms = network_started.elapsed().as_millis() as u64;
    responses.sort_by(|left, right| left.0.cmp(&right.0));

    let persist_started = std::time::Instant::now();
    for (license_id, key, response) in responses {
        match response {
            Ok(response) => {
                if persist_response(&key, &response, &device_id).is_err() {
                    failures.push(crate::models::RefreshAccessFailure {
                        license_id,
                        reason: "response_could_not_be_verified_or_saved".to_string(),
                    });
                }
            }
            Err(error) => {
                let reason = if error.to_string().contains("rejected the request") {
                    "request_rejected"
                } else {
                    "request_unavailable"
                };
                failures.push(crate::models::RefreshAccessFailure {
                    license_id,
                    reason: reason.to_string(),
                });
            }
        }
    }
    let persist_ms = persist_started.elapsed().as_millis() as u64;
    failures.sort_by(|left, right| left.license_id.cmp(&right.license_id));
    let state = status()?;
    let total_ms = total_started.elapsed().as_millis() as u64;
    Ok(crate::models::RefreshAccessResult {
        state,
        failures,
        durations: crate::models::RefreshAccessDurations {
            preparation_ms,
            network_wall_ms,
            persist_ms,
            total_ms,
        },
    })
}

async fn run_bounded<T, F, Fut>(items: Vec<T>, limit: usize, task: F) -> Vec<Fut::Output>
where
    T: Send,
    F: Fn(T) -> Fut + Sync,
    Fut: Future + Send,
    Fut::Output: Send,
{
    stream::iter(items.into_iter().map(task))
        .buffer_unordered(limit)
        .collect()
        .await
}

pub async fn deactivate(license_id: &str, product_slug: &str) -> Result<AccessState> {
    let product_slug = valid_product_slug(product_slug)?;
    let key = if license_id == "legacy-hyogen" {
        credentials::hyogen_license_key()?.ok_or_else(|| anyhow!("The stored Hyogen license key is unavailable."))?
    } else {
        credentials::license_key(license_id)?.ok_or_else(|| anyhow!("The selected license key is unavailable."))?
    };
    let device_id = device_id()?;
    post_deactivate(&key, &device_id, product_slug).await?;
    if license_id == "legacy-hyogen" {
        remove_legacy_hyogen_receipt(false)?;
    } else {
        remove_stored_product(license_id, product_slug)?;
    }
    status()
}

pub async fn reactivate(license_id: &str, product_slug: &str) -> Result<AccessState> {
    let product_slug = valid_product_slug(product_slug)?;
    let key = if license_id == "legacy-hyogen" {
        credentials::hyogen_license_key()?
            .ok_or_else(|| anyhow!("The stored Hyogen license key is unavailable."))?
    } else {
        credentials::license_key(license_id)?
            .ok_or_else(|| anyhow!("The selected license key is unavailable."))?
    };
    reactivate_with_license_key(&key, product_slug).await
}

pub async fn reactivate_with_key(key: &str, product_slug: &str) -> Result<AccessState> {
    let key = credentials::validate_license_key(key)?;
    reactivate_with_license_key(key, product_slug).await
}

async fn reactivate_with_license_key(key: &str, product_slug: &str) -> Result<AccessState> {
    let product_slug = valid_product_slug(product_slug)?;
    let device_id = device_id()?;
    let response = post_reactivate(
        &key,
        &device_id,
        product_slug,
        crate::settings::effective_device_name(),
    )
    .await?;
    ensure_single_product_response(&response, product_slug)?;
    let records = persist_response(&key, &response, &device_id)?;
    Ok(build_state(device_id, records))
}

/// Development invitation receipts stay separate from paid access. The
/// caller supplies the product selected by the build/install context; the
/// signed product grant and bundle set remain in the development receipt for
/// the plugin runtime to validate.
pub async fn activate_development_access(product_slug: &str) -> Result<DevelopmentAccessStatus> {
    let key = credentials::invitation_token()?
        .ok_or_else(|| anyhow!("No development invitation is connected."))?;
    let product_slug = valid_product_slug(product_slug)?;
    let current_device = device_id()?;
    let receipt_version =
        has_bound_development_receipt(product_slug, &current_device)?.then_some(3);
    let response = request_access("/access/activate", &key, product_slug, receipt_version).await?;
    accept_development_response(&response, &current_device, product_slug)
}

/// Refresh an already-bound invitation receipt and return the server's seat
/// snapshot without activating a new device.
pub async fn refresh_development_access(product_slug: &str) -> Result<DevelopmentAccessStatus> {
    let key = credentials::invitation_token()?
        .ok_or_else(|| anyhow!("No development invitation is connected."))?;
    let product_slug = valid_product_slug(product_slug)?;
    let current_device = device_id()?;
    if !has_bound_development_receipt(product_slug, &current_device)? {
        // A local receipt can outlive its server-side activation (for example,
        // after reinstalling the manager or restoring its data). Re-activate
        // this same device so the server can restore the receipt and return
        // current seat counts. The server treats activation for an existing
        // device as idempotent.
        return activate_development_access(product_slug).await;
    }
    let response = request_access("/access/refresh", &key, product_slug, Some(3)).await?;
    let product = response
        .products
        .iter()
        .find(|product| product.product_slug == product_slug)
        .ok_or_else(|| anyhow!("The development invitation did not cover this product."))?;
    if normalize_status(&product.status) == "not_activated" {
        return activate_development_access(product_slug).await;
    }
    accept_development_response(&response, &current_device, product_slug)
}

/// Refresh or activate the catalog's already-classified invitation products
/// in one request. Item failures are isolated so a failed product never
/// replaces its previously verified local receipt.
pub async fn refresh_development_access_batch(
    products: &[(String, bool)],
) -> Result<crate::models::DevelopmentAccessBatchResult> {
    let total_started = std::time::Instant::now();
    if products.is_empty() {
        return Ok(crate::models::DevelopmentAccessBatchResult {
            results: Vec::new(), network_wall_ms: 0, total_ms: 0, used_legacy_fallback: false,
            server_timings_ms: None,
        });
    }
    if products.len() > 8 {
        return Err(anyhow!("The invitation batch must contain between 1 and 8 products."));
    }
    let mut seen = std::collections::HashSet::new();
    for (slug, _) in products {
        valid_product_slug(slug)?;
        if !seen.insert(slug.as_str()) {
            return Err(anyhow!("The invitation batch contains a duplicate product."));
        }
    }
    let key = credentials::invitation_token()?
        .ok_or_else(|| anyhow!("No development invitation is connected."))?;
    let current_device = device_id()?;
    let client = crate::shared_http::service_client()
        .map_err(anyhow::Error::msg)
        .context("Unable to prepare the access service connection")?;
    let request = DevelopmentBatchRequest {
        key: &key,
        device_id: &current_device,
        device_name: crate::settings::effective_device_name(),
        receipt_version: 3,
        include_seat_counts: true,
        products: products.iter().map(|(slug, activate)| DevelopmentBatchProduct {
            product_slug: slug,
            action: if *activate { "activate" } else { "refresh" },
        }).collect(),
    };
    let network_started = std::time::Instant::now();
    let response = client
        .post(format!("{ACCESS_API_BASE}/access/refresh-batch"))
        .timeout(std::time::Duration::from_secs(20))
        .json(&request)
        .send()
        .await
        .context("The access service could not be reached")?;
    let network_wall_ms = network_started.elapsed().as_millis() as u64;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let body = response.json::<serde_json::Value>().await.unwrap_or_default();
        let code = body.get("code").and_then(serde_json::Value::as_str).unwrap_or("");
        if !batch_route_unavailable(status, code) {
            return Err(anyhow!("The access service rejected the batch request with HTTP {status}."));
        }
        let fallback_started = std::time::Instant::now();
        let fallback_results = run_bounded(products.to_vec(), 3, |(slug, activate)| async move {
            let started = std::time::Instant::now();
            let result = if activate {
                activate_development_access(&slug).await
            } else {
                refresh_development_access(&slug).await
            };
            development_batch_item(&slug, result, started.elapsed().as_millis() as u64)
        }).await;
        let mut results = fallback_results;
        results.sort_by(|left, right| left.product_slug.cmp(&right.product_slug));
        return Ok(crate::models::DevelopmentAccessBatchResult {
            results,
            network_wall_ms: fallback_started.elapsed().as_millis() as u64,
            total_ms: total_started.elapsed().as_millis() as u64,
            used_legacy_fallback: true,
            server_timings_ms: None,
        });
    }
    let batch = response.json::<DevelopmentBatchResponse>().await
        .context("The access service returned an invalid batch response")?;
    let server_timings_ms = batch.timings_ms;
    let requested = products.iter().map(|(slug, _)| slug.as_str()).collect::<Vec<_>>();
    let mut mapped = map_development_batch_results(batch.results, &requested)?;
    let mut results = Vec::with_capacity(products.len());
    for (slug, _) in products {
        let item = mapped.remove(slug).ok_or_else(|| anyhow!("The batch response is missing a requested product."))?;
        let started = std::time::Instant::now();
        let result = if !item.ok {
            Err(anyhow!("{}", batch_failure_message(&item)))
        } else {
            match item.response {
                None => Err(anyhow!("The batch success omitted its product response.")),
                Some(response) if response.products.iter().any(|product| valid_product_slug(&product.product_slug).is_err()) => {
                    Err(anyhow!("The batch product response contains an invalid product slug."))
                }
                Some(response) if response.products.iter().filter(|product| product.product_slug == *slug).count() != 1 => {
                    Err(anyhow!("The invitation response did not contain exactly one matching product."))
                }
                Some(response) => accept_development_response(&response, &current_device, slug),
            }
        };
        results.push(development_batch_item(slug, result, item.duration_ms.max(started.elapsed().as_millis() as u64)));
    }
    Ok(crate::models::DevelopmentAccessBatchResult {
        results,
        network_wall_ms,
        total_ms: total_started.elapsed().as_millis() as u64,
        used_legacy_fallback: false,
        server_timings_ms,
    })
}

fn batch_route_unavailable(status: u16, code: &str) -> bool {
    status == 404 && code == "rest_no_route"
}

fn batch_failure_message(item: &DevelopmentBatchResponseItem) -> String {
    item.error
        .as_deref()
        .filter(|message| !message.trim().is_empty())
        .or(item.error_code.as_deref())
        .unwrap_or("The invitation request failed.")
        .to_string()
}

fn map_development_batch_results(
    results: Vec<DevelopmentBatchResponseItem>,
    requested: &[&str],
) -> Result<std::collections::HashMap<String, DevelopmentBatchResponseItem>> {
    let requested = requested.iter().copied().collect::<std::collections::HashSet<_>>();
    let mut mapped = std::collections::HashMap::new();
    for item in results {
        valid_product_slug(&item.product_slug).context("The batch response contains an invalid product slug")?;
        if !requested.contains(item.product_slug.as_str()) || mapped.insert(item.product_slug.clone(), item).is_some() {
            return Err(anyhow!("The batch response contains an unknown or duplicate product."));
        }
    }
    if mapped.len() != requested.len() {
        return Err(anyhow!("The batch response is missing one or more requested products."));
    }
    Ok(mapped)
}

fn development_batch_item(
    product_slug: &str,
    result: Result<DevelopmentAccessStatus>,
    duration_ms: u64,
) -> crate::models::DevelopmentAccessBatchItem {
    match result {
        Ok(access) => crate::models::DevelopmentAccessBatchItem {
            product_slug: product_slug.to_string(), ok: true, access: Some(access), error: None, duration_ms,
        },
        Err(error) => crate::models::DevelopmentAccessBatchItem {
            product_slug: product_slug.to_string(), ok: false, access: None,
            error: Some(error.to_string()), duration_ms,
        },
    }
}

fn accept_development_response(
    response: &AccessResponse,
    current_device: &str,
    product_slug: &str,
) -> Result<DevelopmentAccessStatus> {
    let product = response.products.iter().find(|product| product.product_slug == product_slug)
        .ok_or_else(|| anyhow!("The development invitation did not cover this product."))?;
    if normalize_status(&product.status) != "active" {
        return Err(anyhow!("The development invitation returned {} for this product.", normalize_status(&product.status)));
    }
    let envelope = product.receipt.as_ref().ok_or_else(|| anyhow!("The development service returned no receipt."))?;
    let payload = verified_payload(envelope, current_device, Some(product_slug), None, true, true)?;
    if !payload.grants.iter().any(|grant| grant == &development_grant(product_slug)) {
        return Err(anyhow!("The development invitation did not grant access to this product."));
    }
    write_legacy_receipt(envelope, product_slug, true)?;
    let seats = product.seats_used.zip(product.seats_allowed).map(|(used, allowed)| SeatCounts { used, allowed });
    if let Some(seats) = seats.as_ref() { let _ = write_development_seat_counts(product_slug, seats); }
    Ok(status_from_payload(payload, current_device, seats))
}

pub async fn reactivate_development_access(product_slug: &str) -> Result<DevelopmentAccessStatus> {
    let key = credentials::invitation_token()?
        .ok_or_else(|| anyhow!("No development invitation is connected."))?;
    let product_slug = valid_product_slug(product_slug)?;
    let current_device = device_id()?;
    let response = post_reactivate(
        &key,
        &current_device,
        product_slug,
        crate::settings::effective_device_name(),
    )
    .await?;
    ensure_single_product_response(&response, product_slug)?;
    let product = response
        .products
        .iter()
        .find(|product| product.product_slug == product_slug)
        .ok_or_else(|| anyhow!("The development invitation did not cover this product."))?;
    if product.status != "active" {
        return Err(anyhow!(
            "The development invitation returned {} for this product.",
            normalize_status(&product.status)
        ));
    }
    let envelope = product
        .receipt
        .as_ref()
        .ok_or_else(|| anyhow!("The development service returned no receipt."))?;
    let payload = verified_payload(
        envelope,
        &current_device,
        Some(product_slug),
        None,
        true,
        true,
    )?;
    if !payload
        .grants
        .iter()
        .any(|grant| grant == &development_grant(product_slug))
    {
        return Err(anyhow!(
            "The development invitation did not grant access to this product."
        ));
    }
    write_legacy_receipt(envelope, product_slug, true)?;
    let seats = product
        .seats_used
        .zip(product.seats_allowed)
        .map(|(used, allowed)| SeatCounts { used, allowed });
    if let Some(seats) = seats.as_ref() {
        let _ = write_development_seat_counts(product_slug, seats);
    }
    Ok(status_from_payload(
        payload,
        &current_device,
        seats,
    ))
}

async fn request_access(
    path: &str,
    key: &str,
    product_slug: &str,
    receipt_version: Option<u32>,
) -> Result<AccessResponse> {
    let device_id = device_id()?;
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("Unable to prepare the access service connection")?;
    request_access_with_client(&client, &device_id, path, key, product_slug, receipt_version).await
}

async fn request_access_with_client(
    client: &Client,
    device_id: &str,
    path: &str,
    key: &str,
    product_slug: &str,
    receipt_version: Option<u32>,
) -> Result<AccessResponse> {
    let response = client
        .post(format!("{ACCESS_API_BASE}{path}"))
        .json(&AccessRequest {
            include_seat_counts: true,
            key,
            device_id,
            product_slug,
            device_name: crate::settings::effective_device_name(),
            receipt_version,
        })
        .send()
        .await
        .context("The access service could not be reached")?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let code = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|body| {
                body.get("code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            });
        let suffix = code.map(|value| format!(" ({value})")).unwrap_or_default();
        return Err(anyhow!(
            "The access service rejected the request with HTTP {status}{suffix}."
        ));
    }
    response
        .json::<AccessResponse>()
        .await
        .context("The access service returned an invalid product access response")
}

async fn post_deactivate(key: &str, device_id: &str, product_slug: &str) -> Result<()> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("Unable to prepare the access service connection")?;
    let response = client
        .post(format!("{ACCESS_API_BASE}/access/deactivate"))
        .json(&AccessRequest {
            include_seat_counts: true,
            key,
            device_id,
            product_slug,
            device_name: None,
            receipt_version: None,
        })
        .send()
        .await
        .context("The access service could not be reached")?;
    if response.status().is_success() {
        return Ok(());
    }
    let status = response.status().as_u16();
    let code = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|body| {
            body.get("code")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
    let suffix = code.map(|value| format!(" ({value})")).unwrap_or_default();
    Err(anyhow!(
        "The access service rejected the request with HTTP {status}{suffix}."
    ))
}

async fn post_reactivate(
    key: &str,
    device_id: &str,
    product_slug: &str,
    device_name: Option<String>,
) -> Result<AccessResponse> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("Unable to prepare the access service connection")?;
    post_reactivate_at(
        &client,
        &ACCESS_API_BASE,
        key,
        device_id,
        product_slug,
        device_name,
    )
    .await
}

async fn post_reactivate_at(
    client: &Client,
    base_url: &str,
    key: &str,
    device_id: &str,
    product_slug: &str,
    device_name: Option<String>,
) -> Result<AccessResponse> {
    let response = client
        .post(format!("{base_url}/access/reactivate"))
        .json(&ReactivateRequest {
            include_seat_counts: true,
            key,
            device_id,
            product_slug,
            receipt_version: 3,
            device_name,
        })
        .send()
        .await
        .context("The access service could not be reached")?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let code = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|body| {
                body.get("code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            });
        let suffix = code.map(|value| format!(" ({value})")).unwrap_or_default();
        return Err(anyhow!(
            "The access service rejected the request with HTTP {status}{suffix}."
        ));
    }
    response
        .json::<AccessResponse>()
        .await
        .context("The access service returned an invalid product access response")
}

fn persist_response(
    key: &str,
    response: &AccessResponse,
    device_id: &str,
) -> Result<Vec<VerifiedStoredProduct>> {
    let license_id = response.license_id.as_string();
    let license_id = credentials::validate_license_id(&license_id)?;
    for product in &response.products {
        let product_slug = valid_product_slug(&product.product_slug)?;
        if product.receipt.is_none()
            && matches!(
                product.status.as_str(),
                "awaiting_reactivation"
                    | "upgrade_required"
                    | "reactivation_required"
                    | "not_activated"
            )
            && has_bound_receipt(license_id, product_slug, device_id)?
        {
            continue;
        }
        let status = if product.status == "active" && product.receipt.is_none() {
            "invalid".to_string()
        } else {
            normalize_status(&product.status)
        };
        if let Some(receipt) = &product.receipt {
            verified_payload(receipt, device_id, Some(product_slug), None, false, false)
                .with_context(|| format!("The {product_slug} receipt could not be verified"))?;
        }
        write_stored_product(&StoredProductAccess {
            license_id: license_id.to_owned(),
            email: response.email.clone(),
            product_slug: product_slug.to_owned(),
            status,
            expires_at: product.expires_at,
            receipt: product.receipt.clone(),
            seats: product.seats_used.zip(product.seats_allowed).map(|(used, allowed)| SeatCounts {
                used,
                allowed,
            }),
        })?;
    }
    credentials::store_license_key(license_id, key)?;
    read_stored_records(device_id)
}

fn read_stored_records(device_id: &str) -> Result<Vec<VerifiedStoredProduct>> {
    let dir = product_access_dir()?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut records = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("Failed to read {}", dir.display()))? {
        let path = entry?.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        let mut stored = match serde_json::from_str::<StoredProductAccess>(&raw) {
            Ok(stored) => stored,
            Err(_) => continue,
        };
        if credentials::validate_license_id(&stored.license_id).is_err()
            || valid_product_slug(&stored.product_slug).is_err()
        {
            continue;
        }
        let mut message = None;
        if let Some(receipt) = &stored.receipt {
            match verified_payload(
                receipt,
                device_id,
                Some(&stored.product_slug),
                None,
                true,
                false,
            ) {
                Ok(payload) => {
                    stored.expires_at = Some(payload.expires_at);
                    if payload.expires_at <= unix_now()? {
                        stored.status = "expired".to_string();
                    } else if stored.status == "expired" {
                        stored.status = "active".to_string();
                    }
                }
                Err(error) => {
                    stored.status = "invalid".to_string();
                    message = Some(error.to_string());
                }
            }
        }
        records.push(VerifiedStoredProduct { stored, message });
    }
    Ok(records)
}

fn stored_product_slugs(license_id: &str) -> Result<Vec<String>> {
    let dir = product_access_dir()?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut products = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("Failed to read {}", dir.display()))? {
        let path = entry?.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        let stored = match serde_json::from_str::<StoredProductAccess>(&raw) {
            Ok(stored) => stored,
            Err(_) => continue,
        };
        if stored.license_id == license_id && valid_product_slug(&stored.product_slug).is_ok() {
            products.push(stored.product_slug);
        }
    }
    products.sort();
    products.dedup();
    Ok(products)
}

fn has_bound_receipt(license_id: &str, product_slug: &str, device_id: &str) -> Result<bool> {
    let path = stored_product_metadata_path(license_id, product_slug)?;
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("Failed to inspect the stored product receipt"),
    };
    let stored: StoredProductAccess =
        serde_json::from_str(&raw).context("The stored product access record is invalid")?;
    let Some(envelope) = stored.receipt else {
        return Ok(false);
    };
    Ok(verified_payload(&envelope, device_id, Some(product_slug), None, true, false)?.version == 3)
}

fn has_bound_development_receipt(product_slug: &str, device_id: &str) -> Result<bool> {
    let path = legacy_receipt_path(product_slug, true)?;
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("Failed to inspect the stored invitation receipt"),
    };
    let envelope: ReceiptEnvelope =
        serde_json::from_str(&raw).context("The stored invitation receipt is invalid JSON")?;
    Ok(verified_payload(&envelope, device_id, Some(product_slug), None, true, true)?.version == 3)
}

fn covered_product_for_refresh(products: &[String]) -> Option<&str> {
    products.first().map(String::as_str)
}

fn build_state(device_id: String, records: Vec<VerifiedStoredProduct>) -> AccessState {
    let mut products = std::collections::BTreeMap::<String, Vec<VerifiedStoredProduct>>::new();
    for record in records {
        products
            .entry(record.stored.product_slug.clone())
            .or_default()
            .push(record);
    }
    AccessState {
        device_id,
        products: products
            .into_iter()
            .map(|(product_slug, records)| {
                let status = records
                    .iter()
                    .map(|record| record.stored.status.as_str())
                    .max_by_key(|status| status_rank(status))
                    .unwrap_or("not_activated")
                    .to_string();
                let expires_at = records
                    .iter()
                    .filter_map(|record| record.stored.expires_at)
                    .max();
                let message = records.iter().find_map(|record| record.message.clone());
                let licenses = records
                    .into_iter()
                    .map(|record| LicenseSourceStatus {
                        seats: record.stored.seats.clone(),
                        license_id: record.stored.license_id.clone(),
                        email: record.stored.email,
                        status: record.stored.status,
                        expires_at: record.stored.expires_at,
                        key_available: record.stored.license_id == "legacy-hyogen"
                            || credentials::license_key(&record.stored.license_id)
                                .ok()
                                .flatten()
                                .is_some(),
                    })
                    .collect();
                AccessProductStatus {
                    product_slug,
                    status,
                    expires_at,
                    licenses,
                    message,
                }
            })
            .collect(),
    }
}

fn status_rank(status: &str) -> u8 {
    match status {
        "active" => 8,
        "expired" => 7,
        "upgrade_required" => 6,
        "device_limit_reached" => 5,
        "awaiting_reactivation" => 4,
        "device_revoked" | "revoked" => 3,
        "invalid" => 2,
        "not_activated" => 1,
        _ => 0,
    }
}

fn normalize_status(status: &str) -> String {
    match status {
        "reactivation_required" => "upgrade_required".to_string(),
        "active"
        | "device_limit_reached"
        | "expired"
        | "revoked"
        | "device_revoked"
        | "awaiting_reactivation"
        | "upgrade_required"
        | "not_activated" => status.to_string(),
        _ => "unknown".to_string(),
    }
}

fn ensure_single_product_response(response: &AccessResponse, product_slug: &str) -> Result<()> {
    if response.products.len() != 1 || response.products[0].product_slug != product_slug {
        return Err(anyhow!(
            "The access service returned a different product set than requested."
        ));
    }
    Ok(())
}

fn verified_payload(
    envelope: &ReceiptEnvelope,
    device_id: &str,
    expected_product: Option<&str>,
    expected_bundle: Option<&str>,
    allow_expired: bool,
    development: bool,
) -> Result<ReceiptPayload> {
    let payload = verify_envelope(envelope)?;
    if !matches!(payload.version, 1 | 2 | 3) {
        return Err(anyhow!("The receipt version is not supported."));
    }
    if payload.version == 3
        && !payload
            .activation_ref
            .as_deref()
            .is_some_and(valid_activation_ref)
    {
        return Err(anyhow!(
            "The version 3 receipt activation reference is invalid."
        ));
    }
    if payload.version == 3 && development && payload.development_bundles.is_none() {
        return Err(anyhow!(
            "The version 3 invitation receipt bundle list is missing."
        ));
    }
    let expected_product = expected_product.unwrap_or(HYOGEN_PRODUCT_SLUG);
    if valid_product_slug(expected_product).is_err()
        || valid_product_slug(&payload.product_slug).is_err()
    {
        return Err(anyhow!("The receipt product identifier is invalid."));
    }
    if payload.product_slug != expected_product {
        return Err(anyhow!("The receipt is for a different product."));
    }
    if payload.device_id != device_id {
        return Err(anyhow!("The receipt belongs to a different device."));
    }
    if development {
        if !has_development_access(&payload, expected_product) {
            return Err(anyhow!("The development receipt payload is invalid."));
        }
        if let Some(expected_bundle) = expected_bundle {
            let matches = payload
                .development_bundles
                .as_ref()
                .is_some_and(|bundles| bundles.iter().any(|bundle| bundle == expected_bundle))
                || payload.development_bundle.as_deref() == Some(expected_bundle);
            if !matches {
                return Err(anyhow!(
                    "The receipt is not bound to the requested development bundle."
                ));
            }
        }
    } else if payload.development_bundle.is_some() || payload.development_bundles.is_some() {
        return Err(anyhow!("The product license receipt payload is invalid."));
    }
    if payload.issued_at > payload.expires_at {
        return Err(anyhow!("The receipt payload is invalid."));
    }
    if !allow_expired && payload.expires_at <= unix_now()? {
        return Err(anyhow!("The license receipt has expired."));
    }
    Ok(payload)
}

fn valid_activation_ref(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn verify_envelope(envelope: &ReceiptEnvelope) -> Result<ReceiptPayload> {
    let verifying_key = pinned_verifying_key()?;
    verify_envelope_with_key(envelope, &verifying_key)
}

fn verify_envelope_with_key(
    envelope: &ReceiptEnvelope,
    verifying_key: &VerifyingKey,
) -> Result<ReceiptPayload> {
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(&envelope.payload)
        .context("The receipt payload encoding is invalid")?;
    let signature_bytes = URL_SAFE_NO_PAD
        .decode(&envelope.signature)
        .context("The receipt signature encoding is invalid")?;
    let signature = Signature::from_slice(&signature_bytes)
        .map_err(|_| anyhow!("The receipt signature has the wrong length"))?;
    verifying_key
        .verify(&payload_bytes, &signature)
        .map_err(|_| anyhow!("The receipt signature is invalid"))?;
    serde_json::from_slice(&payload_bytes).context("The receipt payload JSON is invalid")
}

fn pinned_verifying_key() -> Result<VerifyingKey> {
    if HYOGEN_ACCESS_PUBLIC_KEY_BASE64URL.is_empty() { return Err(anyhow!("Receipt verification is not configured in this build.")); }
    let bytes = URL_SAFE_NO_PAD.decode(HYOGEN_ACCESS_PUBLIC_KEY_BASE64URL).context("The pinned access public key is invalid")?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| anyhow!("The pinned access public key has the wrong length"))?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| anyhow!("The pinned access public key is invalid"))
}

fn status_from_payload(
    payload: ReceiptPayload,
    device_id: &str,
    seats: Option<SeatCounts>,
) -> DevelopmentAccessStatus {
    DevelopmentAccessStatus {
        product_slug: payload.product_slug,
        status: if payload.expires_at > unix_now().unwrap_or_default() { "active".to_string() } else { "expired".to_string() },
        device_id: device_id.to_owned(),
        seats,
        expires_at: Some(payload.expires_at),
        development_bundle: payload.development_bundle,
        development_bundles: payload.development_bundles.unwrap_or_default(),
        grants: payload.grants,
        message: None,
    }
}

fn read_legacy_hyogen_receipt(device_id: &str, development: bool) -> Result<Option<LegacyReceipt>> {
    let path = legacy_receipt_path(HYOGEN_PRODUCT_SLUG, development)?;
    if !path.exists() {
        return Ok(None);
    }
    let raw =
        fs::read_to_string(&path).with_context(|| format!("Failed to read {}", path.display()))?;
    let envelope = serde_json::from_str::<ReceiptEnvelope>(&raw)
        .context("The stored Hyogen receipt is invalid JSON")?;
    let payload = verified_payload(
        &envelope,
        device_id,
        Some(HYOGEN_PRODUCT_SLUG),
        development.then_some(HYOGEN_DEV_BUNDLE_IDENTIFIER),
        true,
        development,
    )?;
    Ok(Some(LegacyReceipt {
        envelope,
        expires_at: payload.expires_at,
    }))
}

struct LegacyReceipt {
    envelope: ReceiptEnvelope,
    expires_at: i64,
}

fn write_legacy_receipt(
    envelope: &ReceiptEnvelope,
    product_slug: &str,
    development: bool,
) -> Result<()> {
    let path = legacy_receipt_path(product_slug, development)?;
    atomic_write(&path, &serde_json::to_vec_pretty(envelope)?)
}

fn remove_legacy_hyogen_receipt(development: bool) -> Result<()> {
    if development {
        remove_development_seat_counts(HYOGEN_PRODUCT_SLUG)?;
    }
    match remove_receipt(&legacy_receipt_path(HYOGEN_PRODUCT_SLUG, development)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Failed to remove the legacy Hyogen receipt"),
    }
}

fn write_stored_product(stored: &StoredProductAccess) -> Result<()> {
    let metadata_path = stored_product_metadata_path(&stored.license_id, &stored.product_slug)?;
    atomic_write(&metadata_path, &serde_json::to_vec_pretty(stored)?)?;
    if let Some(receipt) = &stored.receipt {
        let receipt_path = stored_product_receipt_path(&stored.license_id, &stored.product_slug)?;
        atomic_write(&receipt_path, &serde_json::to_vec_pretty(receipt)?)?;
    } else {
        match remove_receipt(&stored_product_receipt_path(
            &stored.license_id,
            &stored.product_slug,
        )?) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).context("Failed to remove the stale product access receipt")
            }
        }
    }
    Ok(())
}

fn remove_stored_product(license_id: &str, product_slug: &str) -> Result<()> {
    match fs::remove_file(stored_product_metadata_path(license_id, product_slug)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Failed to remove the product access record"),
    }?;
    match remove_receipt(&stored_product_receipt_path(license_id, product_slug)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Failed to remove the product access receipt"),
    }
}

fn access_dir() -> Result<PathBuf> {
    dirs::data_local_dir().or_else(dirs::data_dir).map(|base| base.join("Moaz Elgabry Plugins").join("access")).ok_or_else(|| anyhow!("Unable to resolve local application data directory"))
}

fn product_access_dir() -> Result<PathBuf> { Ok(access_dir()?.join("products")) }

fn legacy_receipt_path(product_slug: &str, development: bool) -> Result<PathBuf> {
    valid_product_slug(product_slug)?;
    Ok(access_dir()?.join(if development { format!("{product_slug}.development.receipt.json") } else { format!("{product_slug}.receipt.json") }))
}

fn development_seat_counts_path(product_slug: &str) -> Result<PathBuf> {
    valid_product_slug(product_slug)?;
    Ok(access_dir()?.join(format!("{product_slug}.development.seats.json")))
}

fn write_development_seat_counts(product_slug: &str, seats: &SeatCounts) -> Result<()> {
    atomic_write(
        &development_seat_counts_path(product_slug)?,
        &serde_json::to_vec(seats)?,
    )
    .context("Failed to save the invitation seat snapshot")
}

fn remove_development_seat_counts(product_slug: &str) -> Result<()> {
    match remove_receipt(&development_seat_counts_path(product_slug)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Failed to remove the invitation seat snapshot"),
    }
}

fn stored_product_metadata_path(license_id: &str, product_slug: &str) -> Result<PathBuf> {
    credentials::validate_license_id(license_id)?;
    valid_product_slug(product_slug)?;
    let mut hasher = Sha256::new();
    hasher.update(license_id.as_bytes());
    let digest = hex::encode(hasher.finalize());
    Ok(product_access_dir()?.join(format!("{product_slug}.{digest}.json")))
}

fn stored_product_receipt_path(license_id: &str, product_slug: &str) -> Result<PathBuf> {
    credentials::validate_license_id(license_id)?;
    valid_product_slug(product_slug)?;
    Ok(access_dir()?.join(format!("{product_slug}.{license_id}.receipt.json")))
}

fn valid_product_slug(product_slug: &str) -> Result<&str> {
    let product_slug = product_slug.trim();
    if product_slug.is_empty()
        || product_slug.len() > 100
        || !product_slug.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || (index > 0 && byte == b'-')
        })
    {
        return Err(anyhow!("The product identifier is invalid."));
    }
    Ok(product_slug)
}

fn development_grant(product_slug: &str) -> String { format!("development_download:{product_slug}:dev") }

fn has_development_access(payload: &ReceiptPayload, product_slug: &str) -> bool {
    let has_grant = payload.grants.iter().any(|value| value == &development_grant(product_slug));
    let has_bundle_set = payload.development_bundles.as_ref().is_some_and(|bundles| !bundles.is_empty())
        || payload.development_bundle.as_ref().is_some_and(|bundle| !bundle.trim().is_empty());
    payload.product_slug == product_slug && has_grant && has_bundle_set
}

fn device_id() -> Result<String> {
    let raw = machine_uid().map_err(|error| anyhow!("Unable to resolve the OS machine identifier: {error}"))?;
    if raw.trim().is_empty() { return Err(anyhow!("The OS machine identifier is empty")); }
    let mut hasher = Sha256::new();
    hasher.update(b"moaz-access-device-v1:");
    hasher.update(raw.as_bytes());
    Ok(hex::encode(hasher.finalize()))
}

fn unix_now() -> Result<i64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).context("System clock is before the Unix epoch")?.as_secs() as i64)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let _receipt_lock = if path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".receipt.json")) {
        Some(lock_receipt(path)?)
    } else {
        None
    };
    let parent = path.parent().ok_or_else(|| anyhow!("The access path has no parent directory"))?;
    fs::create_dir_all(parent).with_context(|| format!("Failed to create {}", parent.display()))?;
    let temp_path = parent.join(format!(".{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), Uuid::new_v4()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp_path)?;
    set_user_only_permissions(&file)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    atomic_replace(&temp_path, path)
}

// The persistent sidecar is shared with the OFX workers. Never unlink it:
// removing it could let two processes lock different files for the same receipt.
fn lock_receipt(path: &Path) -> std::io::Result<File> {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    let lock_path = PathBuf::from(name);
    let parent = lock_path.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing receipt directory"))?;
    fs::create_dir_all(parent)?;
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path)?;
    set_user_only_permissions(&file).map_err(std::io::Error::other)?;
    file.lock()?;
    Ok(file)
}

fn remove_receipt(path: &Path) -> std::io::Result<()> {
    let _lock = lock_receipt(path)?;
    fs::remove_file(path)
}

fn set_user_only_permissions(file: &File) -> Result<()> {
    let _ = file;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; file.set_permissions(fs::Permissions::from_mode(0o600))?; }
    Ok(())
}

#[cfg(not(windows))]
fn atomic_replace(temp_path: &Path, path: &Path) -> Result<()> {
    fs::rename(temp_path, path)
        .with_context(|| format!("Failed to atomically write {}", path.display()))
}

#[cfg(windows)]
fn atomic_replace(temp_path: &Path, path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source: Vec<u16> = temp_path.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // Replacing via remove + rename creates a window where the final receipt
    // does not exist. Hyogen watches this directory and can mistake that gap
    // for a revoked grant. MoveFileExW replaces the destination atomically.
    let moved = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Failed to atomically write {}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch_item(slug: &str) -> DevelopmentBatchResponseItem {
        DevelopmentBatchResponseItem {
            product_slug: slug.to_string(),
            ok: false,
            response: None,
            error_code: Some("failed".to_string()),
            error: Some("failed".to_string()),
            duration_ms: 12,
        }
    }

    #[test]
    fn invitation_batch_request_has_exact_contract_shape() {
        let request = DevelopmentBatchRequest {
            key: "secret-never-log",
            device_id: "device",
            device_name: Some("Workstation".to_string()),
            receipt_version: 3,
            include_seat_counts: true,
            products: vec![
                DevelopmentBatchProduct { product_slug: "chromaspace", action: "refresh" },
                DevelopmentBatchProduct { product_slug: "lensdiff", action: "activate" },
            ],
        };
        let json = serde_json::to_value(request).unwrap();
        assert_eq!(json, serde_json::json!({
            "key":"secret-never-log", "device_id":"device", "device_name":"Workstation",
            "receipt_version":3, "include_seat_counts":true,
            "products":[{"product_slug":"chromaspace","action":"refresh"},{"product_slug":"lensdiff","action":"activate"}]
        }));
    }

    #[test]
    fn invitation_batch_response_accepts_optional_server_timings() {
        let older = serde_json::from_value::<DevelopmentBatchResponse>(serde_json::json!({
            "results": []
        })).unwrap();
        assert!(older.timings_ms.is_none());

        let previous_server = serde_json::from_value::<DevelopmentBatchResponse>(serde_json::json!({
            "results": [],
            "timings_ms": { "authentication": 7, "products": 18, "total": 25 }
        })).unwrap();
        assert_eq!(previous_server.timings_ms.unwrap().seat_counts, None);

        let newer = serde_json::from_value::<DevelopmentBatchResponse>(serde_json::json!({
            "results": [],
            "timings_ms": { "authentication": 7, "products": 18, "seat_counts": 4, "total": 25 }
        })).unwrap();
        let timings = newer.timings_ms.unwrap();
        assert_eq!(timings.authentication, 7);
        assert_eq!(timings.products, 18);
        assert_eq!(timings.seat_counts, Some(4));
        assert_eq!(timings.total, 25);
    }

    #[test]
    fn invitation_batch_mapping_is_order_independent_and_rejects_ambiguous_sets() {
        let mapped = map_development_batch_results(vec![batch_item("lensdiff"), batch_item("chromaspace")], &["chromaspace", "lensdiff"]).unwrap();
        assert_eq!(mapped.keys().cloned().collect::<std::collections::BTreeSet<_>>(), ["chromaspace", "lensdiff"].into_iter().map(str::to_string).collect());
        assert!(map_development_batch_results(vec![batch_item("chromaspace")], &["chromaspace", "lensdiff"]).is_err());
        assert!(map_development_batch_results(vec![batch_item("chromaspace"), batch_item("chromaspace")], &["chromaspace"]).is_err());
        assert!(map_development_batch_results(vec![batch_item("other")], &["chromaspace"]).is_err());
        assert!(map_development_batch_results(vec![batch_item("Bad_Slug")], &["chromaspace"]).is_err());
    }

    #[test]
    fn invitation_batch_fallback_only_matches_missing_route() {
        assert!(batch_route_unavailable(404, "rest_no_route"));
        assert!(!batch_route_unavailable(404, ""));
        assert!(!batch_route_unavailable(400, "rest_no_route"));
        assert!(!batch_route_unavailable(401, "rest_forbidden"));
        assert!(!batch_route_unavailable(500, ""));
    }

    #[test]
    fn invitation_batch_failure_prefers_readable_server_message() {
        let mut item = batch_item("chromaspace");
        item.error_code = Some("authorization_denied".to_string());
        item.error = Some("This invitation cannot access Chromaspace.".to_string());
        assert_eq!(batch_failure_message(&item), "This invitation cannot access Chromaspace.");

        item.error = Some("  ".to_string());
        assert_eq!(batch_failure_message(&item), "authorization_denied");
    }

    #[test]
    fn paid_refresh_batch_is_bounded_and_keeps_partial_results() {
        futures_executor::block_on(async {
            use std::sync::atomic::{AtomicUsize, Ordering};
            use std::sync::Arc;

            let active = Arc::new(AtomicUsize::new(0));
            let maximum = Arc::new(AtomicUsize::new(0));
            let results = run_bounded((0..8).collect(), 3, {
                let active = active.clone();
                let maximum = maximum.clone();
                move |value| {
                    let active = active.clone();
                    let maximum = maximum.clone();
                    async move {
                        let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                        maximum.fetch_max(current, Ordering::SeqCst);
                        let mut yielded = false;
                        futures_util::future::poll_fn(|context| {
                            if yielded {
                                std::task::Poll::Ready(())
                            } else {
                                yielded = true;
                                context.waker().wake_by_ref();
                                std::task::Poll::Pending
                            }
                        })
                        .await;
                        active.fetch_sub(1, Ordering::SeqCst);
                        if value == 4 {
                            Err("request unavailable")
                        } else {
                            Ok(value)
                        }
                    }
                }
            })
            .await;

            assert_eq!(maximum.load(Ordering::SeqCst), 3);
            assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 7);
            assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
        });
    }

    #[test]
    fn product_slugs_are_lowercase_and_path_safe() {
        assert!(valid_product_slug("hyogen").is_ok());
        assert!(valid_product_slug("me-open_drt").is_err());
        assert!(valid_product_slug("../other").is_err());
    }
    #[test]
    fn access_status_precedence_keeps_active_entitlement() {
        assert!(status_rank("active") > status_rank("expired"));
        assert!(status_rank("expired") > status_rank("device_limit_reached"));
    }
    #[test]
    fn seat_metadata_accepts_legacy_and_unlimited_responses() {
        let legacy: ProductResponse = serde_json::from_value(serde_json::json!({
            "product_slug": "hyogen", "status": "active"
        })).unwrap();
        assert_eq!(legacy.seats_used, None);
        let unlimited: ProductResponse = serde_json::from_value(serde_json::json!({
            "product_slug": "hyogen", "status": "active",
            "seats_used": 3, "seats_allowed": null
        })).unwrap();
        assert_eq!(unlimited.seats_used, Some(3));
        assert_eq!(unlimited.seats_allowed, Some(None));
        let finite: ProductResponse = serde_json::from_value(serde_json::json!({
            "product_slug": "hyogen", "status": "active",
            "seats_used": 2, "seats_allowed": 5
        })).unwrap();
        assert_eq!(finite.seats_used, Some(2));
        assert_eq!(finite.seats_allowed, Some(Some(5)));
    }

    #[test]
    fn request_shape_includes_product_scope() {
        let body = serde_json::to_value(AccessRequest {
            include_seat_counts: true,
            key: "key",
            device_id: "device",
            product_slug: "hyogen",
            device_name: None,
            receipt_version: None,
        })
        .unwrap();
        assert_eq!(body["product_slug"], "hyogen");
        assert_eq!(body["device_id"], "device");
        assert!(body.get("receipt_version").is_none());
        let reactivate = serde_json::to_value(ReactivateRequest {
            include_seat_counts: true,
            key: "key",
            device_id: "device",
            product_slug: "hyogen",
            receipt_version: 3,
            device_name: None,
        })
        .unwrap();
        assert_eq!(reactivate["receipt_version"], 3);
    }

    #[test]
    fn access_request_device_name_serializes_as_optional_snake_case() {
        let request = AccessRequest {
            include_seat_counts: true,
            key: "key",
            device_id: "device",
            product_slug: "hyogen",
            device_name: Some("Mój komputer 🖥️".to_string()),
            receipt_version: None,
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["device_name"], "Mój komputer 🖥️");
        assert!(value.get("deviceName").is_none());

        let empty = serde_json::to_value(AccessRequest {
            include_seat_counts: true,
            key: "key",
            device_id: "device",
            product_slug: "hyogen",
            device_name: Some(String::new()),
            receipt_version: None,
        })
        .unwrap();
        assert_eq!(empty["device_name"], "");

        let legacy = serde_json::to_value(AccessRequest {
            include_seat_counts: true,
            key: "key",
            device_id: "device",
            product_slug: "hyogen",
            device_name: None,
            receipt_version: None,
        })
        .unwrap();
        assert!(legacy.get("device_name").is_none());
    }

    #[test]
    fn license_id_accepts_wordpress_numeric_or_string_values() {
        let numeric: AccessResponse = serde_json::from_value(serde_json::json!({
            "license_id": 42,
            "products": []
        })).unwrap();
        assert_eq!(numeric.license_id.as_string(), "42");
        let textual: AccessResponse = serde_json::from_value(serde_json::json!({
            "license_id": "license-42",
            "products": []
        })).unwrap();
        assert_eq!(textual.license_id.as_string(), "license-42");
    }

    #[test]
    fn refresh_uses_a_saved_covered_product_instead_of_unrelated_catalog_products() {
        let saved_products = vec!["chromaspace".to_string()];
        let catalog_products = [
            "hyogen".to_string(),
            "chromaspace".to_string(),
            "lensdiff".to_string(),
        ];
        let target = covered_product_for_refresh(&saved_products);
        assert_eq!(target, Some("chromaspace"));
        assert!(catalog_products.iter().any(|product| product == "lensdiff"));
        assert_ne!(target, Some("lensdiff"));
    }

    #[test]
    fn development_access_accepts_a_non_hyogen_product_grant() {
        let payload = ReceiptPayload {
            version: 1,
            product_slug: "chromaspace".to_string(),
            device_id: "device".to_string(),
            issued_at: 1,
            expires_at: 2,
            license_id: None,
            development_bundle: None,
            development_bundles: Some(vec!["com.example.chromaspace.dev".to_string()]),
            grants: vec![development_grant("chromaspace")],
            activation_ref: None,
        };
        assert!(has_development_access(&payload, "chromaspace"));
        assert!(!has_development_access(&payload, HYOGEN_PRODUCT_SLUG));
    }

    #[test]
    fn v3_activation_reference_is_exactly_32_lowercase_hex_characters() {
        assert!(valid_activation_ref("0123456789abcdef0123456789abcdef"));
        assert!(!valid_activation_ref("0123456789ABCDEF0123456789ABCDEF"));
        assert!(!valid_activation_ref("0123456789abcdef0123456789abcde"));
        assert!(!valid_activation_ref("0123456789abcdef0123456789abcdefg"));
    }

    #[test]
    fn reactivation_statuses_are_preserved_and_ranked() {
        for status in [
            "device_revoked",
            "awaiting_reactivation",
            "upgrade_required",
            "not_activated",
        ] {
            assert_eq!(normalize_status(status), status);
        }
        assert_eq!(
            normalize_status("reactivation_required"),
            "upgrade_required"
        );
        assert!(status_rank("active") > status_rank("upgrade_required"));
        assert!(status_rank("upgrade_required") > status_rank("awaiting_reactivation"));
    }

    #[test]
    #[ignore = "requires an explicitly configured local staging service and ephemeral fixture credentials"]
    fn staging_reactivation_round_trip() {
        let base_url =
            std::env::var("MOAZ_PM_STAGE_BASE_URL").expect("MOAZ_PM_STAGE_BASE_URL must be set");
        let url = reqwest::Url::parse(&base_url).expect("staging base URL must be valid");
        assert_eq!(url.scheme(), "http", "staging service must use local HTTP");
        assert_eq!(
            url.host_str(),
            Some("127.0.0.1"),
            "staging service must use literal IPv4 loopback"
        );
        let key = std::env::var("MOAZ_PM_STAGE_KEY").expect("MOAZ_PM_STAGE_KEY must be set");
        let device_id =
            std::env::var("MOAZ_PM_STAGE_DEVICE_ID").expect("MOAZ_PM_STAGE_DEVICE_ID must be set");
        let product_slug = std::env::var("MOAZ_PM_STAGE_PRODUCT_SLUG")
            .expect("MOAZ_PM_STAGE_PRODUCT_SLUG must be set");
        let public_key = std::env::var("MOAZ_PM_STAGE_PUBLIC_KEY_BASE64URL")
            .expect("MOAZ_PM_STAGE_PUBLIC_KEY_BASE64URL must be set");
        let public_key: [u8; 32] = URL_SAFE_NO_PAD
            .decode(public_key)
            .expect("staging public key must be base64url")
            .try_into()
            .expect("staging public key must contain 32 bytes");
        let verifying_key = VerifyingKey::from_bytes(&public_key)
            .expect("staging public key must be valid Ed25519");
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("staging client must build");
        let response = tauri::async_runtime::block_on(post_reactivate_at(
            &client,
            base_url.trim_end_matches('/'),
            &key,
            &device_id,
            &product_slug,
            None,
        ))
        .expect("local staging reactivate request must succeed");
        assert_eq!(
            response.products.len(),
            1,
            "reactivation must return one product"
        );
        let product = &response.products[0];
        assert_eq!(product.product_slug, product_slug);
        assert_eq!(product.status, "active");
        let envelope = product
            .receipt
            .as_ref()
            .expect("reactivation response must include a receipt");
        let payload = verify_envelope_with_key(envelope, &verifying_key)
            .expect("staging receipt signature and payload must validate");
        assert_eq!(payload.version, 3);
        assert_eq!(payload.product_slug, product_slug);
        assert_eq!(payload.device_id, device_id);
        assert!(payload
            .activation_ref
            .as_deref()
            .is_some_and(valid_activation_ref));
        // Exercise the same atomic receipt writer used by reactivation without
        // modifying the operator's installed credentials or access directory.
        let directory = tempfile::tempdir().expect("isolated receipt directory");
        let output = std::env::var_os("MOAZ_PM_STAGE_RECEIPT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| directory.path().to_path_buf());
        let path = output.join(format!("{product_slug}.development.receipt.json"));
        atomic_write(&path, &serde_json::to_vec_pretty(envelope).unwrap())
            .expect("persist staging receipt");
        let stored: ReceiptEnvelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let stored_payload = verify_envelope_with_key(&stored, &verifying_key)
            .expect("persisted receipt must verify");
        assert_eq!(stored_payload.activation_ref, payload.activation_ref);
    }
}
