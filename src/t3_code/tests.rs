use super::*;
use serde_json::Value;

fn test_browser() -> (
    Browser,
    async_channel::Receiver<T3ScreenEvent>,
    mpsc::Receiver<Vec<u8>>,
) {
    let (commands, sent) = mpsc::channel();
    let (events, received) = async_channel::unbounded();
    let (replies, _) = std::io::pipe().unwrap();
    let mut page = Page::new(commands, 1.5);
    page.tab = Tab::Loading {
        session: "tab session".to_owned(),
    };
    let browser = Browser {
        page: Arc::new(Mutex::new(page)),
        replies: BufReader::new(replies),
        events,
        started: Instant::now(),
        tab_id: "top".to_owned(),
        top_context: None,
        document: Document::Loading,
    };
    (browser, received, sent)
}

fn chrome_sends(browser: &mut Browser, event: &Value) {
    let event = serde_json::from_slice(event.to_string().as_bytes()).unwrap();
    browser.handle_event(event).unwrap();
}

fn sent_commands(sent: &mpsc::Receiver<Vec<u8>>) -> Vec<Value> {
    sent.try_iter()
        .map(|command| serde_json::from_slice(&command).unwrap())
        .collect()
}

#[test]
fn only_web_and_mail_links_open() {
    for (link, opens) in [
        ("https://example.com/", true),
        ("mailto:someone@example.com", true),
        ("file:///etc/passwd", false),
        ("not a link", false),
    ] {
        assert_eq!(web_link(link).is_some(), opens, "{link}");
    }
}

#[test]
fn repeated_frames_are_acknowledged_without_redrawing() {
    let (mut browser, events, sent) = test_browser();
    browser.document = Document::Shown(String::new());
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0]))
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let frame = json!({
        "method": "Page.screencastFrame",
        "params": {"sessionId": 2, "data": BASE64_STANDARD.encode(jpeg.get_ref())},
        "sessionId": "tab session",
    });
    chrome_sends(&mut browser, &frame);
    let Ok(T3ScreenEvent::Changed(T3ScreenState::Live(image))) = events.try_recv() else {
        panic!("no frame");
    };
    let pixel = &image.as_bytes(0).unwrap()[..4];
    assert!(pixel[0] < 10 && pixel[2] > 245 && pixel[3] == 255, "BGRA");
    chrome_sends(&mut browser, &frame);
    assert!(events.is_empty());
    // A new document has no use for a late frame of the last one.
    chrome_sends(
        &mut browser,
        &json!({"method": "Page.frameNavigated", "params": {"frame": {}}}),
    );
    assert!(matches!(
        events.try_recv(),
        Ok(T3ScreenEvent::Changed(T3ScreenState::Loading))
    ));
    chrome_sends(&mut browser, &frame);
    assert!(events.is_empty());
    let acknowledged = json!({"sessionId": 2});
    let commands = sent_commands(&sent);
    let count = commands
        .iter()
        .filter(|it| it["method"] == "Page.screencastFrameAck" && it["params"] == acknowledged)
        .count();
    assert_eq!(count, 3);
}

#[test]
fn embedded_pages_cannot_open_links_or_change_the_clipboard() {
    let (mut browser, received, _sent) = test_browser();
    for (id, frame, default) in [(7, "top", true), (8, "top", false), (9, "embedded", true)] {
        let context = json!({"id": id, "auxData": {"frameId": frame, "isDefault": default}});
        chrome_sends(
            &mut browser,
            &json!({"method": "Runtime.executionContextCreated", "params": {"context": context}}),
        );
    }
    let mut report = |context: i64, payload: Value| {
        let params = json!({
            "name": "tellStatusDisplay",
            "executionContextId": context,
            "payload": payload.to_string(),
        });
        chrome_sends(
            &mut browser,
            &json!({"method": "Runtime.bindingCalled", "params": params}),
        );
        let usable = matches!(browser.document, Document::Usable);
        (received.try_recv().is_ok(), usable)
    };
    for payload in [
        json!({"kind": "open", "value": "https://example.com/"}),
        json!({"kind": "copy", "value": "text"}),
    ] {
        assert_eq!(report(9, payload.clone()), (false, false));
        assert_eq!(report(7, payload), (true, false));
    }
    let cursor = json!({"kind": "cursor", "value": "pointer"});
    assert_eq!(report(9, cursor), (true, false));
    assert_eq!(report(9, json!("not a report")), (false, false));
    assert_eq!(report(9, json!({"kind": "usable"})), (false, false));
    assert_eq!(report(7, json!({"kind": "usable"})), (false, true));
}

#[test]
fn page_streams_only_while_live_and_shown() {
    let (browser, events, sent) = test_browser();
    let screen = T3Screen {
        page: browser.page,
        events: browser.events,
    };
    let methods = || -> Vec<String> {
        let commands = sent_commands(&sent);
        assert!(commands.iter().all(|it| it["sessionId"] == "tab session"));
        commands
            .iter()
            .map(|it| it["method"].as_str().unwrap().to_owned())
            .collect()
    };
    screen.resize((801, 600));
    screen.hide();
    methods();
    screen.pause_hidden_page();
    assert!(methods().is_empty(), "do not pause the sign-in");
    lock_page(&screen.page).change_document(Some("http://127.0.0.1:1"));
    assert_eq!(methods(), ["Page.stopScreencast"]);
    screen.pause_hidden_page();
    screen.pause_hidden_page();
    assert_eq!(methods(), ["Page.setWebLifecycleState"]);
    screen.show();
    let commands = sent_commands(&sent);
    let expected = [
        ("Page.setWebLifecycleState", json!({"state": "active"})),
        ("Page.bringToFront", Value::Null),
        (
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled": true}),
        ),
        ("Page.stopScreencast", Value::Null),
        (
            "Page.startScreencast",
            json!({"format": "jpeg", "quality": 92, "maxWidth": 1202, "maxHeight": 900}),
        ),
    ];
    for (command, (method, params)) in commands.iter().zip(&expected) {
        assert_eq!(
            (&command["method"], &command["params"]),
            (&json!(method), params)
        );
    }
    assert_eq!(commands.len(), expected.len());
    // The server of this address does not run.
    assert!(matches!(
        events.recv_blocking(),
        Ok(T3ScreenEvent::ServerGone)
    ));
}
