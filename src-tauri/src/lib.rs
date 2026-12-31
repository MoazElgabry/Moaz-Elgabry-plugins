mod access;
mod catalog;
mod credentials;
mod development;
mod device_name;
mod installer;
mod invitation_status;
mod models;
mod operation_progress;
mod settings;
mod shared_http;

use std::process::Command;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow};

const SUPPORT_URL: &str = "mailto:support@moazelgabry.com";
const INITIAL_WINDOW_WIDTH: u32 = 1180;
const INITIAL_WINDOW_HEIGHT: u32 = 860;
const MIN_WINDOW_WIDTH: u32 = 900;
const MIN_WINDOW_HEIGHT: u32 = 760;
const STARTUP_WINDOW_MARGIN: i32 = 24;

#[tauri::command]
async fn dashboard_state(
    app: AppHandle,
    operation_id: Option<String>,
) -> Result<models::DashboardState, String> {
    let progress = operation_id.map(|operation_id| {
        operation_progress::OperationProgressReporter::new(app, operation_id, None)
    });
    catalog::build_dashboard_state(progress)
        .await
        .map_err(|error| models::UiError::from_error("dashboard", &error).to_json_string())
}

#[tauri::command]
fn access_state() -> Result<models::AccessState, String> {
    access::status()
        .map_err(|error| models::UiError::from_error("license_access", &error).to_json_string())
}

#[tauri::command]
async fn activate_access(
    key: String,
    product_slug: String,
) -> Result<models::AccessOperationResult, String> {
    access::activate(key.trim(), product_slug.trim())
        .await
        .map_err(|error| models::UiError::from_error("license_access", &error).to_json_string())
}

#[tauri::command]
fn device_name_settings() -> Result<(Option<String>, Option<String>), String> {
    let settings = settings::load_settings()
        .map_err(|error| models::UiError::from_error("settings", &error).to_json_string())?;
    Ok((settings.device_name, device_name::default_device_name()))
}

#[tauri::command]
fn set_device_name(device_name: Option<String>) -> Result<(), String> {
    if let Some(name) = &device_name {
        settings::validate_device_name(name)
            .map_err(|error| models::UiError::from_error("settings", &error).to_json_string())?;
    }
    settings::update_settings(|current| {
        current.device_name = device_name.map(|name| name.trim_matches(' ').to_owned());
    })
    .map_err(|error| models::UiError::from_error("settings", &error).to_json_string())
}

#[tauri::command]
async fn refresh_access(product_slugs: Vec<String>) -> Result<models::RefreshAccessResult, String> {
    access::refresh(&product_slugs)
        .await
        .map_err(|error| models::UiError::from_error("license_access", &error).to_json_string())
}

#[tauri::command]
async fn activate_development_access(
    product_slug: String,
) -> Result<models::DevelopmentAccessStatus, String> {
    access::activate_development_access(product_slug.trim())
        .await
        .map_err(|error| {
            models::UiError::from_error("development_invitation", &error).to_json_string()
        })
}

#[tauri::command]
async fn refresh_development_access(
    product_slug: String,
) -> Result<models::DevelopmentAccessStatus, String> {
    access::refresh_development_access(product_slug.trim())
        .await
        .map_err(|error| {
            models::UiError::from_error("development_invitation", &error).to_json_string()
        })
}

#[tauri::command]
async fn refresh_development_access_batch(
    products: Vec<models::DevelopmentAccessBatchRequestItem>,
) -> Result<models::DevelopmentAccessBatchResult, String> {
    let products = products.into_iter().map(|item| (item.product_slug, item.activate)).collect::<Vec<_>>();
    access::refresh_development_access_batch(&products)
        .await
        .map_err(|error| models::UiError::from_error("development_invitation", &error).to_json_string())
}

#[tauri::command]
async fn reactivate_access(
    license_id: String,
    product_slug: String,
) -> Result<models::AccessState, String> {
    access::reactivate(license_id.trim(), product_slug.trim())
        .await
        .map_err(|error| models::UiError::from_error("license_access", &error).to_json_string())
}

#[tauri::command]
async fn reactivate_access_with_key(
    key: String,
    product_slug: String,
) -> Result<models::AccessState, String> {
    access::reactivate_with_key(key.trim(), product_slug.trim())
        .await
        .map_err(|error| models::UiError::from_error("license_access", &error).to_json_string())
}

#[tauri::command]
async fn reactivate_development_access(
    product_slug: String,
) -> Result<models::DevelopmentAccessStatus, String> {
    access::reactivate_development_access(product_slug.trim())
        .await
        .map_err(|error| {
            models::UiError::from_error("development_invitation", &error).to_json_string()
        })
}

#[tauri::command]
fn development_receipt_status(product_slug: String) -> Result<String, String> {
    access::development_receipt_status(product_slug.trim())
        .map_err(|error| {
            models::UiError::from_error("development_receipt_status", &error).to_json_string()
        })
}

#[tauri::command]
fn development_seat_counts(
    product_slug: String,
) -> Result<Option<models::SeatCounts>, String> {
    access::development_seat_counts(product_slug.trim()).map_err(|error| {
        models::UiError::from_error("development_seat_counts", &error).to_json_string()
    })
}

#[tauri::command]
async fn deactivate_access(
    license_id: String,
    product_slug: String,
) -> Result<models::AccessState, String> {
    access::deactivate(license_id.trim(), product_slug.trim())
        .await
        .map_err(|error| models::UiError::from_error("license_access", &error).to_json_string())
}

#[tauri::command]
async fn apply_plugin_action(
    app: AppHandle,
    plugin_id: String,
    action: String,
    target_version: Option<String>,
    operation_id: String,
) -> Result<models::PluginOperationResult, String> {
    installer::apply_plugin_action(
        &app,
        &plugin_id,
        &action,
        target_version.as_deref(),
        &operation_id,
    )
    .await
    .map_err(|error| models::UiError::from_error("plugin_action", &error).to_json_string())
}

#[tauri::command]
async fn set_beta_releases_enabled(enabled: bool) -> Result<(), String> {
    settings::update_settings(|current| current.beta_releases_enabled = enabled)
        .map_err(|error| models::UiError::from_error("settings", &error).to_json_string())
}

#[tauri::command]
async fn set_development_builds_enabled(enabled: bool) -> Result<(), String> {
    settings::update_settings(|current| current.development_builds_enabled = enabled)
        .map_err(|error| models::UiError::from_error("settings", &error).to_json_string())
}

#[tauri::command]
async fn connect_development_invitation(token: String) -> Result<Option<String>, String> {
    let catalog = crate::development::validate_token_and_catalog(&token)
        .await
        .map_err(|error| {
            models::UiError::from_error("development_invitation", &error).to_json_string()
        })?;
    crate::access::forget_development_receipts().map_err(|error| {
        models::UiError::from_error("development_invitation", &error).to_json_string()
    })?;
    if let Err(error) = crate::credentials::store_invitation_token(&token) {
        let _ = crate::invitation_status::write(crate::invitation_status::InvitationStatus::Unknown);
        return Err(models::UiError::from_error("development_invitation", &error).to_json_string());
    }
    let _ = crate::invitation_status::write(crate::invitation_status::InvitationStatus::Connected);
    Ok(catalog.email)
}

#[tauri::command]
async fn forget_development_invitation() -> Result<(), String> {
    crate::access::forget_development_receipts().map_err(|error| {
        models::UiError::from_error("development_invitation", &error).to_json_string()
    })?;
    if let Err(error) = crate::credentials::forget_invitation_token() {
        let _ = crate::invitation_status::write(crate::invitation_status::InvitationStatus::Unknown);
        return Err(models::UiError::from_error("development_invitation", &error).to_json_string());
    }
    let _ = crate::invitation_status::write(crate::invitation_status::InvitationStatus::Disconnected);
    Ok(())
}

#[tauri::command]
fn invitation_request_receipt() -> Result<Option<String>, String> {
    crate::credentials::invitation_request_receipt()
        .map_err(|error| models::UiError::from_error("invitation_request", &error).to_json_string())
}

#[tauri::command]
fn store_invitation_request_receipt(receipt: String) -> Result<(), String> {
    crate::credentials::store_invitation_request_receipt(&receipt)
        .map_err(|error| models::UiError::from_error("invitation_request", &error).to_json_string())
}

#[tauri::command]
fn forget_invitation_request_receipt() -> Result<(), String> {
    crate::credentials::forget_invitation_request_receipt()
        .map_err(|error| models::UiError::from_error("invitation_request", &error).to_json_string())
}

#[tauri::command]
async fn export_plugin_logs(
    app: AppHandle,
    plugin_id: String,
    destination_dir: String,
    remove_previous_logs: bool,
) -> Result<models::PluginOperationResult, String> {
    installer::export_plugin_logs(&app, &plugin_id, &destination_dir, remove_previous_logs)
        .await
        .map_err(|error| models::UiError::from_error("export_logs", &error).to_json_string())
}

#[tauri::command]
async fn check_plugin_log_export_ready(plugin_id: String) -> Result<(), String> {
    installer::check_plugin_log_export_ready(&plugin_id)
        .await
        .map_err(|error| models::UiError::from_error("export_logs", &error).to_json_string())
}

#[tauri::command]
fn open_support_link() -> Result<(), String> {
    let mut command = if cfg!(target_os = "windows") {
        let mut command = Command::new("rundll32.exe");
        command.args(["url.dll,FileProtocolHandler", SUPPORT_URL]);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg(SUPPORT_URL);
        command
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(SUPPORT_URL);
        command
    };

    command
        .spawn()
        .map(|_| ())
        .map_err(|error| {
            let error = anyhow::Error::from(error);
            models::UiError::from_error("support_link", &error).to_json_string()
        })
}

fn place_startup_window(window: &WebviewWindow) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()? else {
        return Ok(());
    };

    let work_area = monitor.work_area();
    let scale = monitor.scale_factor();
    let margin = (STARTUP_WINDOW_MARGIN as f64 * scale).round().max(0.0) as i32;
    let horizontal_margin = margin.saturating_mul(2).max(0) as u32;
    let vertical_margin = margin.saturating_mul(2).max(0) as u32;
    let target_width = scaled_dimension(INITIAL_WINDOW_WIDTH, scale)
        .min(work_area.size.width.saturating_sub(horizontal_margin))
        .max(MIN_WINDOW_WIDTH.min(work_area.size.width));
    let target_height = scaled_dimension(INITIAL_WINDOW_HEIGHT, scale)
        .min(work_area.size.height.saturating_sub(vertical_margin))
        .max(MIN_WINDOW_HEIGHT.min(work_area.size.height));
    let centered_x =
        work_area.position.x + ((work_area.size.width as i32 - target_width as i32) / 2).max(0);
    let top_y = work_area.position.y + margin;

    window.set_size(Size::Physical(PhysicalSize::new(
        target_width,
        target_height,
    )))?;
    window.set_position(Position::Physical(PhysicalPosition::new(centered_x, top_y)))?;
    Ok(())
}

fn scaled_dimension(value: u32, scale: f64) -> u32 {
    (value as f64 * scale).round().max(1.0) as u32
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin({
            let updater = tauri_plugin_updater::Builder::new();
            #[cfg(target_os = "macos")]
            let updater = updater.target("darwin-universal");
            updater.build()
        });

    builder
        .invoke_handler(tauri::generate_handler![
            dashboard_state,
            access_state,
            device_name_settings,
            set_device_name,
            activate_access,
            reactivate_access,
            reactivate_access_with_key,
            refresh_access,
            activate_development_access,
            refresh_development_access,
            refresh_development_access_batch,
            reactivate_development_access,
            development_receipt_status,
            development_seat_counts,
            deactivate_access,
            apply_plugin_action,
            export_plugin_logs,
            check_plugin_log_export_ready,
            set_beta_releases_enabled,
            set_development_builds_enabled,
            connect_development_invitation,
            forget_development_invitation,
            invitation_request_receipt,
            store_invitation_request_receipt,
            forget_invitation_request_receipt,
            open_support_link
        ])
        .setup(|app| {
            let status = match crate::credentials::invitation_token() {
                Ok(Some(_)) => crate::invitation_status::InvitationStatus::Connected,
                Ok(None) => crate::invitation_status::InvitationStatus::Disconnected,
                Err(_) => crate::invitation_status::InvitationStatus::Unknown,
            };
            let _ = crate::invitation_status::write(status);
            if let Some(window) = app.get_webview_window("main") {
                place_startup_window(&window)?;
                window.show()?;
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Moaz Elgabry Plugins");
}
