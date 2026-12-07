use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use cashu_address_server::{
    payment::JournalRecord,
    recovery::{RecoveryReceiver, router},
};
use tower::ServiceExt;
use uuid::Uuid;

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn journal_is_append_only_and_idempotent_across_restart() {
    let directory =
        Directory(std::env::temp_dir().join(format!("cas-recovery-{}", Uuid::new_v4())));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory.0)
        .unwrap();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let upstream = || {
        router(Arc::new(
            RecoveryReceiver::new(directory.0.clone(), &token).unwrap(),
        ))
    };
    let request = |record: &JournalRecord, authorized: bool, operation: Uuid| {
        let mut request = Request::put(format!("/private/cas/v1/recovery/{operation}"))
            .header(header::CONTENT_TYPE, "application/json");
        if authorized {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        request
            .body(Body::from(serde_json::to_vec(record).unwrap()))
            .unwrap()
    };
    let operation = Uuid::new_v4();
    let record = JournalRecord {
        operation,
        key_id: "fixture".into(),
        nonce: [3; 12],
        ciphertext: vec![42; 64],
    };
    let app = upstream();
    let denied = app
        .clone()
        .oneshot(request(&record, false, operation))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let wrong = app
        .clone()
        .oneshot(request(&record, true, Uuid::new_v4()))
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);

    let (first, retry) = tokio::join!(
        app.clone().oneshot(request(&record, true, operation)),
        app.oneshot(request(&record, true, operation)),
    );
    for response in [first.unwrap(), retry.unwrap()] {
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(json["digest"], hex::encode(record.digest()));
    }

    let original = directory.0.join(format!("{operation}.json"));
    let before = fs::read(&original).unwrap();
    assert_eq!(
        fs::metadata(&original).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let reopened = upstream();
    let mismatch = JournalRecord {
        operation,
        key_id: "fixture".into(),
        nonce: [3; 12],
        ciphertext: vec![99; 64],
    };
    let conflict = reopened
        .clone()
        .oneshot(request(&mismatch, true, operation))
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let same = reopened
        .oneshot(request(&record, true, operation))
        .await
        .unwrap();
    assert_eq!(same.status(), StatusCode::OK);
    assert_eq!(fs::read(&original).unwrap(), before);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}
