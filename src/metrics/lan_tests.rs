//! Polls of the metrics servers over HTTP.

use std::{
    io::{BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

use super::{
    FeedData, FeedFreshness, HostDetail, HostMetrics, ServiceState, StatusCollector, StatusFeed,
    build_status_feeds, collector::ReadingRequest,
};
use crate::config::StatusConfig;

const OK: &str = "200 OK";

struct Replies {
    status: &'static str,
    /// Bodies by path. Other paths give 404.
    bodies: Vec<(&'static str, &'static str)>,
    /// `false` drops each connection.
    online: bool,
    requests: Vec<String>,
}

struct MetricsFixture {
    url: String,
    replies: Arc<Mutex<Replies>>,
    worker: Option<JoinHandle<()>>,
}

impl MetricsFixture {
    fn start(bodies: &[(&'static str, &'static str)]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let replies = Arc::new(Mutex::new(Replies {
            status: OK,
            bodies: bodies.to_vec(),
            online: true,
            requests: Vec::new(),
        }));
        let worker = thread::spawn({
            let replies = replies.clone();
            move || while answer(listener.accept().unwrap().0, &replies) {}
        });
        Self {
            url,
            replies,
            worker: Some(worker),
        }
    }

    fn set_online(&self, online: bool) {
        self.replies.lock().unwrap().online = online;
    }

    /// Paths of the requests since the last call, sorted.
    fn take_requests(&self) -> String {
        let mut requests = std::mem::take(&mut self.replies.lock().unwrap().requests);
        requests.sort();
        requests.join(" ")
    }
}

/// Answers one request. An empty connection ends the fixture.
fn answer(mut stream: TcpStream, replies: &Mutex<Replies>) -> bool {
    let limit = Some(Duration::from_secs(2));
    stream.set_read_timeout(limit).unwrap();
    let mut request = BufReader::new(&stream).lines().map(Result::unwrap);
    let Some(first) = request.next() else {
        return false;
    };
    assert!(request.any(|header| header.is_empty()));
    let path = first.split_whitespace().nth(1).unwrap().to_owned();
    let mut replies = replies.lock().unwrap();
    if replies.online {
        let body = replies.bodies.iter().find(|(known, _)| *known == path);
        let (status, body) =
            body.map_or(("404 Not Found", ""), |(_, body)| (replies.status, *body));
        let reply = format!(
            "HTTP/1.1 {status}\r\nLocation: /redirected\r\nConnection: close\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
        let plugin = path
            .rsplit_once("/api/")
            .map_or(&*path, |(_, plugin)| plugin);
        replies.requests.push(plugin.into());
    }
    true
}

impl Drop for MetricsFixture {
    fn drop(&mut self) {
        drop(TcpStream::connect(self.url.trim_start_matches("http://")));
        if let Some(Err(error)) = self.worker.take().map(JoinHandle::join)
            && !thread::panicking()
        {
            std::panic::resume_unwind(error);
        }
    }
}

/// Feeds that read from the network. Usage reads the home folder of the test user.
fn lan_feeds(config: &str) -> Vec<StatusFeed> {
    let config: StatusConfig = toml::from_str(config).unwrap();
    let specs = build_status_feeds(&config).unwrap().into_iter();
    specs
        .filter(|spec| !matches!(spec.collector, StatusCollector::Usage(_)))
        .map(StatusFeed::new)
        .collect()
}

fn glances_feed(server: &MetricsFixture) -> StatusFeed {
    let config = format!(
        "direct_metrics_http = true\n\
         [[host]]\nname = 'Server'\nsource = 'glances'\nurl = '{}'\nshow_btop = true",
        server.url
    );
    lan_feeds(&config).remove(0)
}

fn poll(feed: &mut StatusFeed) -> FeedFreshness {
    let request = ReadingRequest {
        host_detail: feed.host_detail(),
        ..ReadingRequest::default()
    };
    let result = feed.spec.collector.read(&feed.state, request);
    feed.record_feed_poll(result);
    feed.feed_freshness().0
}

fn host_metrics(feed: &StatusFeed) -> &HostMetrics {
    let Some(FeedData::Host(host)) = feed.latest_reading() else {
        panic!("expected host metrics, not {:?}", feed.last_poll_error());
    };
    host
}

#[test]
fn lan_metrics_stay_live_when_the_tailnet_is_unavailable() {
    let server = MetricsFixture::start(&[
        ("/api/4/cpu", r#"{"total":25}"#),
        ("/api/4/mem", r#"{"total":1024,"used":256}"#),
        (
            "/api/status-page/display",
            r#"{"publicGroupList":[{"id":1,"name":"Test service","monitorList":[{"id":1,"name":"Test container"}]}]}"#,
        ),
        (
            "/api/status-page/heartbeat/display",
            r#"{"heartbeatList":{"1":[{"status":1,"time":"2026-01-01 00:00:00"}]}}"#,
        ),
        (
            "/api/summary",
            r#"{"data":{"summary":{"test-disk":{"device":{"device_name":"sda"}}}}}"#,
        ),
    ]);
    let mut config = include_str!("../../config.lan.example.toml").replace("\r\n", "\n");
    for url in [
        "http://192.0.2.10:61208",
        "http://192.0.2.20:61208",
        "http://192.0.2.10:3001",
        "http://192.0.2.10:8080",
    ] {
        assert!(config.contains(url), "{url}");
        config = config.replace(url, &server.url);
    }
    let mut feeds = lan_feeds(&config);
    let missing = "[[host]]\nname = 'Remote'\nsource = 'tailscale'\ndevice = 'peer'\n\
        [tailscale]\nshow_devices = true\ncommand = 'server-status-display-no-tailscale'";
    feeds.extend(lan_feeds(missing));
    for feed in &mut feeds {
        let is_tailnet = feed.spec.source == "Tailscale";
        assert_eq!(
            poll(feed) == FeedFreshness::Live,
            !is_tailnet,
            "{}",
            feed.spec.title
        );
        assert_eq!(feed.last_poll_error().is_some(), is_tailnet);
    }
    assert!(host_metrics(&feeds[0]).memory_total_bytes.is_some());
    for feed in &feeds[1..3] {
        assert_eq!(host_metrics(feed).memory_used_bytes, Some(256));
    }
    let Some(FeedData::Services(services)) = feeds[3].latest_reading() else {
        panic!("expected services");
    };
    assert_eq!(services[0].state(), ServiceState::Up);
    let Some(FeedData::Disks(disks)) = feeds[4].latest_reading() else {
        panic!("expected disks");
    };
    assert_eq!(disks[0].drives[0].device, "sda");
}

#[test]
fn direct_metrics_reject_redirects_even_with_a_valid_body() {
    let server = MetricsFixture::start(&[("/api/4/cpu", r#"{"total":25}"#)]);
    server.replies.lock().unwrap().status = "302 Found";
    let mut feed = glances_feed(&server);
    poll(&mut feed);
    let error = feed.last_poll_error().unwrap();
    assert!(error.starts_with("Glances request failed: cpu"), "{error}");
    assert!(error.contains("302"), "{error}");
    assert_eq!(server.take_requests(), "4/cpu");
}

/// Both API versions read the cores and processes only for an open view, and the
/// disk and uptime only once a minute.
#[test]
fn glances_reads_details_on_demand_in_both_api_versions() {
    let v4 = MetricsFixture::start(&[
        ("/api/4/cpu", r#"{"total":25}"#),
        ("/api/4/mem", r#"{"total":1024,"used":256}"#),
        ("/api/4/load", r#"{"min1":1.5}"#),
        ("/api/4/uptime", r#""1 day, 0:00:00""#),
        ("/api/4/fs", r#"[{"size":8192,"used":2048}]"#),
        (
            "/api/4/percpu",
            r#"[{"cpu_number":1,"total":7},{"cpu_number":0,"total":42}]"#,
        ),
        (
            "/api/4/processlist/top/16",
            r#"[{"pid":42,"name":"example","cpu_percent":3}]"#,
        ),
    ]);
    let v5 = MetricsFixture::start(&[
        ("/api/5/cpu", r#"{"total":25}"#),
        ("/api/5/mem", r#"{"total":1024,"used":256}"#),
        ("/api/5/load", r#"{"min1":1.5}"#),
        ("/api/5/uptime", r#"{"seconds":86400}"#),
        ("/api/5/fs", r#"{"data":[{"size":8192,"used":2048}]}"#),
        (
            "/api/5/percpu",
            r#"{"data":[{"cpu_number":0,"total":42},{"cpu_number":1,"total":7}]}"#,
        ),
        (
            "/api/5/processlist/top/16",
            r#"[{"pid":42,"name":"example","cpu_percent":3}]"#,
        ),
    ]);
    for (server, version, probe) in [(&v4, "4", ""), (&v5, "5", "4/cpu ")] {
        let mut feed = glances_feed(server);
        let mut poll = |detail| {
            let guard = feed.watch_host_detail(detail);
            assert_eq!(
                poll(&mut feed),
                FeedFreshness::Live,
                "{:?}",
                feed.last_poll_error()
            );
            drop(guard);
            let host = host_metrics(&feed);
            assert_eq!(host.disk_used_bytes, Some(2048));
            assert_eq!(host.load_1m, Some(1.5));
            assert!((86_400..86_460).contains(&host.uptime_seconds.unwrap()));
            let processes = host.processes.iter().map(|process| process.pid).collect();
            (
                server.take_requests(),
                host.core_percents.clone(),
                processes,
            )
        };
        let paths = |plugins: &str| {
            let paths = plugins
                .split(' ')
                .map(|plugin| format!("{version}/{plugin}"));
            paths.collect::<Vec<_>>().join(" ")
        };
        let first = paths("cpu fs load mem network sensors uptime");
        assert_eq!(
            poll(HostDetail::Summary),
            (format!("{probe}{first}"), vec![], vec![])
        );
        for (detail, plugins, cores, processes) in [
            (
                HostDetail::Summary,
                "cpu load mem network sensors",
                vec![],
                vec![],
            ),
            (
                HostDetail::Cores,
                "cpu load mem network percpu sensors",
                vec![42., 7.],
                vec![],
            ),
            (
                HostDetail::Processes,
                "cpu load mem network percpu processlist/top/16 sensors",
                vec![42., 7.],
                vec![42],
            ),
            (
                HostDetail::Summary,
                "cpu load mem network sensors",
                vec![],
                vec![],
            ),
        ] {
            assert_eq!(poll(detail), (paths(plugins), cores, processes));
        }
        // The host can restart while it does not answer.
        server.set_online(false);
        let request = ReadingRequest::default();
        assert!(feed.spec.collector.read(&feed.state, request).is_err());
        server.set_online(true);
        assert!(feed.spec.collector.read(&feed.state, request).is_ok());
        assert_eq!(server.take_requests(), first);
    }
}

#[test]
fn disks_show_used_space_and_stay_live_when_glances_fails() {
    let disk = r#"{"device_name":"sda","capacity":9000,"device_status":0}"#;
    let summary = format!(r#"{{"data":{{"summary":{{"a":{{"device":{disk}}}}}}}}}"#);
    let scrutiny = MetricsFixture::start(&[("/api/summary", summary.leak())]);
    let glances = MetricsFixture::start(&[
        ("/api/5/cpu", r#"{"total":25}"#),
        (
            "/api/5/fs",
            r#"{"data":[{"device_name":"/dev/sda1","size":8192,"used":2048}]}"#,
        ),
    ]);

    let [url, glances_url] = [&scrutiny.url, &glances.url];
    let config = format!("[scrutiny]\nurl = '{url}'\nglances_url = '{glances_url}'");
    let mut feed = lan_feeds(&config).remove(1);
    for (online, sizes) in [
        (false, (None, Some(9000))),
        (true, (Some(2048), Some(8192))),
    ] {
        glances.set_online(online);
        assert_eq!(poll(&mut feed), FeedFreshness::Live);
        let Some(FeedData::Disks(disks)) = feed.latest_reading() else {
            panic!("expected disks");
        };
        assert_eq!((disks[0].used_bytes, disks[0].capacity_bytes), sizes);
    }
}
