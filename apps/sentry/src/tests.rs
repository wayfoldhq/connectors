//! Example answers written from Sentry's OpenAPI schema
//! (github.com/getsentry/sentry-api-schema, 2026-12-10), not recorded:
//! replace them with a recording from a real organization when there is one.

use serde_json::{Value, json};
use wayfold_connector::replay::{Interaction, Response};
use wayfold_connector::testing::{Run, expect, json as answer};
use wayfold_connector::{AccountStatus, Code, GrantState, all_accounts, all_grants};

use crate::{Sentry, next_cursor};

const HOSTS: &[&str] = &["us.sentry.io", "de.sentry.io"];
const API: &str = "https://us.sentry.io/api/0";

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[("organization_slug", "acme")], interactions)
}

/// Sentry's Link header: always a next link, `results` says if it has any.
fn link(url: &str, next: Option<&str>) -> String {
    let (cursor, results) = match next {
        Some(c) => (c, "true"),
        None => ("100:1:0", "false"),
    };

    format!(
        "<{url}?&cursor=0:0:1>; rel=\"previous\"; results=\"false\"; cursor=\"0:0:1\", <{url}?&cursor={cursor}>; rel=\"next\"; results=\"{results}\"; cursor=\"{cursor}\""
    )
}

fn paged(path: &str, cursor: Option<&str>, body: Value, next: Option<&str>) -> Interaction {
    let url = format!("{API}{path}");
    let mut query = "per_page=100".to_string();

    if let Some(c) = cursor {
        query.push_str(&format!("&cursor={}", c.replace(':', "%3A")));
    }

    let mut response: Response = answer(200, body);
    response.headers.insert("Link".into(), link(&url, next));

    expect("GET", &format!("{url}?{query}"), response)
}

fn members(cursor: Option<&str>, results: Vec<Value>, next: Option<&str>) -> Interaction {
    paged("/organizations/acme/members/", cursor, json!(results), next)
}

fn teams(results: Vec<Value>) -> Interaction {
    let url = format!("{API}/organizations/acme/teams/");
    let mut response: Response = answer(200, json!(results));
    response.headers.insert("Link".into(), link(&url, None));

    expect("GET", &format!("{url}?detailed=0&per_page=100"), response)
}

fn team_members(slug: &str, cursor: Option<&str>, results: Vec<Value>, next: Option<&str>) -> Interaction {
    paged(&format!("/teams/acme/{slug}/members/"), cursor, json!(results), next)
}

fn member(id: &str, email: &str, name: &str, role: &str) -> Value {
    json!({
        "id": id,
        "email": email,
        "name": name,
        "user": { "id": format!("u{id}"), "email": email, "isActive": true },
        "orgRole": role,
        "pending": false,
        "expired": false,
        "inviteStatus": "approved",
    })
}

fn invited(id: &str, email: &str, role: &str, expired: bool, status: &str) -> Value {
    json!({
        "id": id,
        "email": email,
        "name": email,
        "user": null,
        "orgRole": role,
        "pending": true,
        "expired": expired,
        "inviteStatus": status,
    })
}

fn in_team(mut m: Value, team_role: Option<&str>) -> Value {
    m["teamRole"] = json!(team_role);
    m
}

#[test]
fn lists_members_and_live_invitations() {
    let mut gone = member("4", "gone@acme.com", "Gone Person", "member");
    gone["user"]["isActive"] = json!(false);

    let r = run(vec![
        members(
            None,
            vec![
                member("1", "sten@acme.com", "Sten Owner", "owner"),
                member("2", "ola@acme.com", "Ola Nordmann", "member"),
            ],
            Some("100:1:0"),
        ),
        members(
            Some("100:1:0"),
            vec![
                gone,
                invited("5", "new@acme.com", "member", false, "approved"),
                invited("6", "late@acme.com", "member", true, "approved"),
                invited("7", "asking@acme.com", "member", false, "requested_to_join"),
            ],
            None,
        ),
    ]);

    let accounts = all_accounts(&Sentry, &r.ctx).unwrap();
    let emails: Vec<&str> = accounts.iter().map(|a| a.email.as_str()).collect();

    assert_eq!(
        emails,
        ["sten@acme.com", "ola@acme.com", "gone@acme.com", "new@acme.com"]
    );
    assert_eq!(accounts[1].display_name, "Ola Nordmann");
    assert_eq!(accounts[2].status, AccountStatus::Suspended as i32);
    assert_eq!(accounts[3].status, AccountStatus::Invited as i32);
    assert_eq!(
        accounts[3].display_name, "",
        "Sentry names someone without an account by their email"
    );

    r.assert_all_used();
}

#[test]
fn grants_are_roles_and_teams_other_than_owners_and_managers() {
    let sten = member("1", "sten@acme.com", "Sten Owner", "owner");
    let ola = member("2", "ola@acme.com", "Ola Nordmann", "member");
    let per = member("3", "per@acme.com", "Per Admin", "admin");
    let kim = member("4", "kim@acme.com", "Kim Manager", "manager");
    let new = invited("5", "new@acme.com", "member", false, "approved");

    let r = run(vec![
        members(
            None,
            vec![sten.clone(), ola.clone(), per.clone(), kim.clone(), new.clone()],
            None,
        ),
        teams(vec![
            json!({ "id": "10", "slug": "backend", "name": "Backend" }),
            json!({ "id": "11", "slug": "web", "name": "" }),
        ]),
        team_members(
            "backend",
            None,
            vec![
                in_team(sten, None),
                in_team(ola.clone(), None),
                in_team(per, None),
                in_team(kim, Some("admin")),
            ],
            None,
        ),
        team_members("web", None, vec![in_team(ola, Some("admin"))], Some("100:1:0")),
        team_members("web", Some("100:1:0"), vec![in_team(new, None)], None),
    ]);

    let grants = all_grants(&Sentry, &r.ctx).unwrap();

    let found: Vec<(String, String, String, String)> = grants
        .iter()
        .map(|g| {
            let a = g.account.as_ref().unwrap();
            let r = g.resource.as_ref().unwrap();

            (a.email.clone(), r.kind.clone(), r.name.clone(), g.role.clone())
        })
        .collect();

    let want = |who: &str, kind: &str, name: &str, role: &str| {
        (who.to_string(), kind.to_string(), name.to_string(), role.to_string())
    };

    assert_eq!(
        found,
        [
            want("sten@acme.com", "organization", "", "owner"),
            want("ola@acme.com", "organization", "", "member"),
            want("per@acme.com", "organization", "", "admin"),
            want("kim@acme.com", "organization", "", "manager"),
            want("new@acme.com", "organization", "", "member"),
            want("ola@acme.com", "team", "Backend", "contributor"),
            want("per@acme.com", "team", "Backend", "admin"),
            want("ola@acme.com", "team", "web", "admin"),
            want("new@acme.com", "team", "web", "contributor"),
        ]
    );

    assert_eq!(grants[4].state, GrantState::Pending as i32);
    assert_eq!(grants[8].state, GrantState::Pending as i32);

    r.assert_all_used();
}

#[test]
fn reads_the_next_cursor_from_link() {
    let url = "https://us.sentry.io/api/0/organizations/acme/members/";

    assert_eq!(next_cursor(Some(&link(url, Some("100:1:0")))), "100:1:0");
    assert_eq!(next_cursor(Some(&link(url, None))), "");
    assert_eq!(next_cursor(None), "");
}

/// As Sentry answered a made-up token on 2026-12-10, in both regions.
#[test]
fn a_bad_token_says_what_sentry_said() {
    let r = run(vec![expect(
        "GET",
        &format!("{API}/organizations/acme/members/?per_page=100"),
        answer(401, json!({ "detail": "Invalid token" })),
    )]);

    let err = all_accounts(&Sentry, &r.ctx).unwrap_err();

    assert!(err.message.contains("Invalid token"), "{}", err.message);
    assert!(err.hint.unwrap_or_default().contains("member:read"));
}

#[test]
fn settings_are_checked() {
    let de = Run::new(
        HOSTS,
        &[("organization_slug", "acme"), ("region", "de")],
        vec![expect(
            "GET",
            "https://de.sentry.io/api/0/organizations/acme/members/?per_page=100",
            answer(200, json!([])),
        )],
    );

    assert!(all_accounts(&Sentry, &de.ctx).unwrap().is_empty());
    de.assert_all_used();

    let eu = Run::new(
        HOSTS,
        &[("organization_slug", "acme"), ("region", "eu")],
        vec![expect(
            "GET",
            "https://de.sentry.io/api/0/organizations/acme/members/?per_page=100",
            answer(200, json!([])),
        )],
    );

    assert!(all_accounts(&Sentry, &eu.ctx).unwrap().is_empty());
    eu.assert_all_used();

    for config in [
        vec![("organization_slug", "acme"), ("region", "asia")],
        vec![("organization_slug", "https://sentry.io/acme")],
        vec![],
    ] {
        let r = Run::new(HOSTS, &config, vec![]);

        assert_eq!(all_accounts(&Sentry, &r.ctx).unwrap_err().code, Code::InvalidRequest);
    }
}
