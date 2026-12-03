#![allow(clippy::unwrap_used, clippy::expect_used)]
use ab_remote::{localapi::LocalApi, tailscale::Tailscale};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Mock {
    config: Value,
    etag: u32,
    seen: Vec<String>,
    conflict_once: bool,
}

async fn respond(
    socket: &mut (impl AsyncReadExt + AsyncWriteExt + Unpin),
    state: &Mutex<Mock>,
    token: &str,
) {
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let (head, mut body) = loop {
        let read = socket.read(&mut buffer).await.unwrap();
        if read == 0 {
            return;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break (
                String::from_utf8_lossy(&bytes[..at]).into_owned(),
                bytes[at + 4..].to_vec(),
            );
        }
    };
    let header = |name: &str| {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    };
    let length = header("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    while body.len() < length {
        let read = socket.read(&mut buffer).await.unwrap();
        body.extend_from_slice(&buffer[..read]);
    }
    let mut first = head.lines().next().unwrap().split(' ');
    let (method, path) = (first.next().unwrap(), first.next().unwrap());
    let reply = {
        let mut mock = state.lock().unwrap();
        mock.seen.push(format!("{method} {path}"));
        let expected = format!(
            "Basic {}",
            base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                format!(":{token}")
            )
        );
        let (status, etag, payload) = if header("authorization").as_deref()
            != Some(expected.as_str())
            || header("host").as_deref() != Some("local-tailscaled.sock")
            || header("tailscale-cap").is_none()
        {
            ("401 Unauthorized", None, json!({}))
        } else if path == "/localapi/v0/status?peers=false" {
            (
                "200 OK",
                None,
                json!({"BackendState":"Running","Self":{"DNSName":"node.example.ts.net.","CapMap":{"https":null}}}),
            )
        } else if path == "/localapi/v0/serve-config" && method == "GET" {
            ("200 OK", Some(mock.etag), mock.config.clone())
        } else if path == "/localapi/v0/serve-config" && method == "POST" {
            if header("if-match") != Some(mock.etag.to_string()) {
                ("412 Precondition Failed", None, json!({}))
            } else if mock.conflict_once {
                mock.conflict_once = false;
                mock.etag += 1;
                mock.config["Unrelated"] = json!(true);
                ("412 Precondition Failed", None, json!({}))
            } else {
                mock.config = serde_json::from_slice(&body).unwrap();
                mock.etag += 1;
                ("200 OK", None, json!({}))
            }
        } else {
            ("404 Not Found", None, json!({}))
        };
        let payload = payload.to_string();
        let etag = etag.map_or_else(String::new, |etag| format!("ETag: {etag}\r\n"));
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{etag}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        reply
    };
    socket.write_all(reply.as_bytes()).await.unwrap();
}

async fn serve(token: &'static str, config: Value, conflict_once: bool) -> (u16, Arc<Mutex<Mock>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(Mock {
        config,
        etag: 1,
        seen: vec![],
        conflict_once,
    }));
    let shared = state.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let state = shared.clone();
            tokio::spawn(async move { respond(&mut socket, &state, token).await });
        }
    });
    (port, state)
}

#[tokio::test]
async fn adds_and_removes_over_tcp_with_basic_auth() {
    let (port, state) = serve(
        "tok-123",
        json!({"Web":{"other.ts.net:9999":{"Handlers":{}}}}),
        true,
    )
    .await;
    let home = tempfile::tempdir().unwrap();
    let tailscale = Tailscale::tcp(home.path().to_owned(), port, "tok-123".into());
    let lease = tailscale.add("http://127.0.0.1:9/secret").await.unwrap();
    assert_eq!(
        (lease.host.as_str(), lease.port),
        ("node.example.ts.net", 8443)
    );
    {
        let mock = state.lock().unwrap();
        assert_eq!(mock.config["Unrelated"], json!(true));
        assert_eq!(mock.config["TCP"]["8443"], json!({"HTTPS":true}));
        assert_eq!(
            mock.config["Web"]["node.example.ts.net:8443"],
            json!({"Handlers":{"/":{"Proxy":"http://127.0.0.1:9/secret"}}})
        );
        assert!(mock.config["Web"]["other.ts.net:9999"].is_object());
    }
    let stored: Value =
        serde_json::from_slice(&std::fs::read(home.path().join("remote/lease.json")).unwrap())
            .unwrap();
    assert_eq!(stored["port"], 8443);
    assert_eq!(stored["absent"], json!({"TCP":true,"Web":false}));
    tailscale.remove().await.unwrap();
    let mock = state.lock().unwrap();
    assert_eq!(mock.config.get("TCP"), None);
    assert!(mock.config["Web"]["other.ts.net:9999"].is_object());
    assert!(mock.config["Web"].get("node.example.ts.net:8443").is_none());
    assert!(!home.path().join("remote/lease.json").exists());
    assert!(
        mock.seen
            .iter()
            .any(|line| line == "GET /localapi/v0/status?peers=false")
    );
}

#[tokio::test]
async fn tailnet_route_skips_a_port_with_public_exposure_enabled() {
    let (port, state) = serve(
        "t",
        json!({"AllowFunnel":{"node.example.ts.net:8443":true}}),
        false,
    )
    .await;
    let home = tempfile::tempdir().unwrap();
    let tailscale = Tailscale::tcp(home.path().to_owned(), port, "t".into());
    let lease = tailscale.add("http://127.0.0.1:9/secret").await.unwrap();
    let config = state.lock().unwrap().config.clone();
    let host = format!("{}:{}", lease.host, lease.port);
    assert_ne!(
        config["AllowFunnel"][host],
        json!(true),
        "the private route was assigned a publicly enabled port: {config}"
    );
}

#[tokio::test]
async fn wrong_token_is_rejected() {
    let (port, _) = serve("right", json!({}), false).await;
    let home = tempfile::tempdir().unwrap();
    let tailscale = Tailscale::tcp(home.path().to_owned(), port, "wrong".into());
    assert!(tailscale.add("http://127.0.0.1:9/x").await.is_err());
    assert!(!home.path().join("remote/lease.json").exists());
}

#[tokio::test]
async fn takes_over_a_lease_left_by_an_earlier_run() {
    let target = "http://127.0.0.1:54043/abc";
    let host = "node.example.ts.net";
    let (port, state) = serve(
        "t",
        json!({"TCP":{"9443":{"HTTPS":true}},"Web":{format!("{host}:9443"):{"Handlers":{"/":{"Proxy":target}}}}}),
        false,
    )
    .await;
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("remote")).unwrap();
    std::fs::write(
        home.path().join("remote/lease.json"),
        json!({"host":host,"port":9443,"target":target,"absent":{"TCP":false,"Web":false},"tailnet":true}).to_string(),
    )
    .unwrap();
    let tailscale = Tailscale::tcp(home.path().to_owned(), port, "t".into());
    tailscale.remove().await.unwrap();
    assert_eq!(state.lock().unwrap().config["TCP"], json!({}));
    let lease = tailscale.add("http://127.0.0.1:55555/new").await.unwrap();
    assert_eq!(lease.port, 8443);
}

#[tokio::test]
async fn unix_socket_path_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ts.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        let read = socket.read(&mut buffer).await.unwrap();
        let text = String::from_utf8_lossy(&buffer[..read]).to_lowercase();
        assert!(!text.contains("authorization"));
        assert!(text.contains("host: local-tailscaled.sock"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .await
            .unwrap();
    });
    let response = LocalApi::Unix(path)
        .request(reqwest::Method::GET, "status?peers=false", None, None)
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
}

#[tokio::test]
async fn serve_proxy_requires_a_websocket_handshake_and_preserves_buffered_body() {
    use ab_remote::{Gateway, Ingress, IngressStatuses, state};
    use std::time::Duration;
    use tokio::{net::TcpStream, sync::watch, time::timeout};

    let (port, _) = serve("t", json!({}), false).await;
    let home = tempfile::tempdir().unwrap();
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (statuses, mut status) = watch::channel(IngressStatuses::new());
    let (stop, stopped) = watch::channel(false);
    let gateway = Gateway::new(upstream.local_addr().unwrap()).with_status(statuses);
    let directory = home.path().to_owned();
    let task = tokio::spawn(async move {
        Tailscale::tcp(directory, port, "t".into())
            .run(gateway, stopped)
            .await
    });
    timeout(Duration::from_secs(5), async {
        status
            .wait_for(|routes| routes.get(state::ROUTE).is_some_and(|route| route.active))
            .await
            .unwrap();
        let lease: ab_remote::tailscale::Lease = state::read(home.path(), "lease").unwrap();
        let proxy = reqwest::Url::parse(&lease.target).unwrap();
        let address = ("127.0.0.1", proxy.port().unwrap());
        let host = format!("{}:{}", lease.host, lease.port);
        let trusted =
            format!("Host: {host}\r\nX-Forwarded-Host: {host}\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 100.101.1.20\r\n");
        let path = proxy.path();
        let valid = "Upgrade: WebSocket\r\nConnection: keep-alive, uPgRaDe\r\n";
        for (method, headers, body, forwarded) in [
            ("GET", valid, "", format!("host: {host}\r\nupgrade: WebSocket\r\nconnection: upgrade\r\n\r\n")),
            ("GET", "Upgrade: websocket\r\n", "", format!("host: {host}\r\nconnection: close\r\n\r\n")),
            ("POST", "Upgrade: websocket\r\nConnection: upgrade\r\nContent-Length: 5\r\n", "hello", format!("content-length: 5\r\nhost: {host}\r\nconnection: close\r\n\r\nhello")),
        ] {
            let mut client = TcpStream::connect(address).await.unwrap();
            let request = format!("{method} {path}/route HTTP/1.1\r\n{trusted}{headers}\r\n{body}");
            client.write_all(request.as_bytes()).await.unwrap();
            let (mut received, _) = upstream.accept().await.unwrap();
            let expected = format!("{method} /route HTTP/1.1\r\n{forwarded}");
            let mut actual = vec![0; expected.len()];
            received.read_exact(&mut actual).await.unwrap();
            assert_eq!(actual, expected.as_bytes());
        }
        for (target, header) in [
            (format!("{path}/route\n"), ""),
            (path.to_owned(), "Broken\rName: invalid\r\n"),
            (path.to_owned(), "X-Other: bare\nnewline\r\n"),
        ] {
            let mut client = TcpStream::connect(address).await.unwrap();
            let request = format!("GET {target} HTTP/1.1\r\n{trusted}{header}\r\n");
            client.write_all(request.as_bytes()).await.unwrap();
            tokio::select! {
                received = client.read_u8() => assert!(received.is_err()),
                _ = upstream.accept() => panic!("malformed request reached the gateway"),
            }
        }
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    })
    .await
    .unwrap();
}
