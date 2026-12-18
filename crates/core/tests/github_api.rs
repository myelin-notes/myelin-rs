use std::{cell::RefCell, rc::Rc};

use futures::executor::block_on;
use myelin_core::repository::remote::{
    Error, HttpClient, Request, Response, Result, TokenProvider, org_repos, orgs, user_repos,
};
use serde_json::json;

#[derive(Clone, Default)]
struct Fake {
    urls: Rc<RefCell<Vec<String>>>,
    body: serde_json::Value,
    status: u16,
}

impl HttpClient for Fake {
    async fn sleep(&self, _: std::time::Duration) {}

    async fn send(&self, r: Request) -> Result<Response> {
        self.urls.borrow_mut().push(r.url);
        Ok(Response {
            status: self.status,
            headers: vec![],
            body: serde_json::to_vec(&self.body).unwrap(),
        })
    }
}

struct Tokens {
    revoked: RefCell<bool>,
}

impl TokenProvider for Tokens {
    async fn token(&self) -> Result<String> {
        Ok("t".into())
    }

    async fn refresh(&self, _: &str) -> Result<String> {
        Err(Error::Auth)
    }

    fn revoked(&self) {
        *self.revoked.borrow_mut() = true;
    }
}

fn tokens() -> Tokens {
    Tokens {
        revoked: RefCell::new(false),
    }
}

fn repo(name: &str, pushed: serde_json::Value) -> serde_json::Value {
    json!({"name": name, "owner": {"login": "o"}, "default_branch": "main", "private": false, "pushed_at": pushed})
}

#[test]
fn repos_come_back_most_recently_pushed_first_and_never_pushed_last() {
    let body = json!([
        repo("never", json!(null)),
        repo("old", json!("2020-01-01T00:00:00Z")),
        repo("new", json!("2024-06-01T12:00:00Z"))
    ]);
    let http = Fake {
        body,
        status: 200,
        ..Fake::default()
    };
    let names: Vec<_> = block_on(user_repos(&http, &tokens()))
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["new", "old", "never"]);
}

#[test]
fn org_names_are_percent_encoded() {
    let http = Fake {
        body: json!([]),
        status: 200,
        ..Fake::default()
    };
    block_on(org_repos(&http, &tokens(), "a b/c")).unwrap();
    assert_eq!(
        http.urls.borrow()[0],
        "https://api.github.com/orgs/a%20b%2Fc/repos?per_page=100&sort=pushed"
    );
}

#[test]
fn a_rejected_token_is_revoked() {
    let http = Fake {
        body: json!({}),
        status: 401,
        ..Fake::default()
    };
    let t = tokens();
    assert!(matches!(block_on(orgs(&http, &t)), Err(Error::Auth)));
    assert!(*t.revoked.borrow());
}
