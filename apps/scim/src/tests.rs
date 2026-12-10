use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::{Value, json};
use wayfold_connector::pb::{HttpRequest, HttpResponse, Person};
use wayfold_connector::testing::{Run, call_context, fixture};
use wayfold_connector::{
    AccountRef, Code, Connector, Ctx, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState, Outcome,
    ResourceRef, Result, RevokeRequest, RevokeResponse, Transport, VerifyRequest, all_accounts, all_grants,
};

use crate::Scim;

const BASE: &str = "https://acme.example.com/scim/v2";

/// A small RFC 7644 server: Users and Groups, filter by userName, paging,
/// PATCH or (without it) PUT.
#[derive(Default)]
struct FakeScim {
    no_patch: bool,
    users: RefCell<BTreeMap<String, Value>>,
    groups: RefCell<BTreeMap<String, Value>>,
    next_id: RefCell<u32>,

    /// Method, path and content type of every request.
    seen: RefCell<Vec<(String, String, String)>>,
}

fn answer(status: i32, body: Option<Value>) -> HttpResponse {
    HttpResponse {
        status,
        body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
        ..Default::default()
    }
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 3 <= bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;

            continue;
        }

        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8(out).unwrap()
}

fn page(all: Vec<Value>, query: &BTreeMap<String, String>) -> HttpResponse {
    let start: usize = query.get("startIndex").and_then(|s| s.parse().ok()).unwrap_or(1);
    let count: usize = query.get("count").and_then(|s| s.parse().ok()).unwrap_or(100);
    let slice: Vec<Value> = all.iter().skip(start - 1).take(count).cloned().collect();

    answer(
        200,
        Some(
            json!({ "totalResults": all.len(), "itemsPerPage": slice.len(), "startIndex": start, "Resources": slice }),
        ),
    )
}

impl FakeScim {
    fn users(
        &self,
        req: &HttpRequest,
        id: Option<&str>,
        query: &BTreeMap<String, String>,
        body: Value,
    ) -> HttpResponse {
        let mut users = self.users.borrow_mut();

        let Some(id) = id else {
            if req.method == "POST" {
                let taken = users.values().any(|u| u["userName"] == body["userName"]);

                if taken {
                    return answer(409, Some(json!({ "scimType": "uniqueness" })));
                }

                *self.next_id.borrow_mut() += 1;

                let mut user = body;
                user["id"] = json!(format!("u{}", self.next_id.borrow()));
                users.insert(user["id"].as_str().unwrap().to_string(), user.clone());

                return answer(201, Some(user));
            }

            let wanted = query
                .get("filter")
                .and_then(|f| f.strip_prefix("userName eq \"")?.strip_suffix('"').map(str::to_string));

            let all = users
                .values()
                .filter(|u| wanted.as_ref().is_none_or(|w| u["userName"] == json!(w)))
                .cloned();

            return page(all.collect(), query);
        };

        let Some(user) = users.get_mut(id) else {
            return answer(404, Some(json!({ "detail": "not found" })));
        };

        match req.method.as_str() {
            "GET" => answer(200, Some(user.clone())),
            "PUT" => {
                *user = body;
                user["id"] = json!(id);

                answer(200, Some(user.clone()))
            }
            "PATCH" if !self.no_patch => {
                for op in body["Operations"].as_array().unwrap() {
                    if op["path"] == "active" {
                        user["active"] = op["value"].clone();
                    }
                }

                answer(200, Some(user.clone()))
            }
            "DELETE" => {
                users.remove(id);

                answer(204, None)
            }
            _ => answer(405, None),
        }
    }

    fn groups(
        &self,
        req: &HttpRequest,
        id: Option<&str>,
        query: &BTreeMap<String, String>,
        body: Value,
    ) -> HttpResponse {
        let mut groups = self.groups.borrow_mut();

        let Some(id) = id else {
            return page(groups.values().cloned().collect(), query);
        };

        let Some(group) = groups.get_mut(id) else {
            return answer(404, None);
        };

        match req.method.as_str() {
            "GET" => answer(200, Some(group.clone())),
            "PUT" => {
                *group = body;
                group["id"] = json!(id);

                answer(200, Some(group.clone()))
            }
            "PATCH" if !self.no_patch => {
                for op in body["Operations"].as_array().unwrap() {
                    let members = group["members"].as_array_mut().unwrap();

                    if op["op"] == "add" {
                        members.extend(op["value"].as_array().unwrap().iter().cloned());
                    }

                    let path = op["path"].as_str().unwrap_or_default();

                    if let Some(rest) = path.strip_prefix("members[value eq \"") {
                        let gone = rest.trim_end_matches("\"]");

                        members.retain(|m| m["value"] != json!(gone));
                    }
                }

                answer(204, None)
            }
            _ => answer(405, None),
        }
    }
}

impl Transport for FakeScim {
    fn round_trip(&self, req: HttpRequest) -> Result<HttpResponse> {
        let rest = req.url.strip_prefix(BASE).expect("a request to the SCIM base URL");
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));

        let query: BTreeMap<String, String> = query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(k, v)| (decode(k), decode(v)))
            .collect();

        let content_type = req
            .headers
            .iter()
            .find(|h| h.name == "content-type")
            .map(|h| h.value.clone())
            .unwrap_or_default();

        self.seen
            .borrow_mut()
            .push((req.method.clone(), path.to_string(), content_type));

        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let mut parts = path.trim_start_matches('/').splitn(2, '/');
        let kind = parts.next().unwrap_or_default();
        let id = parts.next();

        let res = match kind {
            "Users" => self.users(&req, id, &query, body),
            "Groups" => self.groups(&req, id, &query, body),
            _ => answer(404, None),
        };

        Ok(res)
    }
}

/// Acme's manifest, with `extra` added to its `scim:` block.
fn manifest(extra: Value) -> Value {
    let mut scim = json!({ "base_url": BASE });

    for (key, value) in extra.as_object().cloned().unwrap_or_default() {
        scim[key] = value;
    }

    json!({
        "id": "acme",
        "name": "Acme",
        "config": { "org": { "title": "Organization" } },
        "resources": ["app", "group"],
        "scim": scim,
    })
}

fn setup(extra: Value, server: FakeScim) -> (Ctx, Rc<FakeScim>) {
    let server = Rc::new(server);
    let call = call_context(&[("org", "o1")], Some(manifest(extra)));
    let ctx = Ctx::new(Some(call), server.clone(), None);

    (ctx, server)
}

fn app() -> ResourceRef {
    ResourceRef {
        kind: "app".into(),
        external_id: "acme".into(),
        name: String::new(),
    }
}

fn group(id: &str) -> ResourceRef {
    ResourceRef {
        kind: "group".into(),
        external_id: id.into(),
        name: String::new(),
    }
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn intent(account: AccountRef, resource: ResourceRef, role: &str) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(resource),
        role: role.into(),
        ..Default::default()
    }
}

fn grant(ctx: &Ctx, want: Grant) -> std::result::Result<GrantResponse, Error> {
    grant_as(ctx, want, None)
}

fn grant_as(ctx: &Ctx, want: Grant, person: Option<Person>) -> std::result::Result<GrantResponse, Error> {
    let req = GrantRequest {
        grant: Some(want),
        person,
        ..Default::default()
    };

    Scim.grant(ctx, &req)
}

fn revoke(ctx: &Ctx, g: &Grant) -> Outcome {
    let req = RevokeRequest {
        grant: Some(g.clone()),
        ..Default::default()
    };

    let res: RevokeResponse = Scim.revoke(ctx, &req).unwrap();

    res.outcome()
}

fn verify(ctx: &Ctx, g: &Grant, expectation: Expectation) -> bool {
    let req = VerifyRequest {
        grant: Some(g.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    Scim.verify(ctx, &req).unwrap().matches
}

fn only_user(server: &FakeScim) -> Value {
    server.users.borrow().values().next().cloned().unwrap()
}

#[test]
fn creates_finds_deactivates_and_reactivates_a_user() {
    let (ctx, server) = setup(json!({}), FakeScim::default());

    let person = Person {
        given_name: "Kari".into(),
        family_name: "Nordmann".into(),
        ..Default::default()
    };

    let created = grant_as(&ctx, intent(by_email("Kari@Example.com"), app(), "user"), Some(person)).unwrap();
    let granted = created.grant.clone().unwrap();

    assert_eq!(created.outcome(), Outcome::Applied);

    let stored = only_user(&server);

    assert_eq!(stored["userName"], "Kari@Example.com");
    assert_eq!(stored["name"], json!({ "givenName": "Kari", "familyName": "Nordmann" }));
    assert_eq!(stored["active"], true);

    let post = server
        .seen
        .borrow()
        .iter()
        .find(|(m, _, _)| m == "POST")
        .cloned()
        .unwrap();

    assert_eq!(post.2, "application/scim+json");

    let again = grant(&ctx, intent(by_email("Kari@Example.com"), app(), "user")).unwrap();

    assert_eq!(again.outcome(), Outcome::NoChange);
    assert!(verify(&ctx, &granted, Expectation::Present));

    assert_eq!(revoke(&ctx, &granted), Outcome::Applied);
    assert_eq!(only_user(&server)["active"], false);
    assert!(verify(&ctx, &granted, Expectation::Absent));
    assert_eq!(revoke(&ctx, &granted), Outcome::NoChange);

    let back = grant(&ctx, intent(by_email("Kari@Example.com"), app(), "user")).unwrap();

    assert_eq!(back.outcome(), Outcome::Applied);
    assert_eq!(only_user(&server)["active"], true);
}

#[test]
fn delete_mode_removes_the_user() {
    let (ctx, server) = setup(json!({ "deprovision": "delete" }), FakeScim::default());

    let created = grant(&ctx, intent(by_email("kari@example.com"), app(), "user")).unwrap();
    let granted = created.grant.unwrap();

    assert_eq!(revoke(&ctx, &granted), Outcome::Applied);
    assert!(server.users.borrow().is_empty());
    assert_eq!(revoke(&ctx, &granted), Outcome::NoChange);
}

#[test]
fn group_membership_add_verify_list_remove() {
    let (ctx, server) = setup(json!({}), FakeScim::default());

    server.groups.borrow_mut().insert(
        "g1".into(),
        json!({ "id": "g1", "displayName": "Engineering", "members": [] }),
    );

    grant(&ctx, intent(by_email("kari@example.com"), app(), "user")).unwrap();

    let added = grant(&ctx, intent(by_email("kari@example.com"), group("g1"), "member")).unwrap();
    let member = added.grant.clone().unwrap();

    assert_eq!(added.outcome(), Outcome::Applied);
    assert_eq!(member.resource.clone().unwrap().name, "Engineering");

    let again = grant(&ctx, intent(by_email("kari@example.com"), group("g1"), "member")).unwrap();

    assert_eq!(again.outcome(), Outcome::NoChange);
    assert!(verify(&ctx, &member, Expectation::Present));

    let listed: Vec<String> = all_grants(&Scim, &ctx)
        .unwrap()
        .iter()
        .map(|g| {
            format!(
                "{}:{}",
                g.resource.clone().unwrap().kind,
                g.account.clone().unwrap().email
            )
        })
        .collect();

    assert_eq!(listed, vec!["app:kari@example.com", "group:kari@example.com"]);

    assert_eq!(revoke(&ctx, &member), Outcome::Applied);
    assert_eq!(server.groups.borrow()["g1"]["members"], json!([]));
    assert!(verify(&ctx, &member, Expectation::Absent));
}

#[test]
fn adding_someone_without_an_account_says_to_grant_app_access_first() {
    let (ctx, server) = setup(json!({}), FakeScim::default());

    server.groups.borrow_mut().insert(
        "g1".into(),
        json!({ "id": "g1", "displayName": "Engineering", "members": [] }),
    );

    let err = grant(&ctx, intent(by_email("nobody@example.com"), group("g1"), "member")).unwrap_err();

    assert_eq!(err.code, Code::NotFound);
    assert!(err.hint.unwrap_or_default().contains("access first"));
}

#[test]
fn servers_without_patch_get_a_put_of_the_whole_resource() {
    let server = FakeScim {
        no_patch: true,
        ..Default::default()
    };

    let (ctx, server) = setup(json!({ "patch": false }), server);

    let created = grant(&ctx, intent(by_email("kari@example.com"), app(), "user")).unwrap();

    revoke(&ctx, &created.grant.unwrap());

    assert_eq!(only_user(&server)["active"], false);
    assert!(!server.seen.borrow().iter().any(|(m, _, _)| m == "PATCH"));
}

fn add_users(server: &FakeScim, n: usize, handle: impl Fn(usize) -> Value) {
    for i in 0..n {
        let mut user = json!({ "id": format!("u{i}"), "active": true });

        for (key, value) in handle(i).as_object().cloned().unwrap_or_default() {
            user[key] = value;
        }

        server.users.borrow_mut().insert(format!("u{i}"), user);
    }
}

#[test]
fn finds_users_by_listing_when_the_server_cant_filter() {
    let (ctx, server) = setup(json!({ "user_lookup": "list", "page_size": 2 }), FakeScim::default());

    add_users(
        &server,
        3,
        |i| json!({ "userName": format!("handle{i}"), "emails": [{ "value": format!("p{i}@example.com"), "primary": true }] }),
    );

    let found = grant(&ctx, intent(by_email("P2@example.com"), app(), "user")).unwrap();

    assert_eq!(found.outcome(), Outcome::NoChange);
    assert_eq!(found.grant.unwrap().account.unwrap().external_id, "u2");
    assert!(!server.seen.borrow().iter().any(|(_, p, _)| p.contains("filter")));
}

#[test]
fn pages_through_users() {
    let (ctx, server) = setup(json!({ "page_size": 2 }), FakeScim::default());

    add_users(&server, 5, |i| json!({ "userName": format!("p{i}@example.com") }));

    let emails: Vec<String> = all_accounts(&Scim, &ctx)
        .unwrap()
        .into_iter()
        .map(|a| a.email)
        .collect();

    assert_eq!(
        emails,
        [
            "p0@example.com",
            "p1@example.com",
            "p2@example.com",
            "p3@example.com",
            "p4@example.com"
        ]
    );

    let user_pages = server.seen.borrow().iter().filter(|(_, p, _)| p == "/Users").count();

    assert_eq!(user_pages, 3);
}

#[test]
fn rejects_other_apps_and_wrong_roles() {
    let (ctx, _) = setup(json!({}), FakeScim::default());

    let other = ResourceRef {
        external_id: "other".into(),
        ..app()
    };

    assert_eq!(
        grant(&ctx, intent(by_email("k@example.com"), other, "user"))
            .unwrap_err()
            .code,
        Code::InvalidRequest
    );
    assert_eq!(
        grant(&ctx, intent(by_email("k@example.com"), app(), "admin"))
            .unwrap_err()
            .code,
        Code::InvalidRequest
    );
}

#[test]
fn a_manifest_without_a_scim_block_is_refused() {
    let call = call_context(&[], Some(json!({ "id": "neon", "name": "Neon" })));
    let ctx = Ctx::new(Some(call), Rc::new(FakeScim::default()), None);

    let err = all_accounts(&Scim, &ctx).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
    assert!(err.message.contains("no scim block"), "{}", err.message);
}

// --- The SCIM connectors' recorded lifecycles -------------------------------------
//
// These manifests repeat the settings in sentry-scim/ and slack/; `task check`
// replays the same fixtures with the real manifest.yaml through the host.

fn sentry() -> Value {
    json!({
        "id": "sentry-scim",
        "name": "Sentry",
        "config": { "organization_slug": { "pattern": "^[a-z0-9][a-z0-9_-]{0,49}$" } },
        "scim": {
            "base_url": "https://sentry.io/api/0/organizations/{organization_slug}/scim/v2",
            "user_filter": "userName eq \"{email}\"",
            "group_members_in_list": true,
            "deprovision": "delete",
            "page_size": 100,
            "content_type": "application/json",
        },
    })
}

fn slack() -> Value {
    json!({
        "id": "slack",
        "name": "Slack",
        "scim": {
            "base_url": "https://api.slack.com/scim/v2",
            "user_lookup": "list",
            "group_members_in_list": false,
            "deprovision": "deactivate",
            "page_size": 1000,
            "content_type": "application/json",
        },
    })
}

/// The connector's folder, beside this crate.
fn folder(id: &str) -> String {
    format!("{}/../{id}", env!("CARGO_MANIFEST_DIR"))
}

/// List accounts, list grants, grant, verify present, revoke, verify absent.
fn lifecycle(run: &Run, want: Grant) {
    all_accounts(&Scim, &run.ctx).unwrap();
    all_grants(&Scim, &run.ctx).unwrap();

    let granted = grant(&run.ctx, want).unwrap().grant.unwrap();

    assert!(verify(&run.ctx, &granted, Expectation::Present));
    assert_eq!(revoke(&run.ctx, &granted), Outcome::Applied);
    assert!(verify(&run.ctx, &granted, Expectation::Absent));

    run.assert_all_used();
}

#[test]
fn sentry_lifecycle_replays() {
    let run = Run::from_fixture(
        &["sentry.io"],
        &[("organization_slug", "acme")],
        fixture(folder("sentry-scim"), "lifecycle"),
    )
    .with_manifest(sentry());

    let want = intent(
        by_email("kari@example.com"),
        ResourceRef {
            kind: "app".into(),
            external_id: "sentry-scim".into(),
            name: String::new(),
        },
        "user",
    );

    lifecycle(&run, want);
}

#[test]
fn slack_lifecycle_replays() {
    let run = Run::from_fixture(&["api.slack.com"], &[], fixture(folder("slack"), "lifecycle")).with_manifest(slack());

    lifecycle(&run, intent(by_email("kari@example.com"), group("S0614TZR7"), "member"));
}

#[test]
fn a_setting_outside_the_manifests_pattern_is_refused() {
    let run = Run::from_fixture(
        &["sentry.io"],
        &[("organization_slug", "Not A Slug")],
        fixture(folder("sentry-scim"), "lifecycle"),
    )
    .with_manifest(sentry());

    let err = all_accounts(&Scim, &run.ctx).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
    assert!(err.message.contains("organization_slug"), "{}", err.message);
}

#[test]
fn group_grants_carry_the_members_email_across_pages() {
    let run = Run::from_fixture(&["api.slack.com"], &[], fixture(folder("slack"), "lifecycle")).with_manifest(slack());

    let grants = all_grants(&Scim, &run.ctx).unwrap();
    let in_group: Vec<_> = grants
        .iter()
        .filter(|g| g.resource.clone().unwrap().kind == "group")
        .collect();

    assert!(!in_group.is_empty());
    assert!(in_group.iter().all(|g| !g.account.clone().unwrap().email.is_empty()));
    assert!(in_group.iter().all(|g| g.state() == GrantState::Active));
}

// --- The generic SCIM app: settings from the connection ------------------

/// scim/manifest.yaml's scim block and config, as the host sends them.
fn generic() -> Value {
    json!({
        "id": "scim",
        "name": "SCIM app",
        "config": { "base_url": { "pattern": "^https://[^\\s/?#]+(/[^\\s?#]*)?$" } },
        "scim": {
            "base_url": "{base_url}",
            "user_lookup": "{user_lookup}",
            "deprovision": "{deprovision}",
            "groups": "{groups}",
        },
    })
}

fn connect(config: &[(&str, &str)]) -> (Ctx, Rc<FakeScim>) {
    let server = Rc::new(FakeScim::default());
    let ctx = Ctx::new(Some(call_context(config, Some(generic()))), server.clone(), None);

    (ctx, server)
}

fn the_app() -> ResourceRef {
    ResourceRef {
        kind: "app".into(),
        external_id: "scim".into(),
        name: String::new(),
    }
}

#[test]
fn the_generic_app_takes_its_settings_from_the_connection() {
    let (ctx, server) = connect(&[("base_url", BASE), ("deprovision", "delete"), ("user_lookup", "list")]);

    let granted = grant(&ctx, intent(by_email("kari@example.com"), the_app(), "user"))
        .unwrap()
        .grant
        .unwrap();

    assert_eq!(revoke(&ctx, &granted), Outcome::Applied);
    assert!(server.users.borrow().is_empty(), "deprovision: delete");
    assert!(!server.seen.borrow().iter().any(|(m, _, _)| m == "PATCH"));
}

#[test]
fn the_generic_app_uses_defaults_for_settings_left_out() {
    let (ctx, server) = connect(&[("base_url", BASE)]);

    let granted = grant(&ctx, intent(by_email("kari@example.com"), the_app(), "user"))
        .unwrap()
        .grant
        .unwrap();

    revoke(&ctx, &granted);

    assert_eq!(only_user(&server)["active"], false, "deprovision: deactivate");
}

#[test]
fn the_generic_app_can_leave_groups_out() {
    let (ctx, _) = connect(&[("base_url", BASE), ("groups", "false")]);

    let err = grant(&ctx, intent(by_email("kari@example.com"), group("g1"), "member")).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn the_generic_app_refuses_an_endpoint_that_isnt_https() {
    let (ctx, _) = connect(&[("base_url", "http://scim.example.com/v2")]);

    let err = all_accounts(&Scim, &ctx).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn the_generic_app_refuses_a_setting_of_the_wrong_kind() {
    let (ctx, _) = connect(&[("base_url", BASE), ("deprovision", "shred")]);

    let err = all_accounts(&Scim, &ctx).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}
