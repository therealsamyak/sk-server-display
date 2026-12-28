//! A renewable T3 pairing bound to this installation's proof key.

use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    rand::{SecureRandom as _, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;
use url::Url;

const SCOPE: &str = "diagnostics:read";
const MAX_CREDENTIAL: u64 = 16 * 1024;
const REPAIR: &str = "T3 usage authorization expired or was revoked. Pair the display again.";

#[derive(Serialize, Deserialize)]
pub(super) struct Credentials {
    key: String,
    token: String,
    expires_at: i64,
}

impl Credentials {
    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn proof(&self, method: &str, url: &str, bind_token: bool) -> Result<String, &'static str> {
        let rng = SystemRandom::new();
        let key = URL_SAFE_NO_PAD
            .decode(&self.key)
            .ok()
            .and_then(|bytes| {
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &bytes, &rng).ok()
            })
            .ok_or("Invalid T3 usage key. Pair the display again.")?;
        let public = key.public_key().as_ref();
        let mut nonce = [0; 16];
        rng.fill(&mut nonce)
            .map_err(|_| "Could not sign the T3 usage request.")?;
        let header = json!({"typ":"dpop+jwt", "alg":"ES256", "jwk":{
            "crv":"P-256", "kty":"EC",
            "x":URL_SAFE_NO_PAD.encode(&public[1..33]), "y":URL_SAFE_NO_PAD.encode(&public[33..65]),
        }});
        let mut claims = json!({
            "htm":method, "htu":url, "jti":URL_SAFE_NO_PAD.encode(nonce),
            "iat":OffsetDateTime::now_utc().unix_timestamp(),
        });
        if bind_token {
            claims["ath"] = json!(URL_SAFE_NO_PAD.encode(Sha256::digest(self.token.as_bytes())));
        }
        let message = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = key
            .sign(&rng, message.as_bytes())
            .map_err(|_| "Could not sign the T3 usage request.")?;
        Ok(format!(
            "{message}.{}",
            URL_SAFE_NO_PAD.encode(signature.as_ref())
        ))
    }

    fn exchange(
        &mut self,
        agent: &ureq::Agent,
        base: &Url,
        pairing_code: Option<&str>,
    ) -> Result<(), &'static str> {
        let url = base.join("/oauth/token").expect("validated T3 URL");
        let access_token_type = "urn:ietf:params:oauth:token-type:access_token";
        let mut payload = vec![
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", pairing_code.unwrap_or(&self.token)),
            (
                "subject_token_type",
                if pairing_code.is_some() {
                    "urn:t3:params:oauth:token-type:environment-bootstrap"
                } else {
                    access_token_type
                },
            ),
            ("requested_token_type", access_token_type),
        ];
        if pairing_code.is_some() {
            payload.extend([("scope", SCOPE), ("client_label", "Server Status Display")]);
        }
        let mut response = agent
            .post(url.as_str())
            .header("DPoP", self.proof("POST", url.as_str(), false)?)
            .send_form(payload)
            .map_err(|error| match error {
                ureq::Error::StatusCode(400 | 401 | 403) if pairing_code.is_some() => {
                    "T3 rejected the pairing code or its read scope."
                }
                ureq::Error::StatusCode(400 | 401 | 403) => REPAIR,
                _ => "Could not contact T3 for usage authorization.",
            })?;
        if !response.status().is_success() {
            return Err("Unexpected T3 usage authorization response.");
        }
        let access: Access = response
            .body_mut()
            .with_config()
            .limit(MAX_CREDENTIAL)
            .read_json()
            .map_err(|_| "Invalid T3 usage authorization response.")?;
        if access.scope != SCOPE
            || !access.token_type.eq_ignore_ascii_case("DPoP")
            || access.access_token.is_empty()
            || !access.access_token.bytes().all(|b| b.is_ascii_graphic())
            || access.expires_in <= 0
        {
            return Err("T3 did not return the expected read-only proof-bound session.");
        }
        self.token = access.access_token;
        self.expires_at = OffsetDateTime::now_utc()
            .unix_timestamp()
            .saturating_add(access.expires_in);
        Ok(())
    }
}

#[derive(Deserialize)]
struct Access {
    access_token: String,
    token_type: String,
    expires_in: i64,
    scope: String,
}

fn path(base: &Url) -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("server-status-display")
            .join("t3-usage")
            .join(format!(
                "{:x}.json",
                Sha256::digest(base.as_str().as_bytes())
            )),
    )
}

pub(super) fn credentials(agent: &ureq::Agent, base: &Url) -> Result<Credentials, &'static str> {
    let path = path(base).ok_or("Could not find the T3 usage credential directory.")?;
    load_at(agent, base, &path)
}

fn load_at(agent: &ureq::Agent, base: &Url, path: &Path) -> Result<Credentials, &'static str> {
    let file = fs::File::open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "A T3 usage server needs pairing."
        } else {
            "Could not open the T3 usage credential."
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_CREDENTIAL + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the T3 usage credential.")?;
    if bytes.len() as u64 > MAX_CREDENTIAL {
        return Err("Invalid T3 usage credential. Pair the display again.");
    }
    let mut saved: Credentials = serde_json::from_slice(&bytes)
        .map_err(|_| "Invalid T3 usage credential. Pair the display again.")?;
    if saved.expires_at <= OffsetDateTime::now_utc().unix_timestamp() + 300 {
        saved.exchange(agent, base, None)?;
        save(path, &saved).map_err(|_| "Could not save the renewed T3 usage credential.")?;
    }
    Ok(saved)
}

pub(super) fn pair(agent: &ureq::Agent, base: &Url, code: &str) -> anyhow::Result<()> {
    let path = path(base).context("could not find the T3 usage credential directory")?;
    pair_at(agent, base, code, &path)
}

fn pair_at(agent: &ureq::Agent, base: &Url, code: &str, path: &Path) -> anyhow::Result<()> {
    let descriptor = base
        .join("/.well-known/t3/environment")
        .expect("validated T3 URL");
    let descriptor: Value = agent
        .get(descriptor.as_str())
        .call()
        .map_err(|_| anyhow::anyhow!("could not verify the T3 environment"))?
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_json()
        .map_err(|_| anyhow::anyhow!("invalid T3 environment descriptor"))?;
    ensure!(
        descriptor["capabilities"]["accessTokenRenewal"] == true,
        "this T3 server does not support automatic pairing renewal"
    );
    let mut credentials = Credentials {
        key: URL_SAFE_NO_PAD.encode(
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("could not create the T3 usage proof key"))?
                .as_ref(),
        ),
        token: String::new(),
        expires_at: 0,
    };
    credentials
        .exchange(agent, base, Some(code))
        .map_err(|error| anyhow::anyhow!(error))?;
    // Confirm the one-time code issued a renewable session before reporting success.
    credentials
        .exchange(agent, base, None)
        .map_err(|error| anyhow::anyhow!(error))?;
    save(path, &credentials).context("could not save the paired T3 usage credential")
}

fn save(path: &Path, credentials: &Credentials) -> anyhow::Result<()> {
    let directory = path
        .parent()
        .context("missing T3 usage credential directory")?;
    fs::create_dir_all(directory)?;
    // tempfile uses mode 0600 on Unix. On Windows the directory inherits the user's AppData ACL.
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(file.as_file_mut(), credentials)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests;
