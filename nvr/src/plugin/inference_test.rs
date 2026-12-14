use super::*;

fn prompt(text: &str) -> Request {
    Request {
        id: 42,
        action: Action::Chat(text.into()),
    }
}

#[tokio::test]
async fn permission_and_rate_checks_precede_model_access() {
    let models = Arc::new(Models::default());
    let mut session = Session::new(models.clone(), Permissions::default());
    assert_eq!(
        session.submit(prompt("hello"), None).unwrap().status,
        "denied"
    );
    session.permissions = Permissions {
        rkllm: true,
        rknn: true,
    };
    assert_eq!(session.submit(prompt(""), None).unwrap().status, "invalid");
    assert_eq!(
        session
            .submit(prompt(&"x".repeat(1025)), None)
            .unwrap()
            .status,
        "invalid"
    );
    let request = Request {
        id: 7,
        action: Action::Classify,
    };
    assert_eq!(session.submit(request, None).unwrap().status, "invalid");

    let _busy = models.generator.lock().await;
    assert!(session.submit(prompt("hello"), None).is_none());
    assert_eq!(
        session.submit(prompt("again"), None).unwrap().status,
        "busy"
    );
    let response = session.jobs.join_next().await.unwrap().unwrap();
    assert_eq!(response.id, 42);
    assert_eq!(response.status, "busy");
    assert_eq!(
        session.submit(prompt("too soon"), None).unwrap().status,
        "busy"
    );
}

#[tokio::test]
async fn stopping_a_session_releases_its_active_job() {
    let mut session = Session::new(Arc::default(), Permissions::default());
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    session.jobs.spawn(async move {
        let _sender = tx;
        std::future::pending::<Completion>().await
    });
    session.jobs.shutdown().await;
    assert!(rx.await.is_err());
    assert!(session.jobs.is_empty());
}
