//! A renewable T3 pairing bound to this installation's proof key.

use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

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
const INVALID: &str = "Invalid T3 usage credential. Pair the display again.";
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
            .ok_or(INVALID)?;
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
        let url = join(base, "/oauth/token")?;
        const ACCESS_TOKEN: &str = "urn:ietf:params:oauth:token-type:access_token";
        const PAIRING_CODE: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
        let (token, token_type) =
            pairing_code.map_or((&*self.token, ACCESS_TOKEN), |code| (code, PAIRING_CODE));
        let grant_type = "urn:ietf:params:oauth:grant-type:token-exchange";
        let mut payload = vec![
            ("grant_type", grant_type),
            ("subject_token", token),
            ("subject_token_type", token_type),
            ("requested_token_type", ACCESS_TOKEN),
        ];
        if pairing_code.is_some() {
            payload.extend([("scope", SCOPE), ("client_label", "Server Status Display")]);
        }
        let mut response = agent
            .post(url.as_str())
            .header("DPoP", self.proof("POST", url.as_str(), false)?)
            .send_form(payload)
            .map_err(|error| {
                let is_rejected = matches!(error, ureq::Error::StatusCode(400 | 401 | 403));
                match (is_rejected, pairing_code) {
                    (true, Some(_)) => "T3 rejected the pairing code or its read scope.",
                    (true, None) => REPAIR,
                    (false, _) => "Could not contact T3 for usage authorization.",
                }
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

pub(super) fn credential_path(base: &Url) -> Result<PathBuf, &'static str> {
    let data = dirs::data_local_dir().ok_or("Could not find the T3 usage credential directory.")?;
    let name = format!("{:x}.json", Sha256::digest(base.as_str().as_bytes()));
    Ok(data.join("server-status-display/t3-usage").join(name))
}

/// Loads the saved credentials, and renews them shortly before they expire.
pub(super) fn load(
    agent: &ureq::Agent,
    base: &Url,
    path: &Path,
) -> Result<Credentials, &'static str> {
    let file = fs::File::open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "A T3 usage server needs pairing."
        } else {
            "Could not open the T3 usage credential."
        }
    })?;
    // Cut-off JSON does not parse, so the limit needs no other check.
    let mut saved: Credentials =
        serde_json::from_reader(file.take(MAX_CREDENTIAL)).map_err(|_| INVALID)?;
    if saved.expires_at <= OffsetDateTime::now_utc().unix_timestamp() + 300 {
        saved.exchange(agent, base, None)?;
        save(path, &saved).map_err(|_| "Could not save the renewed T3 usage credential.")?;
    }
    Ok(saved)
}

pub(super) fn pair(
    agent: &ureq::Agent,
    base: &Url,
    code: &str,
    path: &Path,
) -> Result<(), &'static str> {
    let url = join(base, "/.well-known/t3/environment")?;
    let descriptor: Value = agent
        .get(url.as_str())
        .call()
        .map_err(|_| "could not verify the T3 environment")?
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_json()
        .map_err(|_| "invalid T3 environment descriptor")?;
    if descriptor["capabilities"]["accessTokenRenewal"] != true {
        return Err("this T3 server does not support automatic pairing renewal");
    }
    let key = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .map_err(|_| "could not create the T3 usage proof key")?;
    let mut credentials = Credentials {
        key: URL_SAFE_NO_PAD.encode(key),
        token: String::new(),
        expires_at: 0,
    };
    credentials.exchange(agent, base, Some(code))?;
    // Confirm the one-time code issued a renewable session before reporting success.
    credentials.exchange(agent, base, None)?;
    save(path, &credentials).map_err(|_| "could not save the paired T3 usage credential")
}

fn join(base: &Url, path: &str) -> Result<Url, &'static str> {
    base.join(path).map_err(|_| "Invalid T3 server URL.")
}

fn save(path: &Path, credentials: &Credentials) -> std::io::Result<()> {
    let directory = path.parent().unwrap_or(path);
    fs::create_dir_all(directory)?;
    // tempfile uses mode 0600 on Unix. On Windows the directory inherits the user's AppData ACL.
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(file.as_file_mut(), credentials)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
