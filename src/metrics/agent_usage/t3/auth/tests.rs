use std::{
    collections::{HashMap, HashSet},
    io::{BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

use super::*;

struct TokenRequest {
    start: String,
    headers: HashMap<String, String>,
    form: HashMap<String, String>,
}

fn read_request(stream: &TcpStream) -> TokenRequest {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut start = String::new();
    reader.read_line(&mut start).unwrap();
    let headers: HashMap<_, _> = reader
        .by_ref()
        .lines()
        .map(Result::unwrap)
        .take_while(|line| !line.is_empty())
        .map(|line| {
            let (name, value) = line.split_once(':').unwrap();
            (name.to_lowercase(), value.trim().to_owned())
        })
        .collect();
    let length = headers.get("content-length");
    let mut body = vec![0; length.map_or(0, |length| length.parse().unwrap())];
    reader.read_exact(&mut body).unwrap();
    TokenRequest {
        start,
        headers,
        form: url::form_urlencoded::parse(&body).into_owned().collect(),
    }
}

/// Checks the signature of a proof, and returns its public key and claims.
fn verify_proof(proof: &str) -> (Vec<u8>, Value) {
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text).unwrap();
    let (message, signature) = proof.rsplit_once('.').unwrap();
    let (header, claims) = message.split_once('.').unwrap();
    let [header, claims]: [Value; 2] =
        [header, claims].map(|part| serde_json::from_slice(&decode(part)).unwrap());
    let axes = ["x", "y"].map(|axis| decode(header["jwk"][axis].as_str().unwrap()));
    let key = [&[4][..], &axes[0], &axes[1]].concat();
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key)
        .verify(message.as_bytes(), &decode(signature))
        .unwrap();
    (key, claims)
}

#[test]
fn pairing_and_renewal_use_one_proof_key_and_preserve_read_scope() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let server = thread::spawn(move || {
        let answer = |index: usize| {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&stream);
            let reply = json!({
                "capabilities": {"accessTokenRenewal": true},
                "token_type": "DPoP", "scope": "diagnostics:read",
                "access_token": format!("fixture_access_{index}"), "expires_in": 3600,
            })
            .to_string();
            let length = reply.len();
            let head = format!("Connection: close\r\nContent-Length: {length}");
            write!(stream, "HTTP/1.1 200 OK\r\n{head}\r\n\r\n{reply}").unwrap();
            request
        };
        [0, 1, 2, 3].map(answer)
    });
    let agent = crate::metrics::agent_usage::direct_agent(Duration::from_secs(2));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("t3-usage/credentials.json");
    pair(&agent, &base, "fixture_pairing_code", &path).unwrap();
    let mut paired = load(&agent, &base, &path).unwrap();
    assert_eq!(paired.token(), "fixture_access_2");
    paired.expires_at = 0;
    save(&path, &paired).unwrap();
    // The second load uses the saved renewal.
    for renewed in [load(&agent, &base, &path), load(&agent, &base, &path)] {
        let renewed = renewed.unwrap();
        assert_eq!(renewed.token(), "fixture_access_3");
        assert_eq!(renewed.key, paired.key);
    }

    let [descriptor, exchanges @ ..] = server.join().unwrap();
    let start = "GET /.well-known/t3/environment ";
    assert!(descriptor.start.starts_with(start));
    let access = "urn:ietf:params:oauth:token-type:access_token";
    let pairing = "urn:t3:params:oauth:token-type:environment-bootstrap";
    let expected = [
        ("fixture_pairing_code", pairing, Some("diagnostics:read")),
        ("fixture_access_1", access, None),
        ("fixture_access_2", access, None),
    ];
    let proofs = exchanges.iter().zip(expected).map(|(request, form)| {
        let claims = check_exchange(request, form);
        assert_eq!(claims.1["htu"], format!("{base}oauth/token"));
        claims
    });
    let (keys, nonces): (HashSet<_>, HashSet<_>) = proofs
        .map(|(key, claims)| (key, claims["jti"].to_string()))
        .unzip();
    assert_eq!((keys.len(), nonces.len()), (1, 3));
}

/// Checks a token request, and returns the key and the claims of its proof.
fn check_exchange(
    request: &TokenRequest,
    (token, token_type, scope): (&str, &str, Option<&str>),
) -> (Vec<u8>, Value) {
    assert!(request.start.starts_with("POST /oauth/token "));
    let content_type = &request.headers["content-type"];
    assert_eq!(content_type, "application/x-www-form-urlencoded");
    assert_eq!(request.form["subject_token"], token);
    assert_eq!(request.form["subject_token_type"], token_type);
    assert_eq!(request.form.get("scope").map(String::as_str), scope);
    let (key, claims) = verify_proof(&request.headers["dpop"]);
    assert_eq!(claims["htm"], "POST");
    assert_eq!(claims.get("ath"), None);
    (key, claims)
}
