use reqwest::Client;
use std::sync::OnceLock;

static SERVICE_CLIENT: OnceLock<std::result::Result<Client, String>> = OnceLock::new();

pub(crate) fn service_client() -> std::result::Result<Client, String> {
    SERVICE_CLIENT
        .get_or_init(|| Client::builder().build().map_err(|error| error.to_string()))
        .clone()
}
