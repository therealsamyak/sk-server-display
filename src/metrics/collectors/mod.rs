pub(crate) mod glances;
mod glances_uptime;
pub(crate) mod kuma;
pub(crate) mod local;
pub(crate) mod scrutiny;
pub(crate) mod tailscale;

use ureq::{Agent, Body, Error, http::Response};

/// Sends a metrics request and rejects redirect responses in direct HTTP mode.
fn request_metrics(agent: &Agent, url: &str) -> Result<Response<Body>, Error> {
    let response = agent.get(url).call()?;
    let status = response.status();
    if agent.config().max_redirects() == 0 && status.is_redirection() {
        return Err(Error::StatusCode(status.as_u16()));
    }
    Ok(response)
}
