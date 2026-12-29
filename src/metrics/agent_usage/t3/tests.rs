use super::*;

fn report(window: Window, now: OffsetDateTime, host: &str, status: &str) -> Value {
    json!({
        "contractVersion": 6,
        "readAt": now.format(&Rfc3339).unwrap(),
        "timeZone": "America/Los_Angeles",
        "sinceDay": window.start.to_string(), "untilDay": window.end.to_string(),
        "sources": [{"fingerprint": {
            "hostId": host, "provider": "codex", "resolvedHomePath": "fixture", "volumeId": null,
        }, "status": status}],
        "buckets": [],
    })
}

fn bucket(day: Date, model: &str, output: u64) -> Value {
    json!({
        "day": day.to_string(), "provider": "codex", "model": model, "sourcePath": "fixture",
        "totals": {
            "uncachedInputTokens": 1, "cachedInputTokens": 2, "cacheCreationTokens": 3,
            "outputTokens": output, "reasoningTokens": output,
        },
    })
}

fn success(value: Value) -> Summary {
    let response = json!({"_tag":"Exit", "requestId":"1", "exit":{"_tag":"Success","value":value}});
    decode_reply(&response.to_string()).unwrap().unwrap()
}

#[test]
fn combines_distinct_hosts_and_deduplicates_a_shared_source() {
    let name = "America/Los_Angeles";
    let zone = TimeZone::get(name).unwrap();
    let now = time::macros::datetime!(2026-11-02 05:01:00 UTC);
    let window = Window::new(UsageRange::Month, now, &zone);
    let mut machine = report(window, now, "first", "ok");
    machine["buckets"] = json!([bucket(window.end, "model-a", 12)]);
    let mut duplicate = report(window, now + Duration::MINUTE, "first", "partial");
    duplicate["buckets"] = json!([
        bucket(window.end, "model-a", 12),
        bucket(window.end, "model-b", 4),
    ]);
    let mut second = report(window, now, "second", "ok");
    second["buckets"] = json!([bucket(window.end, "model-a", 6)]);
    let pooled = pool(
        &window,
        &zone,
        name,
        &[success(machine), success(duplicate), success(second)],
    )
    .unwrap();
    assert_eq!(pooled.days.len(), 30);
    assert_eq!(pooled.days[29], 40);
    assert_eq!(pooled.codex[29], 40);
    assert_eq!(pooled.tokens.unwrap().output, 22);
    assert_eq!(pooled.tokens.unwrap().cached, 6);
}

#[test]
fn groups_usage_by_provider_and_not_by_model() {
    let zone = TimeZone::UTC;
    let now = time::macros::datetime!(2026-12-19 12:00:00 UTC);
    let window = Window::new(UsageRange::Week, now, &zone);
    let mut machine = report(window, now, "first", "ok");
    machine["timeZone"] = json!("UTC");
    let providers = ["codex", "claude", "antigravity", "opencode"];
    machine["sources"] = providers
        .map(|provider| {
            let mut source = machine["sources"][0].clone();
            source["fingerprint"]["provider"] = json!(provider);
            source
        })
        .to_vec()
        .into();
    machine["buckets"] = providers
        .map(|provider| {
            let mut bucket = bucket(window.end, "gemini-example", 4);
            bucket["provider"] = json!(provider);
            bucket
        })
        .to_vec()
        .into();
    let pooled = pool(&window, &zone, "UTC", &[success(machine)]).unwrap();
    assert_eq!(pooled.days[6], 40);
    for days in [&pooled.codex, &pooled.claude, &pooled.antigravity] {
        assert_eq!(days[6], 10);
    }
}

#[test]
fn every_range_uses_calendar_days_in_one_reporting_zone() {
    let name = "America/Los_Angeles";
    let zone = TimeZone::get(name).unwrap();
    let now = time::macros::datetime!(2026-11-02 05:01:00 UTC);
    for range in [UsageRange::Week, UsageRange::Month, UsageRange::Quarter] {
        let window = Window::new(range, now, &zone);
        assert_eq!(window.end, time::macros::date!(2026 - 11 - 01));
        assert_eq!(
            (window.end - window.start).whole_days() + 1,
            range.days() as i64
        );
        assert!(window.input(name).get("sinceTime").is_none());
    }
    let window = Window::new(UsageRange::Hours, now, &zone);
    let input = window.input(name);
    // Daylight saving time ended two hours after this midnight.
    assert_eq!(input["sinceDay"], "2026-11-01");
    assert_eq!(input["untilDay"], "2026-11-01");
    assert_eq!(input["sinceTime"], "2026-11-01T07:00:00Z");
    assert_eq!(input["untilTime"], "2026-11-02T05:01:00Z");
    let mut report = report(window, now, "first", "ok");
    let mut reading = bucket(window.end, "model-a", 12);
    reading["hourStart"] = json!("2026-11-02T05:00:00.000Z");
    report["buckets"] = json!([reading]);
    let result = pool(&window, &zone, name, &[success(report)]).unwrap();
    assert_eq!(result.days.len(), 23);
    assert_eq!(result.days[22], 18);
}

#[test]
fn the_hourly_window_stays_within_the_limits_of_t3() {
    let zone = TimeZone::get("America/Los_Angeles").unwrap();
    let midnight = time::macros::datetime!(2026-11-01 07:00:00 UTC);
    for (elapsed, length, count) in [
        (Duration::ZERO, Duration::SECOND, 1),
        (Duration::hours(1), Duration::hours(1), 1),
        (Duration::minutes(61), Duration::minutes(61), 2),
        (Duration::minutes(24 * 60 + 30), Duration::DAY, 24),
    ] {
        let window = Window::new(UsageRange::Hours, midnight + elapsed, &zone);
        let (since, until) = window.hours.unwrap();
        assert_eq!(since, midnight);
        assert_eq!((until - since, window.count), (length, count), "{elapsed}");
    }
}

#[test]
fn rejects_unknown_contracts_and_unsafe_origins() {
    let frame = json!({"_tag":"Exit","requestId":"1","exit":{
        "_tag":"Success","value":{"contractVersion": 7},
    }});
    assert_eq!(
        decode_reply(&frame.to_string()).err(),
        Some("The T3 server uses a different usage format.")
    );
    for rejected in [
        "http://usage.example.org",
        "https://example.org/ws",
        "https://user:token@example.org",
        "https://example.org/?token=x",
    ] {
        assert!(endpoint(rejected, false).is_err());
    }
    for accepted in [
        "http://127.0.0.1:3773",
        "http://[::1]:3773",
        "https://usage.example.org",
        "http://usage.example.ts.net",
        "http://100.64.0.1:3773",
    ] {
        assert!(endpoint(accepted, false).is_ok());
    }
    assert!(endpoint("http://192.0.2.10:3773", false).is_err());
    assert!(endpoint("http://192.0.2.10:3773", true).is_ok());
    assert!(endpoint("ftp://192.0.2.10", true).is_err());
}
