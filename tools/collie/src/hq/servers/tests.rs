use super::*;
use crate::hq::attention_tests::{receive, respond, server};

fn endpoint(port: u16) -> (Worker, mpsc::Receiver<(String, Action)>) {
    let (commands, rx) = mpsc::sync_channel(4);
    let client = Client::with_token(&format!("http://127.0.0.1:{port}"), &"f".repeat(64)).unwrap();
    let member = Member {
        retry_archive: Default::default(),
        refresh: mpsc::sync_channel(1).0,
        client,
        commands,
        update: Arc::default(),
        archive: Arc::default(),
        action_error: Arc::default(),
        opened: Arc::default(),
        wait_result: Arc::default(),
        branch_lookups: mpsc::sync_channel(1).0,
        last_read: Arc::default(),
    };
    (Worker::group(vec![member], ""), rx)
}

fn publish(worker: &Worker, result: Update) {
    worker.members[0].update.lock().unwrap().publish(result);
}

fn agent(at: Option<u64>) -> Agent {
    serde_json::from_value(serde_json::json!({
        "id":"a".repeat(32),"title":"same","provider":"codex",
        "session":"s","block":"b","starting":false,"archived_at":at,
    }))
    .unwrap()
}

fn attention(at: u64) -> Attention {
    let live = agent(None);
    Attention {
        reports: vec![Report {
            id: "b".repeat(48),
            target: live.target.clone(),
            modified: None,
            revision: None,
        }],
        notifications: vec![
            serde_json::from_value(serde_json::json!({
                "id":"c".repeat(32),"at":at,"target":live.target,"agent":live.id,"question":"q",
                "title":"Title","body":"Body","level":"info","source":"hq"
            }))
            .unwrap(),
        ],
        agents: vec![live],
        ..Default::default()
    }
}

#[test]
fn recompose_replays_cached_members_and_survives_partial_failure() {
    let (a, _) = endpoint(1101);
    let (b, _) = endpoint(1102);
    let mut first = attention(1);
    first.exact_terminal_close = true;
    publish(&a, Ok(first.clone()));
    assert_eq!(a.take_update().unwrap().unwrap(), first);
    publish(&b, Ok(attention(2)));
    let members = vec![("".into(), a.clone()), ("lab".into(), b.clone())];
    let both = Worker::combine(members.clone(), "lab").unwrap();
    let merged = both.take_update().unwrap().unwrap();
    assert_eq!(merged.agents.len(), 2);
    assert_ne!(merged.agents[0].id, merged.agents[1].id);
    assert_eq!(
        merged.notifications[0].target.as_ref(),
        Some(&merged.agents[1].target)
    );
    assert_eq!(
        merged.notifications[0].agent.as_ref(),
        Some(&merged.agents[1].id)
    );
    assert_eq!(
        merged.notifications[0].question.as_deref(),
        Some(qualify("lab", "q").as_str())
    );
    assert!(both.exact_terminal_close_for(""));
    assert!(!merged.exact_terminal_close);
    assert_eq!(
        both.report_url(&merged.reports[1]).unwrap(),
        format!(
            "http://127.0.0.1:1102/reports/{}/index.html",
            "b".repeat(48)
        )
    );
    let mut wrong = merged.reports[1].clone();
    wrong.target = merged.agents[0].target.clone();
    assert!(both.report_url(&wrong).is_none());
    assert!(both.take_update().is_none());
    publish(&b, Err("lab offline".into()));
    assert_eq!(both.take_update().unwrap().unwrap().agents, merged.agents);
    assert_eq!(both.error_for("lab").as_deref(), Some("lab offline"));
    assert_eq!(
        Worker::combine(vec![members[0].clone()], "")
            .unwrap()
            .take_update()
            .unwrap()
            .unwrap(),
        first
    );
    publish(&a, Err("home offline".into()));
    assert!(both.take_update().unwrap().is_err());
}

#[test]
fn archives_track_independent_epochs_and_legacy_pages() {
    let (a, _) = endpoint(1101);
    let (b, _) = endpoint(1102);
    let both =
        Worker::combine(vec![("".into(), a.clone()), ("lab".into(), b.clone())], "").unwrap();
    let publish_version = |version: &str| {
        publish(
            &b,
            Ok(Attention {
                archive_version: Some(version.into()),
                ..Default::default()
            }),
        )
    };
    let next = || {
        let snapshot = both.take_update().unwrap().unwrap();
        let archive = both
            .take_archive_for(snapshot.archive_version.as_deref())
            .unwrap()
            .result
            .unwrap();
        assert!(
            both.take_archive_for(snapshot.archive_version.as_deref())
                .is_none()
        );
        archive
    };
    publish(
        &a,
        Ok(Attention {
            agents: vec![agent(Some(1))],
            ..Default::default()
        }),
    );
    publish_version("lab:1");
    let first = next();
    assert_eq!(first.agents.len(), 1);
    assert!(both.archive_loading());
    assert!(both.archive_ready_for(""));
    assert!(!both.archive_ready_for("lab"));
    *b.members[0].archive.lock().unwrap() = Some(archive::Update {
        version: "lab:1".into(),
        result: Err("try again".into()),
    });
    assert!(both.take_update().unwrap().is_ok());
    assert_eq!(both.archive_error_for("lab").as_deref(), Some("try again"));
    assert!(!both.archive_loading());
    assert!(!both.archive_ready_for("lab"));
    *b.members[0].archive.lock().unwrap() = Some(archive::Update {
        version: "lab:1".into(),
        result: Ok(Arc::new(archive::Archive::new(
            vec![agent(Some(2))],
            Default::default(),
        ))),
    });
    assert!(!both.archive_ready_for("lab"));
    let both_pages = next();
    assert!(both.archive_ready_for("lab"));
    assert!(!both.archive_loading());
    assert_eq!(both_pages.agents.len(), 2);
    assert_eq!(
        both_pages
            .find_agent(&qualify("lab", &"a".repeat(32)))
            .unwrap()
            .archived_at,
        Some(2)
    );
    publish_version("lab:2");
    assert!(!both.archive_ready_for("lab"));
    let snapshot = both.take_update().unwrap().unwrap();
    assert!(
        both.take_archive_for(snapshot.archive_version.as_deref())
            .is_none()
    );
    publish_version("reset:1");
    assert_eq!(next().agents, first.agents);
}

#[test]
fn mixed_owners_and_missing_primary_never_dispatch() {
    let (home, home_rx) = endpoint(1101);
    let (lab, lab_rx) = endpoint(1102);
    let both = Worker::combine(vec![("".into(), home), ("lab".into(), lab)], "missing").unwrap();
    assert!(both.today(|| {}).is_err());
    assert!(both.review(|| {}).is_err());
    let foreign = qualified_target("lab", agent(None).target);
    assert!(
        both.close_terminal(&foreign, Some(&agent(None)), false)
            .is_err()
    );
    let mut mixed = foreign.clone();
    mixed.block = "b".into();
    assert!(both.close_terminal(&mixed, None, false).is_err());
    assert!(
        both.archive_cleanup_record("a".repeat(32), 3, Some(&qualify("lab", &"b".repeat(32))))
            .is_err()
    );
    assert!(home_rx.try_recv().is_err() && lab_rx.try_recv().is_err());
    both.resolve(&qualify("lab", &"a".repeat(32))).unwrap();
    assert!(matches!(lab_rx.try_recv(),Ok((_,Action::Resolve(id))) if id=="a".repeat(32)));
    assert!(home_rx.try_recv().is_err());
    both.dismiss(None).unwrap();
    for rx in [lab_rx, home_rx] {
        assert!(matches!(rx.try_recv(), Ok((_, Action::Dismiss(None)))));
    }
}

#[test]
fn resume_sends_native_id_and_returns_scoped_terminal() {
    let (client, listener) = server();
    let (endpoint, rx) = endpoint(listener.local_addr().unwrap().port());
    let workspace = Worker::combine(vec![("lab".into(), endpoint)], "").unwrap();
    let id = "a".repeat(32);
    let mut result = workspace.resume(&qualify("lab", &id), 7).unwrap();
    let (owner, action) = rx.try_recv().unwrap();
    let thread = std::thread::spawn(move || {
        client.apply(action, &owner).unwrap();
    });
    respond(
        receive(&listener, &format!("POST /v1/agents/{id}/resume"), None),
        "200 OK",
        None,
        r#"{"session":"s","block":"b"}"#,
    );
    thread.join().unwrap();
    assert_eq!(
        result.try_recv().unwrap().unwrap(),
        qualified_target("lab", agent(None).target)
    );
}

#[test]
fn review_keeps_hosted_requests_on_primary_and_context_with_patch_owner() {
    use crate::review::{Action as Read, ContextRequest, ContextTake, Update as Reply};
    use std::io::Write;
    let (_, home) = server();
    let (_, lab) = server();
    let (a, _) = endpoint(home.local_addr().unwrap().port());
    let (b, _) = endpoint(lab.local_addr().unwrap().port());
    let initial = Worker::combine(vec![("lab".into(), b.clone())], "lab").unwrap();
    let workers = Worker::combine(vec![("".into(), a), ("lab".into(), b)], "lab").unwrap();
    assert!(workers.same_primary(&initial));
    let source = initial.usage_source("lab").unwrap();
    assert!(source.current(&workers, "lab"));
    assert!(!source.current(&workers, ""));
    let (fresh, _) = endpoint(lab.local_addr().unwrap().port());
    let reconnected = Worker::combine(vec![("lab".into(), fresh)], "lab").unwrap();
    assert!(!workers.same_primary(&reconnected));
    assert!(!source.current(&reconnected, "lab"));
    let (wake, ready) = mpsc::channel();
    let reader = initial
        .review(move || {
            let _ = wake.send(());
        })
        .unwrap();
    let next = || {
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        reader.updates().next().unwrap()
    };
    reader.send(Read::Refresh).unwrap();
    respond(
        receive(&lab, "POST /v1/review/refresh", None),
        "200 OK",
        None,
        r#"{"repositories":[],"pulls":[],"registry":[],"errors":[],"refreshing":false,"review_terminals":[{"session":"s","block":"b"}]}"#,
    );
    let Reply::Feed(feed) = next() else {
        panic!("missing feed")
    };
    assert_eq!(
        feed.unwrap().review_terminals,
        vec![qualified_target("lab", agent(None).target)]
    );

    let ticket = "d".repeat(32);
    let pending = |owner: &str, listener: &std::net::TcpListener| {
        reader
            .send(Read::LocalDiff {
                request: 1,
                target: qualified_target(owner, agent(None).target),
                root: "source".to_owned(),
                scope: crate::worktree::DiffScope::Unstaged,
                context: None,
                range: None,
            })
            .unwrap();
        let mut stream = receive(
            listener,
            "GET /v1/worktree/diff?session=s&block=b&root=source&scope=unstaged",
            None,
        );
        write!(stream, "HTTP/1.0 200 OK\r\nX-Collie-Diff-Context: {ticket}\r\n\r\ndiff --git a/file b/file\n--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n").unwrap();
        drop(stream);
        let Reply::Diff(1, patch) = next() else {
            panic!("missing patch")
        };
        let source = patch.unwrap().context_source.unwrap();
        assert_eq!(source.ticket, qualify(owner, &ticket));
        reader
            .send(Read::Context(
                2,
                ContextRequest {
                    ticket: source.ticket,
                    path: "file".into(),
                    old: false,
                    start: 1,
                    end: Some(1),
                    take: ContextTake::All,
                },
            ))
            .unwrap();
        respond(
            receive(
                listener,
                &format!(
                    "GET /v1/review/diff-context?ticket={ticket}&path=file&side=new&take=all&start=1&end=1"
                ),
                None,
            ),
            "200 OK",
            None,
            r#"{"start":1,"total":1,"lines":["new"]}"#,
        );
        let Reply::Context(2, reply) = next() else {
            panic!("missing context")
        };
        assert_eq!(reply.unwrap().lines, vec!["new"]);
    };
    reader.refresh_members(&workers);
    pending("", &home);
    reader.refresh_members(&initial);
    pending("lab", &lab);
    reader
        .send(Read::LocalDiff {
            request: 3,
            target: agent(None).target,
            root: "source".into(),
            scope: crate::worktree::DiffScope::Unstaged,
            context: None,
            range: None,
        })
        .unwrap();
    assert!(matches!(next(), Reply::Diff(3, Err(_))));
}
