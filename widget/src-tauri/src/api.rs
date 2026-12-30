//! Thin client for the solidtime REST API (personal API token auth).

use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::RemoteEntry;

#[derive(Clone, Debug)]
pub struct Config {
    pub base: String,
    pub token: String,
    pub org: String,
    pub member: String,
}

#[derive(Debug)]
pub enum ApiError {
    /// Network down, timeout or 5xx: retry later.
    Offline(String),
    /// Token invalid or revoked.
    Auth,
    /// The server refused this request (4xx): retrying unchanged will not help.
    Rejected(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ApiError::Offline(m) => write!(f, "Server unreachable: {m}"),
            ApiError::Auth => write!(f, "Token rejected; please sign in again"),
            ApiError::Rejected(m) => write!(f, "Server rejected the request: {m}"),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub clients: Vec<ClientRec>,
    pub projects: Vec<ProjectRec>,
    pub tasks: Vec<TaskRec>,
    #[serde(default)]
    pub fetched_at: i64,
}

impl Catalog {
    /// Same projects, tasks and clients (when it was fetched does not count).
    pub fn same_items(&self, other: &Catalog) -> bool {
        self.clients == other.clients
            && self.projects == other.projects
            && self.tasks == other.tasks
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClientRec {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectRec {
    pub id: String,
    pub name: String,
    pub color: String,
    pub client_id: Option<String>,
    pub is_billable: bool,
    #[serde(default)]
    pub is_archived: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskRec {
    pub id: String,
    pub name: String,
    pub project_id: String,
    #[serde(default)]
    pub is_done: bool,
}

#[derive(Deserialize)]
struct RawMembership {
    id: String,
    role: String,
    organization: ClientRec,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Membership {
    pub org_id: String,
    pub org_name: String,
    pub member_id: String,
    pub role: String,
}

/// solidtime gives every user a personal organization, so an engineer invited to
/// An employee usually has two memberships. With one membership it is used directly;
/// with several, the user must pick (`requested`).
pub fn choose_membership<'m>(
    all: &'m [Membership],
    requested: Option<&str>,
) -> Result<&'m Membership, String> {
    match (requested, all) {
        (_, []) => Err("This account is not a member of any organization".into()),
        (Some(id), _) => all
            .iter()
            .find(|m| m.org_id == id)
            .ok_or_else(|| "You are not a member of that organization".into()),
        (None, [only]) => Ok(only),
        (None, _) => Err("Choose an organization".into()),
    }
}

pub struct Api<'a> {
    http: &'a Client,
    base: String,
    token: &'a str,
}

/// Most entries one pull fetches (one page).
pub const PULL_LIMIT: usize = 500;

impl<'a> Api<'a> {
    pub fn new(http: &'a Client, base: &str, token: &'a str) -> Self {
        Api {
            http,
            base: format!("{}/api/v1", base.trim_end_matches('/')),
            token,
        }
    }

    pub fn from_config(http: &'a Client, cfg: &'a Config) -> Self {
        Self::new(http, &cfg.base, &cfg.token)
    }

    async fn send(&self, req: RequestBuilder) -> Result<Value, ApiError> {
        let res = req
            .bearer_auth(self.token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| ApiError::Offline(e.to_string()))?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        match status {
            s if s.is_success() => Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
            StatusCode::UNAUTHORIZED => Err(ApiError::Auth),
            s if s.is_server_error() => Err(ApiError::Offline(format!("HTTP {s}"))),
            s => {
                let msg = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(String::from))
                    .unwrap_or(text);
                Err(ApiError::Rejected(format!("HTTP {}: {msg}", s.as_u16())))
            }
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// Organizations the token's user belongs to.
    pub async fn memberships(&self) -> Result<Vec<Membership>, ApiError> {
        let v = self
            .send(self.http.get(self.url("/users/me/memberships")))
            .await?;
        let raw: Vec<RawMembership> = serde_json::from_value(v["data"].clone())
            .map_err(|e| ApiError::Rejected(e.to_string()))?;
        Ok(raw
            .into_iter()
            .map(|m| Membership {
                org_id: m.organization.id,
                org_name: m.organization.name,
                member_id: m.id,
                role: m.role,
            })
            .collect())
    }

    async fn list<T: for<'de> Deserialize<'de>>(
        &self,
        org: &str,
        resource: &str,
        query: &[(&str, &str)],
    ) -> Result<Vec<T>, ApiError> {
        let v = self
            .send(
                self.http
                    .get(self.url(&format!("/organizations/{org}/{resource}")))
                    .query(query),
            )
            .await?;
        serde_json::from_value(v["data"].clone()).map_err(|e| ApiError::Rejected(e.to_string()))
    }

    pub async fn catalog(&self, org: &str) -> Result<Catalog, ApiError> {
        Ok(Catalog {
            clients: self.list(org, "clients", &[]).await?,
            projects: self.list(org, "projects", &[]).await?,
            tasks: self.list(org, "tasks", &[("done", "false")]).await?,
            fetched_at: chrono::Utc::now().timestamp(),
        })
    }

    /// Recent entries of this member, at most PULL_LIMIT (one page).
    pub async fn entries_since(
        &self,
        cfg: &Config,
        start: &str,
    ) -> Result<Vec<RemoteEntry>, ApiError> {
        self.list(
            &cfg.org,
            "time-entries",
            &[
                ("member_id", &cfg.member),
                ("start", start),
                ("limit", &PULL_LIMIT.to_string()),
            ],
        )
        .await
    }

    /// Entries of this member that started exactly at `start` (solidtime filters
    /// `start >= from AND start < to`).
    pub async fn entries_starting_at(
        &self,
        cfg: &Config,
        start: &str,
        next_second: &str,
    ) -> Result<Vec<RemoteEntry>, ApiError> {
        self.list(
            &cfg.org,
            "time-entries",
            &[
                ("member_id", &cfg.member),
                ("start", start),
                ("end", next_second),
            ],
        )
        .await
    }

    pub async fn create_entry(&self, org: &str, body: &Value) -> Result<String, ApiError> {
        let v = self
            .send(
                self.http
                    .post(self.url(&format!("/organizations/{org}/time-entries")))
                    .json(body),
            )
            .await?;
        v["data"]["id"]
            .as_str()
            .map(String::from)
            .ok_or(ApiError::Rejected("No id in response".into()))
    }

    pub async fn update_entry(&self, org: &str, id: &str, body: &Value) -> Result<(), ApiError> {
        self.send(
            self.http
                .put(self.url(&format!("/organizations/{org}/time-entries/{id}")))
                .json(body),
        )
        .await
        .map(|_| ())
    }

    /// Tells the server this running timer still runs here (Time Pilot web app). Answers
    /// whether it still runs there: false once it was stopped on the website or by an admin.
    pub async fn timer_seen(&self, org: &str, id: &str) -> Result<bool, ApiError> {
        let url = self.url(&format!(
            "/organizations/{org}/time-entries/{id}/timepilot-seen"
        ));
        let body = self.send(self.http.post(url)).await?;
        body["data"]["running"]
            .as_bool()
            .ok_or_else(|| ApiError::Rejected("unexpected answer".into()))
    }

    pub async fn delete_entry(&self, org: &str, id: &str) -> Result<(), ApiError> {
        match self
            .send(
                self.http
                    .delete(self.url(&format!("/organizations/{org}/time-entries/{id}"))),
            )
            .await
        {
            Err(ApiError::Rejected(m)) if m.starts_with("HTTP 404") => Ok(()),
            r => r.map(|_| ()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, name: &str) -> ProjectRec {
        ProjectRec {
            id: id.into(),
            name: name.into(),
            color: "#ef5350".into(),
            client_id: None,
            is_billable: false,
            is_archived: false,
        }
    }

    #[test]
    fn a_new_or_renamed_project_changes_the_catalog() {
        let a = Catalog {
            projects: vec![project("p1", "Website")],
            fetched_at: 1,
            ..Default::default()
        };
        let later = Catalog {
            fetched_at: 2,
            ..a.clone()
        };
        assert!(a.same_items(&later), "only the fetch time differs");
        let added = Catalog {
            projects: vec![project("p1", "Website"), project("p2", "Mobile app")],
            ..a.clone()
        };
        assert!(!a.same_items(&added));
        let renamed = Catalog {
            projects: vec![project("p1", "Web site")],
            ..a.clone()
        };
        assert!(!a.same_items(&renamed));
        let mut archived = a.clone();
        archived.projects[0].is_archived = true;
        assert!(!a.same_items(&archived));
    }

    fn m(org: &str) -> Membership {
        Membership {
            org_id: org.into(),
            org_name: format!("{org} org"),
            member_id: format!("member-{org}"),
            role: "employee".into(),
        }
    }

    #[test]
    fn single_membership_is_used() {
        let all = [m("acme")];
        assert_eq!(choose_membership(&all, None).unwrap().org_id, "acme");
    }

    #[test]
    fn several_memberships_need_a_choice() {
        let all = [m("personal"), m("acme")];
        assert!(choose_membership(&all, None).is_err());
        assert_eq!(
            choose_membership(&all, Some("acme")).unwrap().member_id,
            "member-acme"
        );
    }

    #[test]
    fn unknown_or_missing_organization_is_rejected() {
        assert!(choose_membership(&[m("acme")], Some("other")).is_err());
        assert!(choose_membership(&[], None).is_err());
    }
}
