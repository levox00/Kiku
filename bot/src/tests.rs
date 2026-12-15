use super::*;
use futures_util::SinkExt;
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message as Ws};

#[test]
fn rejects_auth_and_malformed_commands() {
    for op in [0, 1, 2, 6, 9, 10] {
        assert!(command(json!({"op":op,"d":{}}).to_string().as_bytes()).is_err());
    }
    assert!(command(b"{}").is_err());
    let (tx, mut rx) = mpsc::channel(3);
    input(&b"first\npartial"[..], tx);
    assert_eq!(rx.try_recv().unwrap(), b"first\n");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn local_gateway() {
    tokio::time::timeout(Duration::from_secs(15), exercise_gateway())
        .await
        .unwrap();
}

async fn exercise_gateway() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let login = Login {
        token: "test-only".into(),
        shard_id: 0,
        shard_count: 1,
        intents: 129,
        large_threshold: 50,
    };
    let (id, builder) = login.config().unwrap();
    let shard = Shard::with_config(id, builder.proxy_url(url.clone()).build());
    for user in [json!({"id":"0","bot":true}), json!({"id":"1","bot":false})] {
        assert!(
            event(
                &json!({"op":0,"t":"READY","d":{"user":user}}).to_string(),
                None
            )
            .await
            .is_err()
        );
    }
    let (tx, rx) = mpsc::channel(4);
    let (out, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(run(shard, rx, move |v| out.send(v).map_err(|_| ())));
    let mut socket = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    socket
        .send(Ws::text(
            json!({"op":10,"d":{"heartbeat_interval":45000}}).to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(events.recv().await.unwrap()["hello"], true);
    loop {
        let frame = socket.next().await.unwrap().unwrap();
        let identify: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if identify["op"] == 1 {
            continue;
        }
        assert_eq!(identify["op"], 2);
        assert_eq!(identify["d"]["intents"], 129);
        assert_eq!(identify["d"]["token"], "Bot test-only");
        break;
    }
    let ready = json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":"123","bot":true},"resume_gateway_url":url,"session_id":"abc"}});
    let interaction = json!({"op":0,"s":2,"t":"INTERACTION_CREATE","d":{"name":"join\nvoice"}});
    for packet in [ready, interaction] {
        socket.send(Ws::text(packet.to_string())).await.unwrap();
        assert_eq!(events.recv().await.unwrap()["packet"], packet);
    }
    for channel in [json!("456"), Value::Null] {
        let state = json!({"op":4,"d":{"channel_id":channel,"guild_id":"123","self_mute":false,"self_deaf":false}});
        tx.send(state.to_string().into_bytes()).await.unwrap();
        loop {
            let frame = socket.next().await.unwrap().unwrap();
            let sent: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if sent["op"] == 1 {
                continue;
            }
            assert_eq!(sent, state);
            break;
        }
    }
    // A gateway-directed reconnect must resume the session without a fresh Identify.
    socket.send(Ws::text(r#"{"op":7,"d":null}"#)).await.unwrap();
    drop(socket);
    let mut socket = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    socket
        .send(Ws::text(
            json!({"op":10,"d":{"heartbeat_interval":45000}}).to_string(),
        ))
        .await
        .unwrap();
    while events.recv().await.unwrap()["hello"] != true {}
    loop {
        let frame = socket.next().await.unwrap().unwrap();
        let resume: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if resume["op"] == 1 {
            continue;
        }
        assert_eq!(resume["op"], 6);
        assert_eq!(resume["d"]["session_id"], "abc");
        assert_eq!(resume["d"]["seq"], 2);
        break;
    }
    let resumed = json!({"op":0,"s":3,"t":"RESUMED","d":{}});
    socket.send(Ws::text(resumed.to_string())).await.unwrap();
    assert_eq!(events.recv().await.unwrap()["packet"], resumed);
    drop(tx);
    assert!(task.await.unwrap().is_ok());
}
