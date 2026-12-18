#![cfg(not(target_family = "wasm"))]

use std::{
    io::{Read, Write},
    net::TcpStream,
};

use client::sync::loopback::{Loopback, callback_target};
use futures::executor::block_on;
use myelin_core::repository::remote::oauth::parse_redirect;

fn get(redirect_uri: &str, target: &str) -> String {
    let addr = redirect_uri
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let mut stream = TcpStream::connect(addr).unwrap();
    write!(stream, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn only_the_oauth_redirect_counts() {
    assert_eq!(
        callback_target("GET /oauth/callback?code=a&state=b HTTP/1.1"),
        Some("/oauth/callback?code=a&state=b")
    );
    assert!(callback_target("GET /oauth/callback?error=access_denied HTTP/1.1").is_some());
    for line in [
        "GET /favicon.ico HTTP/1.1",
        "GET /oauth/callback HTTP/1.1",
        "GET /oauth/callback?state=b HTTP/1.1",
        "GET /oauth/callback?xcode=1 HTTP/1.1",
        "GET /other?code=a HTTP/1.1",
        "POST /oauth/callback?code=a HTTP/1.1",
    ] {
        assert_eq!(callback_target(line), None, "{line}");
    }
}

#[test]
fn stray_requests_do_not_end_the_wait_and_the_redirect_parses() {
    let loopback = Loopback::start("Signed in <now>", "Close this tab").unwrap();
    let uri = loopback.redirect_uri();
    let received = loopback.received().unwrap();

    assert!(get(&uri, "/favicon.ico").starts_with("HTTP/1.1 404"));
    let page = get(&uri, "/oauth/callback?code=abc%20d&state=xyz");
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("Signed in &lt;now&gt;"));

    let url = block_on(received).unwrap();
    assert_eq!(parse_redirect(&url, "xyz").unwrap(), "abc d");
}

#[test]
fn dropping_the_listener_ends_the_wait() {
    let loopback = Loopback::start("t", "m").unwrap();
    let received = loopback.received().unwrap();
    drop(loopback);
    assert!(block_on(received).is_err());
}
