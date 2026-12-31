use std::{path::Path, sync::Arc};

use nostr::prelude::{FinalizeEvent, Keys, Kind, PrivateDirectMessageBuilder, nip59};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::accept_async;

use super::*;

fn relay_acceptor(root: &Path, host: &str) -> TlsAcceptor {
    let cert = CertificateDer::from_pem_file(root.join(format!("{host}.crt"))).unwrap();
    let key = PrivateKeyDer::from_pem_file(root.join(format!("{host}.key"))).unwrap();
    Arc::new(
        ServerConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap(),
    )
    .into()
}

#[tokio::test]
#[ignore = "run tools/relay-tls/test.sh with disposable relay certificates"]
async fn retries_after_relay_tls_failure_and_delivers_a_signed_gift() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let root = std::env::var_os("CAS_TEST_RELAY_TLS_DIR").unwrap();
        let root = Path::new(&root);
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_file(root.join("ca.crt")).unwrap())
            .unwrap();
        let connector = Connector::Rustls(Arc::new(
            ClientConfig::builder_with_provider(
                rustls::crypto::aws_lc_rs::default_provider().into(),
            )
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
        ));
        let relay_url: Url = "wss://relay.fixture.test".parse().unwrap();
        assert!(valid_relay(&relay_url));

        let wrong = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let wrong_addr = wrong.local_addr().unwrap();
        let mismatched = relay_acceptor(root, "wrong.fixture.test");
        let failed_endpoint = tokio::spawn(async move {
            let (socket, _) = wrong.accept().await.unwrap();
            assert!(mismatched.accept(socket).await.is_err());
        });

        let healthy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let healthy_addr = healthy.local_addr().unwrap();
        let acceptor = relay_acceptor(root, "relay.fixture.test");
        let signer = Keys::generate();
        let recipient = Keys::generate();
        let recipient_key = recipient.public_key();
        let payload = "disposable private message";
        let gift = PrivateDirectMessageBuilder::new(recipient_key, payload)
            .finalize(&signer)
            .unwrap();
        let filter = json!(["REQ", "reconnect", {"kinds": [1059], "#p": [recipient_key]}]);
        let expected_filter = filter.clone();
        let relay = tokio::spawn(async move {
            let (socket, _) = healthy.accept().await.unwrap();
            let mut publisher = accept_async(acceptor.accept(socket).await.unwrap())
                .await
                .unwrap();
            let request = publisher
                .next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap();
            let request: Value = serde_json::from_str(&request).unwrap();
            assert_eq!(request[0], "EVENT");
            let event: Event = serde_json::from_value(request[1].clone()).unwrap();
            event.verify().unwrap();
            assert_eq!(event.kind, Kind::GiftWrap);
            let receiver = recipient_key.to_hex();
            assert!(
                event
                    .tags
                    .iter()
                    .any(|tag| tag.as_slice() == ["p", &receiver])
            );
            publisher
                .send(Message::Text(
                    json!(["OK", "00".repeat(32), true, ""]).to_string().into(),
                ))
                .await
                .unwrap();
            publisher
                .send(Message::Ping(b"relay".to_vec().into()))
                .await
                .unwrap();
            assert_eq!(
                publisher.next().await.unwrap().unwrap(),
                Message::Pong(b"relay".to_vec().into())
            );
            publisher
                .send(Message::Text(
                    json!(["OK", event.id, true, ""]).to_string().into(),
                ))
                .await
                .unwrap();
            drop(publisher);

            let (socket, _) = healthy.accept().await.unwrap();
            let mut subscriber = accept_async(acceptor.accept(socket).await.unwrap())
                .await
                .unwrap();
            let request = subscriber
                .next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&request).unwrap(),
                expected_filter
            );
            subscriber
                .send(Message::Text(
                    json!(["EVENT", "reconnect", event]).to_string().into(),
                ))
                .await
                .unwrap();
        });

        // Fixture sockets have no public DNS entry. Exercise the same
        // candidate iteration after address selection with disposable roots.
        let mut publisher = connect_vetted(
            &relay_url,
            [wrong_addr, healthy_addr].into_iter(),
            Some(connector.clone()),
        )
        .await
        .expect("the healthy address should work after the hostname mismatch");
        failed_endpoint.await.unwrap();
        assert!(publish_on_socket(&mut publisher, &gift.as_json(), &gift.id.to_hex()).await);
        drop(publisher);
        let mut subscriber =
            connect_vetted(&relay_url, [healthy_addr].into_iter(), Some(connector))
                .await
                .unwrap();
        subscriber
            .send(Message::Text(filter.to_string().into()))
            .await
            .unwrap();
        let reply = subscriber
            .next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        let frame: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(frame[0], "EVENT");
        assert_eq!(frame[1], "reconnect");
        let stored: Event = serde_json::from_value(frame[2].clone()).unwrap();
        assert_eq!(stored.id, gift.id);
        let unwrapped = nip59::extract_rumor(&recipient, &stored).unwrap();
        assert_eq!(unwrapped.rumor.content, payload);
        relay.await.unwrap();
    })
    .await
    .expect("the disposable relay should deliver the stored event");
}
