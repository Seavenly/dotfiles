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

fn next_request(
    listener: &TcpListener,
    timeout: Duration,
) -> Option<(TcpStream, String, Vec<String>)> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            Err(error) => panic!("HQ fixture failed: {error}"),
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
        let first = lines.next().unwrap();
        let headers: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
        // Some development hosts probe every new listener. Ignore only an
        // anonymous root probe. An authenticated request to any path counts.
        if first == "GET / HTTP/1.1"
            && !headers.iter().any(|line| {
                line.split_once(':')
                    .is_some_and(|(key, _)| key.eq_ignore_ascii_case("Authorization"))
            })
        {
            respond(stream, "404 Not Found", None, "");
            continue;
        }
        return Some((stream, first, headers));
    }
    None
}

#[test]
fn anonymous_root_probe_does_not_count_as_an_hq_poll() {
    let (_, listener) = server();
    let mut probe = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    probe
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .write_all(b"GET / HTTP/1.1\r\nAuthorization: Bearer fixture\r\n\r\n")
        .unwrap();
    let (stream, _, _) = next_request(&listener, TIMEOUT).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), client.local_addr().unwrap());
}

pub(super) fn receive(listener: &TcpListener, request: &str, expected: Option<&str>) -> TcpStream {
    let (stream, first, headers) =
        next_request(listener, TIMEOUT).unwrap_or_else(|| panic!("Expected {request}"));
    assert_eq!(first, format!("{request} HTTP/1.1"));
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
    // Moving between the sidebar and Review changes frequency, not the feed.
    worker
        .send(Action::Watch(Some(Duration::from_millis(15))))
        .unwrap();
    respond(pending, "304 Not Modified", tag, "");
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
    let brief = worker
        .engineering(serde_json::json!({"action":"read"}))
        .unwrap();
    respond(pending, "304 Not Modified", tag, "");
    respond(
        receive(&listener, "POST /v1/today/engineering", None),
        "200 OK",
        None,
        r#"{"run":"","running":false,"message":"","edition":0,"caption":"","theme":"","intro":"","stories":[],"older":0,"newer":0}"#,
    );
    let pending = get(tag);
    brief.blocking_recv().unwrap().unwrap();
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
    worker.retry_attention("");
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
    assert!(next_request(&listener, Duration::from_millis(60)).is_none());
}

#[test]
fn repeated_outages_slow_attention_but_resume_still_wakes_it() {
    let (client, listener) = server();
    let worker = super::Worker::with_client(client, || {}, |_| {}).unwrap();
    let path = "GET /v1/attention?scope=live";
    let unavailable = "503 Service Unavailable";
    respond(receive(&listener, path, None), unavailable, None, "{}");
    let second = receive(&listener, path, None);
    let start = Instant::now();
    respond(second, unavailable, None, "{}");
    // Measure the interval directly. A thread waking late from a fixed
    // sleep can otherwise mistake a legitimate backoff for an early poll.
    let third = receive(&listener, path, None);
    assert!(
        start.elapsed() >= Duration::from_secs(2),
        "HQ retried too early"
    );
    respond(third, unavailable, None, "{}");
    // The next automatic delay is four seconds, beyond receive's deadline.
    worker.resume_attention();
    let tag = Some("\"recovered\"");
    respond(
        receive(&listener, path, None),
        "200 OK",
        tag,
        r#"{"questions":[],"waits":[],"reports":[]}"#,
    );
    respond(receive(&listener, path, tag), "304 Not Modified", tag, "");
}

#[test]
fn today_hide_cancels_queued_reads_even_when_full() {
    let (client, listener) = server();
    let worker = crate::today::Worker::start(client, || {}, Duration::from_millis(5)).unwrap();
    worker.read(1, None).unwrap();
    let pending = receive(&listener, "GET /v1/today", None);
    worker
        .source(
            1,
            format!("i{}", "1".repeat(32)),
            "a".repeat(64),
            crate::today::SourceKind::LinkedNote,
        )
        .unwrap();
    for id in 2..=7 {
        worker.read(id, None).unwrap();
    }
    // An accepted write must still reach HQ even after leaving Today.
    let save = worker
        .engineering(serde_json::json!({"action":"saved","story":1,"value":1}))
        .unwrap();
    assert!(worker.read(9, None).is_err());
    worker.hide();
    respond(
        pending,
        "200 OK",
        None,
        r#"{"configured":false,"today":"2026-12-12","day":"2026-12-12","days":[]}"#,
    );
    respond(
        receive(&listener, "POST /v1/today/engineering", None),
        "200 OK",
        None,
        r#"{"run":"","running":false,"message":"","edition":0,"caption":"","theme":"","intro":"","stories":[],"older":0,"newer":0}"#,
    );
    save.blocking_recv().unwrap().unwrap();
    worker.read(10, Some("2026-12-10".into())).unwrap();
    let reopened = receive(&listener, "GET /v1/today?date=2026-12-10", None);
    worker.hide();
    respond(
        reopened,
        "200 OK",
        None,
        r#"{"configured":false,"today":"2026-12-12","day":"2026-12-10","days":[]}"#,
    );
}

#[test]
fn closed_engineering_reader_discards_only_pending_reads() {
    let (client, listener) = server();
    let worker = crate::today::Worker::start(client, || {}, Duration::from_secs(60)).unwrap();
    worker.read(1, None).unwrap();
    let pending = receive(&listener, "GET /v1/today", None);
    for action in ["read", "saved", "read"] {
        drop(
            worker
                .engineering(serde_json::json!({"action":action}))
                .unwrap(),
        );
    }
    worker.read(2, None).unwrap();
    let body = r#"{"configured":false,"today":"2026-12-12","day":"2026-12-12","days":[]}"#;
    respond(pending, "200 OK", None, body);
    respond(
        receive(&listener, "POST /v1/today/engineering", None),
        "200 OK",
        None,
        r#"{"run":"","running":false,"message":"","edition":0,"caption":"","theme":"","intro":"","stories":[],"older":0,"newer":0}"#,
    );
    respond(
        receive(&listener, "GET /v1/today", None),
        "200 OK",
        None,
        body,
    );
}

#[test]
fn workspace_outages_slow_passive_reads_and_recover_without_stale_validators() {
    use crate::review::{Action, Worker};
    let interval = Duration::from_millis(60);
    let check = |listener: &TcpListener, path: &str, body: &str| {
        let tag = Some("\"before\"");
        respond(receive(listener, path, None), "200 OK", tag, body);
        respond(
            receive(listener, path, tag),
            "503 Service Unavailable",
            None,
            "{}",
        );
        let second = receive(listener, path, None);
        let start = Instant::now();
        respond(second, "503 Service Unavailable", None, "{}");
        let retry = receive(listener, path, None);
        assert!(
            start.elapsed() >= interval * 2,
            "{path} kept polling at full speed"
        );
        respond(retry, "200 OK", tag, body);
        respond(receive(listener, path, tag), "304 Not Modified", tag, "");
    };
    let (client, listener) = server();
    let review = Worker::start(client.clone(), vec![client], || {}).unwrap();
    review.send(Action::Watch(Some(interval))).unwrap();
    check(
        &listener,
        "GET /v1/review",
        r#"{"repositories":[],"pulls":[],"registry":[],"errors":[],"refreshing":false}"#,
    );
    review.send(Action::Watch(None)).unwrap();
    let (client, listener) = server();
    let today = crate::today::Worker::start(client, || {}, interval).unwrap();
    today.read(1, None).unwrap();
    check(
        &listener,
        "GET /v1/today",
        r#"{"configured":false,"today":"2026-12-12","day":"2026-12-12","days":[]}"#,
    );
    today.hide();
}

#[test]
fn epic_reuses_validated_graphs_only_for_the_same_key_and_never_for_forced_reads() {
    use crate::epic::{Update, Worker};
    let (client, listener) = server();
    let worker = Worker::start(client, || {}).unwrap();
    let read = |request, key: &str, force, condition, status: &str, body: &str| {
        worker.detail(request, key.into(), force).unwrap();
        let suffix = if force { "&force=1" } else { "" };
        let path = format!("GET /v1/epics/detail?key={key}{suffix}");
        respond(
            receive(&listener, &path, condition),
            status,
            Some("\"graph\""),
            body,
        );
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(Update::Detail {
                request: id,
                result,
                ..
            }) = worker.updates().next()
            {
                assert_eq!(id, request);
                break result.unwrap();
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let model = r#"{"key":"A","title":"Run","updated":1,"total":0,"stories":{},"waves":[],"edges":[],"outside":[],"counts":{},"cycle":false,"issues":[]}"#;
    let first = read(1, "A", false, None, "200 OK", model);
    let next = read(2, "A", false, Some("\"graph\""), "304 Not Modified", "");
    assert!(std::sync::Arc::ptr_eq(&first, &next));
    let forced = read(3, "A", true, None, "200 OK", model);
    assert!(!std::sync::Arc::ptr_eq(&first, &forced));
    let other = read(
        4,
        "B",
        false,
        None,
        "200 OK",
        &model.replace("\"A\"", "\"B\""),
    );
    assert_eq!(other.entry.key, "B");
}

#[test]
fn manual_retry_rechecks_failed_archive_before_backoff_even_on_a_304() {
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
    let live = "GET /v1/attention?scope=live";
    let archive = "GET /v1/archive?version=v1&format=pages-v1";
    let tag = Some("\"one\"");
    respond(
        receive(&listener, live, None),
        "200 OK",
        tag,
        r#"{"questions":[],"waits":[],"reports":[],"archive_version":"v1"}"#,
    );
    pulses.recv_timeout(TIMEOUT).unwrap();
    let version = worker
        .take_update()
        .unwrap()
        .unwrap()
        .archive_version
        .unwrap();
    respond(
        receive(&listener, archive, None),
        "503 Service Unavailable",
        None,
        "{}",
    );
    pulses.recv_timeout(TIMEOUT).unwrap();
    assert!(
        worker
            .take_archive_for(Some(&version))
            .unwrap()
            .result
            .is_err()
    );
    let started = Instant::now();
    worker.retry_attention("");
    respond(receive(&listener, live, tag), "304 Not Modified", tag, "");
    let retry = receive(&listener, archive, None);
    assert!(started.elapsed() < Duration::from_millis(800));
    respond(
        retry,
        "200 OK",
        None,
        r#"{"version":"v1","agents":[],"waits":{}}"#,
    );
    pulses.recv_timeout(TIMEOUT).unwrap();
    assert!(
        worker
            .take_archive_for(Some(&version))
            .unwrap()
            .result
            .is_ok()
    );
}
