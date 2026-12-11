//! Проверка HTTP-транспорта GPUI: `img` с `https://…` должен доходить до
//! ассет-лоадера, а не падать в `NullHttpClient`.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver};

use futures::executor::block_on;
use gpuix_native::{UreqHttpClient, gpui};
use gpui::http_client::{AsyncBody, HttpClient as _};

fn serve_once(listener: TcpListener) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        // TCP может отдать заголовки несколькими чтениями: копим до пустой
        // строки, иначе последний User-Agent/Sec-Fetch-* теряется.
        let mut request: Vec<u8> = Vec::new();
        let mut buffer = [0u8; 2048];
        loop {
            let read = stream.read(&mut buffer).expect("read request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        sender.send(request).ok();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nX-Test: yes\r\nContent-Length: 4\r\n\r\nPNG!",
            )
            .expect("write response");
    });
    receiver
}

async fn read_body(body: AsyncBody) -> Vec<u8> {
    let mut body = body;
    let mut bytes = Vec::new();
    futures::AsyncReadExt::read_to_end(&mut body, &mut bytes)
        .await
        .expect("read body");
    bytes
}

#[test]
fn fetches_status_headers_and_body() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/thumb.png", listener.local_addr().expect("addr"));
    let request = serve_once(listener);

    let client = UreqHttpClient::new();
    let response = block_on(client.get(&url, AsyncBody::empty(), false)).expect("response");

    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers().get("x-test"),
        Some(&"yes".parse().unwrap())
    );
    assert_eq!(block_on(read_body(response.into_body())), b"PNG!");

    // Транспорт GPUI обязан ходить с тем же Chrome-профилем, что core.net.
    let request = String::from_utf8_lossy(&request.recv().expect("request")).into_owned();
    assert!(request.contains("user-agent: Mozilla/5.0 (X11; Linux x86_64)"), "request:\n{request}");
    assert!(request.contains("Chrome/136.0.0.0"));
    assert!(request.contains("Sec-CH-UA:"));
    assert!(request.contains("Sec-Fetch-Dest: image"));
}

#[test]
fn unreachable_host_is_an_error_not_a_panic() {
    let client = UreqHttpClient::new();
    let error = match block_on(client.get("http://127.0.0.1:1/a.png", AsyncBody::empty(), false)) {
        Ok(response) => panic!("connection unexpectedly succeeded with {}", response.status()),
        Err(error) => error,
    };
    assert!(error.to_string().contains("127.0.0.1:1"));
}
