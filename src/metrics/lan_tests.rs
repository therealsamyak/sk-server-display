use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use super::{
    FeedData, FeedFreshness, ServiceState, StatusCollector, StatusFeed, StatusFeedSpec,
    build_status_feeds,
};
use crate::config::{HostConfig, HostSource, MetricsUrl, StatusConfig};

struct HttpFixture {
    url: String,
    worker: Option<JoinHandle<()>>,
}

impl HttpFixture {
    fn start(reply: impl Fn(&str) -> Option<&'static str> + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            for connection in listener.incoming() {
                let mut stream = connection.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).unwrap() == 0 {
                    break;
                }
                for header in reader.lines() {
                    if header.unwrap().is_empty() {
                        break;
                    }
                }
                let mut parts = request_line.split_whitespace();
                assert_eq!(parts.next(), Some("GET"));
                if let Some(response) = reply(parts.next().unwrap()) {
                    stream.write_all(response.as_bytes()).unwrap();
                }
            }
        });
        Self {
            url,
            worker: Some(worker),
        }
    }
}

impl Drop for HttpFixture {
    fn drop(&mut self) {
        // An empty connection wakes the listener and ends its request loop.
        drop(TcpStream::connect(self.url.trim_start_matches("http://")));
        if let Some(worker) = self.worker.take()
            && let Err(error) = worker.join()
            && !thread::panicking()
        {
            std::panic::resume_unwind(error);
        }
    }
}

fn metrics_url(fixture: &HttpFixture) -> MetricsUrl {
    fixture.url.clone().try_into().unwrap()
}

fn show_btop_of_server(config: &mut StatusConfig) {
    let host = &mut config.hosts.as_mut().unwrap()[1];
    if let HostSource::Glances { show_btop, .. } = &mut host.source {
        *show_btop = true;
    }
}

fn fixture_config(server: &HttpFixture, workstation: &HttpFixture) -> StatusConfig {
    let mut config: StatusConfig = toml::from_str(include_str!("../../config.lan.example.toml"))
        .expect("valid LAN example profile");
    let hosts = config.hosts.as_mut().expect("LAN example hosts");
    assert!(matches!(hosts[0].source, HostSource::Local { .. }));
    for (host, fixture) in hosts[1..].iter_mut().zip([server, workstation]) {
        let HostSource::Glances { url, .. } = &mut host.source else {
            panic!("{host:?}");
        };
        *url = metrics_url(fixture);
    }
    let kuma = config
        .uptime_kuma
        .as_mut()
        .expect("LAN example Kuma config");
    let scrutiny = config
        .scrutiny
        .as_mut()
        .expect("LAN example Scrutiny config");
    kuma.url = metrics_url(server);
    scrutiny.url = metrics_url(server);
    config
}

macro_rules! json_reply {
    ($body:literal) => {
        concat!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", $body)
    };
}

fn metrics_reply(path: &str) -> &'static str {
    match path {
        "/api/4/cpu" => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"total\":25}",
        "/api/4/mem" => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"total\":1024,\"used\":256}",
        "/api/status-page/display" => concat!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            r#"{"publicGroupList":[{"id":1,"name":"Test service","monitorList":[{"id":1,"name":"Test container"}]}]}"#,
        ),
        "/api/status-page/heartbeat/display" => concat!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            r#"{"heartbeatList":{"1":[{"status":1,"time":"2026-01-01 00:00:00"}]}}"#,
        ),
        "/api/summary" => concat!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            r#"{"data":{"summary":{"test-disk":{"device":{"device_name":"sda"}}}}}"#,
        ),
        _ => "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
    }
}

fn workstation_reply(path: &str) -> &'static str {
    match path {
        "/api/4/mem" => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"total\":2048,\"used\":768}",
        _ => metrics_reply(path),
    }
}

/// The feeds that read from the network. Usage reads the home folder of the test user.
fn lan_feeds(config: &StatusConfig) -> Vec<StatusFeedSpec> {
    let mut feeds = build_status_feeds(config).unwrap();
    feeds.retain(|feed| !matches!(feed.collector, StatusCollector::Usage(_)));
    feeds
}

#[test]
fn lan_metrics_stay_live_when_tailnet_is_unavailable() {
    let server = HttpFixture::start(|path| Some(metrics_reply(path)));
    let workstation = HttpFixture::start(|path| Some(workstation_reply(path)));
    let mut config = fixture_config(&server, &workstation);
    let temp = tempfile::tempdir().unwrap();
    config.tailscale.command = temp.path().join("missing-tailscale").display().to_string();
    config.tailscale.show_devices = true;
    config.hosts.as_mut().unwrap().push(HostConfig {
        name: "Remote card".into(),
        source: HostSource::Tailscale {
            device: "example-peer".into(),
        },
    });
    let mut feeds = lan_feeds(&config).into_iter();
    let [local, server, workstation, remote, services, disks, tailnet] =
        std::array::from_fn(|_| {
            let mut feed = StatusFeed::new(feeds.next().unwrap());
            feed.record_feed_poll(feed.spec.collector.collect_status_reading());
            feed
        });

    let [
        FeedData::Host(local),
        FeedData::Host(server),
        FeedData::Host(workstation),
        FeedData::Services(services),
        FeedData::Disks(disks),
    ] = [&local, &server, &workstation, &services, &disks].map(|feed| {
        assert_eq!(feed.feed_freshness(Duration::ZERO).0, FeedFreshness::Live);
        feed.latest_reading().unwrap()
    })
    else {
        panic!("expected local metrics, two Glances hosts, Kuma, and Scrutiny");
    };
    assert!(local.memory_total_bytes.is_some());
    assert_eq!(server.memory_used_bytes, Some(256));
    assert_eq!(workstation.memory_used_bytes, Some(768));
    assert_eq!(services.len(), 1);
    assert_eq!(services[0].state(), ServiceState::Up);
    assert_eq!(disks.len(), 1);
    assert_eq!(disks[0].drives[0].device, "sda");
    assert_eq!(disks[0].capacity_bytes, None);
    for feed in [&remote, &tailnet] {
        assert!(feed.last_poll_error().is_some());
        assert_eq!(
            feed.feed_freshness(feed.policy.offline_after).0,
            FeedFreshness::Offline
        );
    }
}

#[test]
fn lan_profile_rejects_redirects_even_with_a_valid_metrics_body() {
    let fixture = HttpFixture::start(|path| {
        assert_eq!(path, "/api/4/cpu");
        Some(concat!(
            "HTTP/1.1 302 Found\r\nLocation: /redirected\r\nConnection: close\r\n\r\n",
            r#"{"total":25}"#,
        ))
    });
    let feeds = build_status_feeds(&fixture_config(&fixture, &fixture)).unwrap();
    let error = feeds[1].collector.collect_status_reading().unwrap_err();

    assert!(matches!(
        error.downcast_ref::<ureq::Error>(),
        Some(ureq::Error::StatusCode(302))
    ));
}

#[test]
fn lan_host_recovers_after_dropped_connections_without_affecting_other_feeds() {
    let online = Arc::new(AtomicBool::new(false));
    let server = HttpFixture::start(|path| Some(metrics_reply(path)));
    let workstation = HttpFixture::start({
        let online = online.clone();
        move |path| {
            online
                .load(Ordering::Relaxed)
                .then(|| workstation_reply(path))
        }
    });
    let mut feeds = lan_feeds(&fixture_config(&server, &workstation));
    let mut glances = StatusFeed::new(feeds.remove(2));

    glances.record_feed_poll(glances.spec.collector.collect_status_reading());
    assert!(glances.last_poll_error().is_some());
    assert_eq!(
        glances.feed_freshness(glances.policy.offline_after).0,
        FeedFreshness::Offline
    );
    for feed in feeds {
        let reading = feed.collector.collect_status_reading();
        assert!(reading.is_ok(), "{} failed: {reading:?}", feed.title);
    }

    online.store(true, Ordering::Relaxed);
    glances.record_feed_poll(glances.spec.collector.collect_status_reading());

    assert!(glances.last_poll_error().is_none());
    assert_eq!(
        glances.feed_freshness(glances.policy.offline_after).0,
        FeedFreshness::Live
    );
    let Some(FeedData::Host(host)) = glances.latest_reading() else {
        panic!("expected a Glances reading after recovery");
    };
    assert_eq!(host.memory_used_bytes, Some(768));
}

#[test]
fn glances_requests_processes_only_while_btop_is_open() {
    let process_requests = Arc::new(AtomicUsize::new(0));
    let fixture = HttpFixture::start({
        let process_requests = process_requests.clone();
        move |path| {
            if path == "/api/4/processlist/top/16" {
                process_requests.fetch_add(1, Ordering::Relaxed);
                return Some(concat!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
                    r#"[{"pid":42,"name":"example","cpu_percent":3}]"#,
                ));
            }
            Some(metrics_reply(path))
        }
    });
    let mut config = fixture_config(&fixture, &fixture);
    let feeds = build_status_feeds(&config).unwrap();
    let first = feeds[1].collector.collect_status_reading().unwrap();
    assert!(matches!(first, FeedData::Host(host) if host.processes.is_empty()));
    assert_eq!(process_requests.load(Ordering::Relaxed), 0);

    show_btop_of_server(&mut config);
    let feeds = build_status_feeds(&config).unwrap();
    let collector = &feeds[1].collector;
    let worker = collector.clone();
    worker.collect_status_reading().unwrap();
    assert_eq!(process_requests.load(Ordering::Relaxed), 0);
    let watch = collector.watch_processes().unwrap();
    let second = worker.collect_status_reading().unwrap();
    drop(watch);
    worker.collect_status_reading().unwrap();
    assert!(matches!(second, FeedData::Host(host) if host.processes[0].pid == 42));
    assert_eq!(process_requests.load(Ordering::Relaxed), 1);
}

#[test]
fn glances_reads_cores_on_demand_and_slow_readings_once() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let online = Arc::new(AtomicBool::new(true));
    let fixture = HttpFixture::start({
        let (paths, online) = (paths.clone(), online.clone());
        move |path| {
            if !online.load(Ordering::Relaxed) {
                return None;
            }
            paths.lock().unwrap().push(path.to_owned());
            Some(match path {
                "/api/4/uptime" => json_reply!(r#""1 day, 0:00:00""#),
                "/api/4/fs" => json_reply!(r#"[{"size":8192,"used":2048}]"#),
                "/api/4/percpu" => json_reply!(r#"[{"cpu_number":0,"total":42}]"#),
                _ => metrics_reply(path),
            })
        }
    });
    let feeds = build_status_feeds(&fixture_config(&fixture, &fixture)).unwrap();
    let collector = &feeds[1].collector;
    let poll = || {
        paths.lock().unwrap().clear();
        let FeedData::Host(host) = collector.clone().collect_status_reading().unwrap() else {
            panic!("expected host metrics");
        };
        assert_eq!(host.disk_used_bytes, Some(2048));
        assert!((86_400..86_460).contains(&host.uptime_seconds.unwrap()));
        let mut plugins = std::mem::take(&mut *paths.lock().unwrap());
        plugins.sort();
        (plugins.join(" ").replace("/api/4/", ""), host.core_percents)
    };
    const STEADY: &str = "cpu load mem network sensors";
    assert_eq!(poll().0, "cpu fs load mem network sensors uptime");
    assert_eq!(poll(), (STEADY.into(), Vec::new()));
    let cores = collector.core_watch().unwrap().subscribe();
    let with_cores = "cpu load mem network percpu sensors";
    assert_eq!(poll(), (with_cores.into(), vec![42.0]));
    drop(cores);
    assert_eq!(poll(), (STEADY.into(), Vec::new()));
    // The host can restart while it does not answer.
    online.store(false, Ordering::Relaxed);
    assert!(collector.collect_status_reading().is_err());
    online.store(true, Ordering::Relaxed);
    assert_eq!(poll().0, "cpu fs load mem network sensors uptime");
}

#[test]
fn glances_v5_negotiates_once_and_reads_wrapped_plugins_and_processes() {
    let probes = Arc::new(AtomicUsize::new(0));
    let fixture = HttpFixture::start({
        let probes = probes.clone();
        move |path| {
            Some(match path {
                "/api/4/cpu" => {
                    probes.fetch_add(1, Ordering::Relaxed);
                    metrics_reply("/missing")
                }
                "/api/5/cpu" => metrics_reply("/api/4/cpu"),
                "/api/5/mem" => metrics_reply("/api/4/mem"),
                "/api/5/uptime" => json_reply!(r#"{"seconds":87342}"#),
                "/api/5/percpu" => json_reply!(r#"{"data":[{"cpu_number":0,"total":42}]}"#),
                "/api/5/fs" => json_reply!(r#"{"data":[{"size":8192,"used":2048}]}"#),
                "/api/5/network" => json_reply!(
                    r#"{"data":[{"interface_name":"eth0","bytes_recv_cumul":42,"bytes_sent_cumul":10,"bytes_recv":12.5,"bytes_sent":2}]}"#
                ),
                "/api/5/processlist/top/16" => json_reply!(
                    r#"[{"pid":42,"name":"example","cpu_percent":4,"memory_info":{"rss":1024}}]"#
                ),
                _ => metrics_reply("/missing"),
            })
        }
    });
    let mut config = fixture_config(&fixture, &fixture);
    show_btop_of_server(&mut config);
    let feeds = build_status_feeds(&config).unwrap();
    let _processes = feeds[1].collector.watch_processes().unwrap();
    let _cores = feeds[1].collector.core_watch().unwrap().subscribe();
    for _ in 0..2 {
        let FeedData::Host(host) = feeds[1].collector.clone().collect_status_reading().unwrap()
        else {
            panic!("missing v5 host")
        };
        assert_eq!(host.uptime_seconds, Some(87342));
        assert_eq!(host.disk_used_bytes, Some(2048));
        assert_eq!(host.core_percents, [42.0]);
        assert_eq!(host.network_receive_rate, Some(12.5));
        assert_eq!(host.processes[0].memory_bytes, 1024);
    }
    assert_eq!(probes.load(Ordering::Relaxed), 1);
}

#[test]
fn disks_show_used_space_and_stay_live_when_glances_fails() {
    const SUMMARY: &str = concat!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
        r#"{"data":{"summary":{"a":{"device":{"device_name":"sda","capacity":9000,"device_status":0}}}}}"#,
    );
    let scrutiny = HttpFixture::start(|_| Some(SUMMARY));
    let online = Arc::new(AtomicBool::new(false));
    let glances = HttpFixture::start({
        let online = online.clone();
        move |path| {
            online.load(Ordering::Relaxed).then(|| match path {
                "/api/5/cpu" => metrics_reply("/api/4/cpu"),
                "/api/5/fs" => concat!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
                    r#"{"data":[{"device_name":"/dev/sda1","mnt_point":"/","size":8192,"used":2048}]}"#,
                ),
                _ => metrics_reply("/missing"),
            })
        }
    });
    let mut config = fixture_config(&scrutiny, &scrutiny);
    config.scrutiny.as_mut().unwrap().glances_url = Some(metrics_url(&glances));
    let feed = lan_feeds(&config)
        .into_iter()
        .find(|feed| feed.title == "Disks")
        .unwrap();
    let read_sizes = || {
        let FeedData::Disks(disks) = feed.collector.collect_status_reading().unwrap() else {
            panic!("expected disks");
        };
        (disks[0].used_bytes, disks[0].capacity_bytes)
    };
    assert_eq!(read_sizes(), (None, Some(9000)));
    online.store(true, Ordering::Relaxed);
    assert_eq!(read_sizes(), (Some(2048), Some(8192)));
}
