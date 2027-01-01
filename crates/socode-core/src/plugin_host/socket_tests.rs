//! WebSockets against servers on localhost, plain and over TLS, and through
//! a script plugin.

use std::net::TcpListener;
use std::sync::mpsc;

use socode_plugins::capabilities::Kind;
use tungstenite::handshake::server::{Request, Response};

use super::*;

const WAIT: Duration = Duration::from_secs(10);

fn net_scope(port: u16) -> Vec<Capability> {
    let mut capability = Capability::new(Kind::Net);
    capability.hosts = vec![format!("localhost:{port}")];
    vec![capability]
}

/// Serves one connection: echoes messages; "big" answers a message of
/// 900 KiB, "huge" one over the limit, "bye" closes with 4001. The channel
/// hears of the connection's end.
fn serve<S: Read + Write>(stream: S, ended: &mpsc::Sender<()>) {
    #[allow(clippy::result_large_err)]
    let choose = |request: &Request, mut response: Response| {
        if let Some(wanted) = request.headers().get("sec-websocket-protocol") {
            let first = wanted.to_str().unwrap().split(',').next().unwrap();
            response
                .headers_mut()
                .insert("sec-websocket-protocol", first.parse().unwrap());
        }
        Ok(response)
    };
    if let Ok(mut ws) = tungstenite::accept_hdr(stream, choose) {
        while let Ok(message) = ws.read() {
            let sent = match &message {
                Message::Text(t) if t.as_str() == "big" => {
                    ws.send(Message::text("b".repeat(900 * 1024)))
                }
                Message::Text(t) if t.as_str() == "huge" => {
                    ws.send(Message::text("h".repeat(MAX_MESSAGE_BYTES + 1)))
                }
                Message::Text(t) if t.as_str() == "bye" => ws.close(Some(CloseFrame {
                    code: 4001.into(),
                    reason: "done".into(),
                })),
                Message::Text(_) | Message::Binary(_) => ws.send(message),
                _ => Ok(()),
            };
            if sent.is_err() {
                break;
            }
        }
    }
    let _ = ended.send(());
}

fn server() -> (u16, mpsc::Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ended, ends) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let ended = ended.clone();
            std::thread::spawn(move || serve(stream, &ended));
        }
    });
    (port, ends)
}

fn connect(sockets: &Sockets, port: u16) -> String {
    let params = json!({ "url": format!("ws://localhost:{port}/room") });
    let answer = sockets
        .call("local.p", "net.connect", &params, &net_scope(port))
        .unwrap();
    answer["socket"].as_str().unwrap().to_owned()
}

fn call(sockets: &Sockets, method: &str, params: Value) -> Result<Value, ErrorCode> {
    sockets
        .call("local.p", method, &params, &[])
        .map_err(|e| e.code)
}

#[test]
fn messages_go_both_ways_and_either_side_closes() {
    let (port, _ends) = server();
    let sockets = Sockets::default();
    let params = json!({
        "url": format!("ws://localhost:{port}/room"),
        "protocols": ["chat.v1", "chat.v0"],
    });
    let answer = sockets
        .call("local.p", "net.connect", &params, &net_scope(port))
        .unwrap();
    assert_eq!(answer["protocol"], "chat.v1");
    let id = answer["socket"].as_str().unwrap();
    assert!(sockets.any("local.p"));

    for message in [json!({ "text": "hello" }), json!({ "base64": "AP8=" })] {
        let mut params = message.clone();
        params["socket"] = json!(id);
        call(&sockets, "net.send", params).unwrap();
        let got = call(&sockets, "net.receive", json!({ "socket": id })).unwrap();
        assert_eq!(got, json!({ "messages": [message] }));
    }
    assert_eq!(
        call(&sockets, "net.send", json!({ "socket": id })),
        Err(ErrorCode::InvalidParams)
    );
    call(&sockets, "net.send", json!({ "socket": id, "text": "bye" })).unwrap();
    let got = call(&sockets, "net.receive", json!({ "socket": id })).unwrap();
    assert_eq!(
        got["closed"],
        json!({ "code": 4001, "reason": "done", "clean": true })
    );
    assert!(!sockets.any("local.p"));
    assert_eq!(
        call(&sockets, "net.send", json!({ "socket": id, "text": "x" })),
        Err(ErrorCode::NotFound)
    );

    let id = connect(&sockets, port);
    assert_eq!(
        call(&sockets, "net.close", json!({ "socket": id, "code": 1006 })),
        Err(ErrorCode::InvalidParams)
    );
    let params = json!({ "socket": id, "code": 3000, "reason": "left" });
    call(&sockets, "net.close", params).unwrap();
    let got = call(&sockets, "net.receive", json!({ "socket": id })).unwrap();
    assert_eq!(
        got["closed"],
        json!({ "code": 3000, "reason": "left", "clean": true })
    );
}

#[test]
fn a_message_over_the_limit_closes_the_socket() {
    let (port, _ends) = server();
    let sockets = Sockets::default();
    let id = connect(&sockets, port);
    call(
        &sockets,
        "net.send",
        json!({ "socket": id, "text": "huge" }),
    )
    .unwrap();
    let got = call(&sockets, "net.receive", json!({ "socket": id })).unwrap();
    assert_eq!(got["closed"]["code"], 1009);
}

#[test]
fn only_listed_hosts_and_schemes_are_reached() {
    let (port, _ends) = server();
    let sockets = Sockets::default();
    let refused = |url: String, granted: &[Capability]| {
        let params = json!({ "url": url });
        sockets
            .call("local.p", "net.connect", &params, granted)
            .unwrap_err()
            .code
    };
    let scope = net_scope(port);
    let here = format!("ws://localhost:{port}/");
    assert_eq!(refused(here.clone(), &[]), ErrorCode::CapabilityDenied);
    assert_eq!(
        refused(format!("ws://127.0.0.1:{port}/"), &scope),
        ErrorCode::CapabilityDenied
    );
    assert_eq!(
        refused("wss://example.com/".into(), &scope),
        ErrorCode::CapabilityDenied
    );
    assert_eq!(
        refused(format!("http://localhost:{port}/"), &scope),
        ErrorCode::InvalidParams
    );
    let params = json!({ "url": here, "headers": { "Sec-WebSocket-Key": "x" } });
    let error = sockets.call("local.p", "net.connect", &params, &scope);
    assert_eq!(error.unwrap_err().code, ErrorCode::InvalidParams);

    let ids: Vec<String> = (0..MAX_SOCKETS).map(|_| connect(&sockets, port)).collect();
    assert_eq!(refused(here.clone(), &scope), ErrorCode::Conflict);
    sockets.release("local.p");
    assert_eq!(
        call(&sockets, "net.receive", json!({ "socket": ids[0] })),
        Err(ErrorCode::NotFound)
    );
    connect(&sockets, port);
}

#[test]
fn release_ends_a_waiting_receive_and_the_connection() {
    let (port, ends) = server();
    let sockets = Arc::new(Sockets::default());
    let id = connect(&sockets, port);
    let (done, answer) = mpsc::channel();
    let waiting = sockets.clone();
    std::thread::spawn(move || {
        let _ = done.send(call(&waiting, "net.receive", json!({ "socket": id })));
    });
    assert!(answer.recv_timeout(Duration::from_millis(200)).is_err());
    sockets.release("local.p");
    let got = answer.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(got["closed"]["clean"], false);
    ends.recv_timeout(WAIT).unwrap();
}

/// A certificate for `localhost` and its key, as DER, made by the
/// `openssl` program; `None` without it.
fn certificate() -> Option<(Vec<u8>, Vec<u8>)> {
    let dir = tempfile::tempdir().unwrap();
    let config = "[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n\
                  [dn]\nCN=localhost\n\
                  [ext]\nsubjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE\n";
    std::fs::write(dir.path().join("c.cnf"), config).unwrap();
    let made = std::process::Command::new("openssl")
        .current_dir(dir.path())
        .args("req -x509 -newkey rsa:2048 -nodes -days 2 -sha256".split(' '))
        .args("-config c.cnf -keyout key.pem -out cert.pem".split(' '))
        .output()
        .ok()?;
    if !made.status.success() {
        return None;
    }
    let der = |name: &str| {
        let pem = std::fs::read_to_string(dir.path().join(name)).unwrap();
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        STANDARD.decode(body).unwrap()
    };
    Some((der("cert.pem"), der("key.pem")))
}

#[test]
fn tls_is_checked_and_carries_large_messages() {
    let Some((cert, key)) = certificate() else {
        return;
    };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone().into()],
            rustls::pki_types::PrivateKeyDer::try_from(key).unwrap(),
        )
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tls = rustls::ServerConnection::new(config.clone()).unwrap();
            let stream = rustls::StreamOwned::new(tls, stream);
            std::thread::spawn(move || serve(stream, &mpsc::channel().0));
        }
    });
    let params = json!({ "url": format!("wss://localhost:{port}/") });

    // Signed by nobody the app trusts.
    let error = open(&params, &net_scope(port)).err().unwrap();
    assert_eq!(error.code, ErrorCode::ActionFailed, "{}", error.message);

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.into()).unwrap();
    let (socket, _) = open_trusting(&params, &net_scope(port), roots)
        .map_err(|e| e.message)
        .unwrap();
    socket.send(Message::text("big")).unwrap();
    socket.send(Message::text("after")).unwrap();
    let mut got = Vec::new();
    while got.len() < 2 {
        let (answer, closed) = socket.receive().unwrap();
        assert!(!closed, "{}", answer["closed"]);
        got.extend(answer["messages"].as_array().unwrap().clone());
    }
    assert_eq!(got[0]["text"].as_str().unwrap().len(), 900 * 1024);
    assert_eq!(got[1]["text"], "after");
}
