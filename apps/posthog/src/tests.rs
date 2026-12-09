//! Example answers written from PostHog's OpenAPI schema
//! (us.posthog.com/api/schema/, 2026-12-10), not recorded: replace them with
//! a recording from a real organization when there is one.

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, json as answer};
use wayfold_connector::{AccountStatus, Code, GrantState, all_accounts, all_grants};

use crate::PostHog;

const HOSTS: &[&str] = &["us.posthog.com", "eu.posthog.com"];
const API: &str = "https://us.posthog.com/api";
const ORG: &str = "0193a5f2-1111-7000-8000-000000000001";

fn run(config: &[(&str, &str)], interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, config, interactions)
}

fn with_org(interactions: Vec<Interaction>) -> Run {
    run(&[("organization_id", ORG)], interactions)
}

fn page(results: Vec<Value>, more: bool) -> Value {
    let next = if more {
        json!(format!("{API}/organizations/{ORG}/members/?limit=100&offset=100"))
    } else {
        Value::Null
    };

    json!({ "count": results.len(), "next": next, "previous": null, "results": results })
}

fn member(id: &str, first: &str, last: &str, email: &str, level: u8) -> Value {
    json!({
        "id": id,
        "user": { "id": 1, "uuid": "u-".to_string() + id, "first_name": first, "last_name": last, "email": email, "type": "human" },
        "level": level,
        "joined_at": "2026-01-02T09:00:00Z",
        "is_2fa_enabled": true,
        "has_social_auth": false,
    })
}

fn invite(id: &str, email: &str, level: u8, expired: bool) -> Value {
    json!({ "id": id, "target_email": email, "first_name": "", "level": level, "is_expired": expired })
}

fn members(offset: usize, results: Vec<Value>, more: bool) -> Interaction {
    expect(
        "GET",
        &format!("{API}/organizations/{ORG}/members/?limit=100&offset={offset}&order=joined_at"),
        answer(200, page(results, more)),
    )
}

fn invites(results: Vec<Value>) -> Interaction {
    expect(
        "GET",
        &format!("{API}/organizations/{ORG}/invites/?limit=100&offset=0"),
        answer(200, page(results, false)),
    )
}

fn entry(team: i64, name: &str, level: &str, source: &str) -> Value {
    json!({
        "team_id": team,
        "team_name": name,
        "access_level": level,
        "resolved": { "access_level": level, "source": source, "source_subject": null },
    })
}

fn the_members() -> Vec<Interaction> {
    vec![
        members(
            0,
            vec![
                member("m1", "Sten", "Owner", "sten@acme.com", 15),
                member("m2", "Ola", "Nordmann", "ola@acme.com", 1),
            ],
            true,
        ),
        members(
            2,
            vec![
                member("m3", "Kari", "", "kari@acme.com", 1),
                member("m4", "Per", "Admin", "per@acme.com", 8),
            ],
            false,
        ),
    ]
}

#[test]
fn lists_members_and_live_invitations() {
    let mut interactions = vec![expect(
        "GET",
        &format!("{API}/organizations/?limit=100"),
        answer(200, json!({ "results": [{ "id": ORG, "name": "Acme" }] })),
    )];

    interactions.extend(the_members());
    interactions.push(invites(vec![
        invite("i1", "new@acme.com", 1, false),
        invite("i2", "old@acme.com", 8, true),
    ]));

    let r = run(&[], interactions);
    let accounts = all_accounts(&PostHog, &r.ctx).unwrap();

    let emails: Vec<&str> = accounts.iter().map(|a| a.email.as_str()).collect();

    assert_eq!(
        emails,
        [
            "sten@acme.com",
            "ola@acme.com",
            "kari@acme.com",
            "per@acme.com",
            "new@acme.com"
        ]
    );
    assert_eq!(accounts[1].display_name, "Ola Nordmann");
    assert_eq!(accounts[2].display_name, "Kari");
    assert_eq!(accounts[4].status, AccountStatus::Invited as i32);

    r.assert_all_used();
}

#[test]
fn grants_are_levels_and_project_access_other_than_admins() {
    let mut interactions = the_members();

    interactions.push(invites(vec![invite("i1", "new@acme.com", 8, false)]));
    interactions.push(expect(
        "GET",
        &format!("{API}/organizations/{ORG}/members/project_access/"),
        answer(
            200,
            json!({ "results": [
                // The owner's access to every project is the organization role.
                { "organization_membership_id": "m1", "projects": [entry(1, "Web", "admin", "org_admin")] },
                // Ola: the project default on Web, a member rule making him admin of App.
                { "organization_membership_id": "m2", "projects": [entry(1, "Web", "member", "resource"), entry(2, "App", "admin", "object")] },
                // Kari: shut out of Web.
                { "organization_membership_id": "m3", "projects": [entry(1, "Web", "none", "object")] },
            ] }),
        ),
    ));

    let r = with_org(interactions);
    let grants = all_grants(&PostHog, &r.ctx).unwrap();

    let found: Vec<(String, String, String, String)> = grants
        .iter()
        .map(|g| {
            let a = g.account.as_ref().unwrap();
            let r = g.resource.as_ref().unwrap();
            let who = if a.email.is_empty() {
                a.external_id.clone()
            } else {
                a.email.clone()
            };

            (who, r.kind.clone(), r.name.clone(), g.role.clone())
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
            want("kari@acme.com", "organization", "", "member"),
            want("per@acme.com", "organization", "", "admin"),
            want("new@acme.com", "organization", "", "admin"),
            want("m2", "project", "Web", "member"),
            want("m2", "project", "App", "admin"),
        ]
    );

    assert_eq!(grants[4].state, GrantState::Pending as i32);

    r.assert_all_used();
}

#[test]
fn several_organizations_need_organization_id() {
    let r = run(
        &[],
        vec![expect(
            "GET",
            &format!("{API}/organizations/?limit=100"),
            answer(
                200,
                json!({ "results": [{ "id": ORG, "name": "Acme" }, { "id": "0193a5f2-2222-7000-8000-000000000002", "name": "Side" }] }),
            ),
        )],
    );

    let err = all_accounts(&PostHog, &r.ctx).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
    assert!(err.message.contains("Acme (0193a5f2-1111"), "{}", err.message);
}

/// As PostHog answered a made-up key on 2026-12-10.
#[test]
fn a_bad_key_says_what_posthog_said() {
    let r = with_org(vec![expect(
        "GET",
        &format!("{API}/organizations/{ORG}/members/?limit=100&offset=0&order=joined_at"),
        answer(
            401,
            json!({ "type": "authentication_error", "code": "authentication_failed", "detail": "Personal API key found in request Authorization header is invalid." }),
        ),
    )]);

    let err = all_accounts(&PostHog, &r.ctx).unwrap_err();

    assert!(
        err.message
            .contains("Personal API key found in request Authorization header is invalid."),
        "{}",
        err.message
    );
    assert!(err.hint.unwrap_or_default().contains("Personal API keys"));
}

#[test]
fn region_picks_the_cloud() {
    let eu = run(
        &[("organization_id", ORG), ("region", "eu")],
        vec![
            expect(
                "GET",
                &format!("https://eu.posthog.com/api/organizations/{ORG}/members/?limit=100&offset=0&order=joined_at"),
                answer(200, json!({ "next": null, "results": [] })),
            ),
            expect(
                "GET",
                &format!("https://eu.posthog.com/api/organizations/{ORG}/invites/?limit=100&offset=0"),
                answer(200, json!({ "next": null, "results": [] })),
            ),
        ],
    );

    assert!(all_accounts(&PostHog, &eu.ctx).unwrap().is_empty());
    eu.assert_all_used();

    let bad = run(&[("organization_id", ORG), ("region", "asia")], vec![]);

    assert_eq!(all_accounts(&PostHog, &bad.ctx).unwrap_err().code, Code::InvalidRequest);

    let not_a_uuid = run(&[("organization_id", "acme")], vec![]);

    assert_eq!(
        all_accounts(&PostHog, &not_a_uuid.ctx).unwrap_err().code,
        Code::InvalidRequest
    );
}
