use serde::Deserialize;

use super::{
    HttpClient, Method, Result, TokenProvider,
    github::{ACCEPT_JSON, authed, check},
    oauth::encode,
};

const API: &str = "https://api.github.com";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Account {
    pub login: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub name: String,
    pub owner: String,
    pub default_branch: String,
    pub private: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Branch {
    pub name: String,
    #[serde(default)]
    pub protected: bool,
}

#[derive(Deserialize)]
struct RepoPayload {
    name: String,
    owner: Account,
    default_branch: String,
    private: bool,
    pushed_at: Option<String>,
}

async fn get<T: for<'de> Deserialize<'de>>(
    http: &impl HttpClient,
    tokens: &impl TokenProvider,
    path: &str,
) -> Result<T> {
    let r = authed(
        http,
        tokens,
        Method::Get,
        &format!("{API}{path}"),
        None,
        ACCEPT_JSON,
    )
    .await?;
    Ok(serde_json::from_slice(&check(r)?.body)?)
}

pub async fn user(http: &impl HttpClient, tokens: &impl TokenProvider) -> Result<Account> {
    get(http, tokens, "/user").await
}

/// Only the first 100, as the legacy app did.
pub async fn orgs(http: &impl HttpClient, tokens: &impl TokenProvider) -> Result<Vec<Account>> {
    get(http, tokens, "/user/orgs?per_page=100").await
}

fn by_recency(mut repos: Vec<RepoPayload>) -> Vec<Repo> {
    // ISO-8601 UTC timestamps order chronologically as text, and a missing one counts as oldest.
    repos.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at));
    repos
        .into_iter()
        .map(|r| Repo {
            name: r.name,
            owner: r.owner.login,
            default_branch: r.default_branch,
            private: r.private,
        })
        .collect()
}

/// The signed-in user's own repositories, most recently pushed first.
pub async fn user_repos(
    http: &impl HttpClient,
    tokens: &impl TokenProvider,
) -> Result<Vec<Repo>> {
    Ok(by_recency(
        get(
            http,
            tokens,
            "/user/repos?affiliation=owner&per_page=100&sort=pushed",
        )
        .await?,
    ))
}

pub async fn org_repos(
    http: &impl HttpClient,
    tokens: &impl TokenProvider,
    org: &str,
) -> Result<Vec<Repo>> {
    Ok(by_recency(
        get(
            http,
            tokens,
            &format!("/orgs/{}/repos?per_page=100&sort=pushed", encode(org)),
        )
        .await?,
    ))
}

pub async fn branches(
    http: &impl HttpClient,
    tokens: &impl TokenProvider,
    owner: &str,
    repo: &str,
) -> Result<Vec<Branch>> {
    get(
        http,
        tokens,
        &format!(
            "/repos/{}/{}/branches?per_page=100",
            encode(owner),
            encode(repo)
        ),
    )
    .await
}
