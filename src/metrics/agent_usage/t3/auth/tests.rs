use std::{
    io::{BufRead as _, BufReader, Write as _},
    net::TcpListener,
    thread,
    time::Duration,
};

use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

use super::*;

fn unpack(segment: &str) -> Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(segment).unwrap()).unwrap()
}

#[test]
fn pairing_and_renewal_use_one_proof_key_and_preserve_read_scope() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let expected_url = base.join("/oauth/token").unwrap().to_string();
    let server = thread::spawn(move || {
        let mut public = None;
        let mut last_nonce = None;
        for index in 0..4 {
            let (mut tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&mut tcp);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let is_descriptor = index == 0;
            assert!(line.starts_with(if is_descriptor {
                "GET /.well-known/t3/environment "
            } else {
                "POST /oauth/token "
            }));
            let mut proof = None;
            let mut body_size = 0;
            let mut content_type = None;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                if name.eq_ignore_ascii_case("dpop") {
                    proof = Some(value.trim().to_owned());
                }
                if name.eq_ignore_ascii_case("content-type") {
                    content_type = Some(value.trim().to_owned());
                }
                if name.eq_ignore_ascii_case("content-length") {
                    body_size = value.trim().parse().unwrap();
                }
            }
            let mut bytes = vec![0; body_size];
            reader.read_exact(&mut bytes).unwrap();
            let payload = if is_descriptor {
                json!({"capabilities": {"accessTokenRenewal": true}})
            } else {
                let proof = proof.unwrap();
                let (message, signature) = proof.rsplit_once('.').unwrap();
                let (header, claims) = message.split_once('.').unwrap();
                let header = unpack(header);
                let claims = unpack(claims);
                let mut key = vec![4];
                for axis in ["x", "y"] {
                    key.extend(
                        URL_SAFE_NO_PAD
                            .decode(header["jwk"][axis].as_str().unwrap())
                            .unwrap(),
                    );
                }
                UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key)
                    .verify(
                        message.as_bytes(),
                        &URL_SAFE_NO_PAD.decode(signature).unwrap(),
                    )
                    .unwrap();
                assert_eq!(claims["htu"], expected_url);
                assert_eq!(claims["htm"], "POST");
                assert!(claims.get("ath").is_none());
                assert_ne!(
                    last_nonce.replace(claims["jti"].clone()),
                    Some(claims["jti"].clone())
                );
                assert_eq!(
                    content_type.as_deref(),
                    Some("application/x-www-form-urlencoded")
                );
                let body: std::collections::HashMap<_, _> =
                    url::form_urlencoded::parse(&bytes).into_owned().collect();
                if index == 1 {
                    public = Some(key);
                    assert_eq!(body["subject_token"], "fixture_pairing_code");
                    assert_eq!(body["scope"], "diagnostics:read");
                    assert_eq!(
                        body["subject_token_type"],
                        "urn:t3:params:oauth:token-type:environment-bootstrap"
                    );
                } else {
                    assert_eq!(public.as_ref(), Some(&key));
                    assert_eq!(
                        body["subject_token"],
                        format!("fixture_access_{}", index - 1)
                    );
                    assert!(!body.contains_key("scope"));
                    assert_eq!(
                        body["subject_token_type"],
                        "urn:ietf:params:oauth:token-type:access_token"
                    );
                }
                json!({"token_type": "DPoP", "scope": "diagnostics:read",
                    "access_token": format!("fixture_access_{index}"), "expires_in": 3600})
            }
            .to_string();
            write!(tcp, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",payload.len()).unwrap();
        }
    });
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .proxy(None)
        .build()
        .into();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    pair_at(&agent, &base, "fixture_pairing_code", &path).unwrap();
    let mut initial = load_at(&agent, &base, &path).unwrap();
    initial.expires_at = 0;
    save(&path, &initial).unwrap();
    let renewed = load_at(&agent, &base, &path).unwrap();
    assert_eq!(renewed.token(), "fixture_access_3");
    assert_eq!(initial.key, renewed.key);
    assert_eq!(
        load_at(&agent, &base, &path).unwrap().token(),
        "fixture_access_3"
    );
    server.join().unwrap();
}
