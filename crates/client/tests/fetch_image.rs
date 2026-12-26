use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

use client::sync::fetch_image;
use editor::MAX_URL_BYTES;
use futures::executor::block_on;

/// Answers on 127.0.0.1 only; the path picks the answer.
fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let request = lines.next().unwrap().unwrap();
            while lines.next().is_some_and(|l| !l.unwrap().is_empty()) {}
            let (status, extra, body) = match request.split(' ').nth(1).unwrap() {
                "/a%20%C3%A9.png" => ("200 OK", "Content-Type: image/png", vec![1, 2, 3]),
                "/moved" => ("302 Found", "Location: /a%20%C3%A9.png", Vec::new()),
                "/page" => ("200 OK", "Content-Type: text/html", b"<p>".to_vec()),
                "/huge" => {
                    let body = vec![0; MAX_URL_BYTES as usize + 1];
                    ("200 OK", "Content-Type: image/png", body)
                }
                _ => ("404 Not Found", "Content-Type: image/png", vec![1]),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\n{extra}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            // The client hangs up early on answers it refuses.
            let _ = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(&body));
        }
    });
    base
}

#[test]
fn downloads_images_and_refuses_errors_and_oversized_bodies() {
    let base = serve();
    let get =
        |path: &str| block_on(fetch_image(format!("{base}{path}"))).map(|f| (f.mime, f.body));
    let image = Some(("image/png".to_owned(), vec![1, 2, 3]));
    assert_eq!(get("/a é.png"), image);
    assert_eq!(get("/moved"), image);
    assert_eq!(get("/page"), Some(("text/html".to_owned(), Vec::new())));
    assert_eq!(get("/huge"), None);
    assert_eq!(get("/missing"), None);
    assert!(block_on(fetch_image("ftp://127.0.0.1/x".into())).is_none());
}
