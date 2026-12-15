mod account;
pub(crate) mod sheets;
mod stdio;
mod transport;

pub use stdio::serve;

pub fn connection(action: &str, token: Option<String>) -> Result<serde_json::Value, String> {
    account::manage(action, token)
}
