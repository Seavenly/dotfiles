use super::Client;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(3);

pub(super) fn server() -> (Client, TcpListener) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    (
        Client::with_token(&origin, &"a".repeat(64)).unwrap(),
        listener,
    )
}

pub(super) fn receive(listener: &TcpListener, request: &str, expected: Option<&str>) -> TcpStream {
    let deadline = Instant::now() + TIMEOUT;
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("Expected {request}: {error}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
    assert_eq!(lines.next().unwrap(), format!("{request} HTTP/1.1"));
    let headers: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
    let condition = headers.iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("If-None-Match")
            .then(|| value.trim())
    });
    assert_eq!(condition, expected, "{request}");
    stream
}

pub(super) fn respond(mut stream: TcpStream, status: &str, tag: Option<&str>, body: &str) {
    let etag = tag.map_or(String::new(), |value| format!("ETag: {value}\r\n"));
    write!(stream, "HTTP/1.0 {status}\r\n{etag}\r\n{body}").unwrap();
}

#[test]
fn review_timer_revalidates_but_an_explicit_refresh_replaces_the_baseline() {
    use crate::review::{Action, Update, Worker};
    let (client, listener) = server();
    let worker = Worker::start(client.clone(), vec![client], || {}).unwrap();
    let get = |tag| receive(&listener, "GET /v1/review", tag);
    let first = r#"{"repositories":[],"pulls":[],"registry":[],"errors":[],"refreshing":false}"#;
    let second = first.replace("false", "true");
    let tag = Some("\"review\"");
    worker
        .send(Action::Watch(Some(Duration::from_millis(5))))
        .unwrap();
    respond(get(None), "200 OK", tag, first);
    let pending = get(tag);
    worker.send(Action::Refresh).unwrap();
    respond(pending, "304 Not Modified", tag, "");
    respond(
        receive(&listener, "POST /v1/review/refresh", None),
        "200 OK",
        None,
        &second,
    );
    respond(get(None), "200 OK", tag, first);
    // Receipt of the next request proves the last result has been processed.
    let pending = get(tag);
    worker.send(Action::Watch(None)).unwrap();
    respond(pending, "304 Not Modified", tag, "");
    let changes: Vec<_> = worker
        .updates()
        .map(|update| match update {
            Update::Feed(Ok(feed)) => feed.refreshing,
            _ => panic!("Unexpected Review result"),
        })
        .collect();
    assert_eq!(changes, [false, true, false]);
}

#[test]
fn today_timer_keeps_its_day_and_explicit_reads_always_complete() {
    let (client, listener) = server();
    let worker = crate::today::Worker::start(client, || {}, Duration::from_millis(5)).unwrap();
    let get = |tag| receive(&listener, "GET /v1/today", tag);
    let body = r#"{"configured":false,"today":"2026-12-12","day":"2026-12-12","days":[]}"#;
    let tag = Some("\"brief\"");
    worker.read(1, None).unwrap();
    respond(get(None), "200 OK", tag, body);
    let pending = get(tag);
    worker.read(2, None).unwrap();
    respond(pending, "304 Not Modified", tag, "");
    respond(get(None), "200 OK", tag, body);
    let pending = get(tag);
    worker.read(3, Some("2026-12-11".into())).unwrap();
    respond(pending, "304 Not Modified", tag, "");
    let day = |tag| receive(&listener, "GET /v1/today?date=2026-12-11", tag);
    let older = body.replace("2026-12-12", "2026-12-11");
    respond(day(None), "200 OK", Some("\"older\""), &older);
    let pending = day(Some("\"older\""));
    worker.hide();
    respond(pending, "304 Not Modified", Some("\"older\""), "");
    let changes: Vec<_> = worker
        .updates()
        .map(|update| (update.request, update.result.unwrap().day))
        .collect();
    assert_eq!(
        changes,
        [
            (1, "2026-12-12".into()),
            (2, "2026-12-12".into()),
            (3, "2026-12-11".into())
        ]
    );
}

#[test]
fn attention_revalidates_only_successfully_decoded_snapshots() {
    let (client, listener) = server();
    let body = r#"{"questions":[],"waits":[],"reports":[]}"#;
    let mut validator = super::SnapshotValidator::default();
    let mut poll = |expected, status: &str, tag: Option<&str>, body: &str| {
        std::thread::scope(|scope| {
            let read = scope.spawn(|| client.poll_attention(TIMEOUT, &mut validator));
            respond(
                receive(&listener, "GET /v1/attention?scope=live", expected),
                status,
                tag,
                body,
            );
            read.join().unwrap()
        })
    };
    let tag = Some("\"first\"");
    // An old host supplies no validator. A new host can start sending one at any time.
    assert!(poll(None, "200 OK", None, body).unwrap().is_some());
    assert!(poll(None, "200 OK", tag, body).unwrap().is_some());
    assert!(poll(tag, "304 Not Modified", tag, "").unwrap().is_none());
    assert!(poll(tag, "304 Not Modified", tag, "").unwrap().is_none());
    // An unmatched 304, broken JSON or failed request forces a full retry.
    assert!(poll(tag, "304 Not Modified", Some("\"other\""), "").is_err());
    assert!(poll(None, "304 Not Modified", tag, "").is_err());
    assert!(poll(None, "200 OK", tag, "{").is_err());
    assert!(poll(None, "200 OK", tag, body).unwrap().is_some());
    let failure = poll(tag, "503 Unavailable", None, "").unwrap_err();
    assert!(matches!(
        failure.downcast_ref::<ureq::Error>(),
        Some(ureq::Error::StatusCode(503))
    ));
    assert!(poll(None, "200 OK", tag, body).unwrap().is_some());
    assert!(poll(tag, "200 OK", None, body).unwrap().is_some());
    assert!(poll(None, "200 OK", None, body).unwrap().is_some());
}

#[test]
fn gzip_limits_apply_to_decoded_bytes() {
    // gzip of a JSON string containing 2048 x's.
    const DATA: &[u8] = &[
        31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 83, 170, 24, 5, 163, 96, 20, 140, 130, 81, 48, 10, 70,
        193, 136, 3, 74, 0, 82, 32, 114, 156, 2, 8, 0, 0,
    ];
    let (client, listener) = server();
    let read = |limit| {
        std::thread::scope(|scope| {
            let request = scope.spawn(|| {
                let response = client.workspace_request("/v1/today").call().unwrap();
                super::decode::<String>(response, limit)
            });
            let mut stream = receive(&listener, "GET /v1/today", None);
            write!(
                stream,
                "HTTP/1.0 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                DATA.len()
            )
            .unwrap();
            stream.write_all(DATA).unwrap();
            request.join().unwrap()
        })
    };
    assert_eq!(read(2050).unwrap(), "x".repeat(2048));
    assert!(read(512).is_err());
}

#[test]
fn a_fast_archive_waits_for_its_live_revision_to_reach_the_ui() {
    let (client, listener) = server();
    let (wake, pulses) = std::sync::mpsc::channel();
    let worker = super::Worker::with_client(
        client,
        move || {
            let _ = wake.send(());
        },
        |_| {},
    )
    .unwrap();
    let pending = receive(&listener, "GET /v1/attention?scope=live", None);
    // Simulate the UI's first poll. The two worker replies both arrive
    // between reading live attention and collecting the archive.
    assert!(worker.take_update().is_none());
    respond(
        pending,
        "200 OK",
        None,
        r#"{"questions":[],"waits":[],"reports":[],"archive_version":"new"}"#,
    );
    respond(
        receive(
            &listener,
            "GET /v1/archive?version=new&format=pages-v1",
            None,
        ),
        "200 OK",
        None,
        r#"{"version":"new","agents":[],"waits":{}}"#,
    );
    pulses.recv_timeout(TIMEOUT).unwrap();
    pulses.recv_timeout(TIMEOUT).unwrap();
    assert!(worker.take_archive_for(None).is_none());
    assert!(worker.take_archive_for(Some("old")).is_none());
    let live = worker.take_update().unwrap().unwrap();
    let current = live.archive_version.as_deref();
    let archived = worker
        .take_archive_for(current)
        .expect("new archive was lost before the UI saw its live revision");
    assert_eq!(archived.version, "new");
    assert!(archived.result.is_ok());
    assert!(worker.take_archive_for(current).is_none());
}

#[test]
fn resume_revalidates_attention_once_even_when_a_read_is_in_flight() {
    let (client, listener) = server();
    let worker = super::Worker::with_client(client, || {}, |_| {}).unwrap();
    let pending = receive(&listener, "GET /v1/attention?scope=live", None);
    worker.resume_attention();
    worker.resume_attention();
    let tag = Some("\"resume\"");
    let start = Instant::now();
    respond(
        pending,
        "200 OK",
        tag,
        r#"{"questions":[],"waits":[],"reports":[]}"#,
    );
    let resumed = receive(&listener, "GET /v1/attention?scope=live", tag);
    assert!(start.elapsed() < Duration::from_millis(800));
    respond(resumed, "304 Not Modified", tag, "");
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
