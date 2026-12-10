//! Example answers written from Dash0's OpenAPI schema
//! (dash0.com/docs/api-reference/openapi.json, 2026-12-10), not recorded:
//! replace them with a recording from a real organization when there is one.

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, json as answer};
use wayfold_connector::{AccountStatus, Code, GrantState, all_accounts, all_grants};

use crate::{Dash0, TEAMS_PER_CALL};

const HOSTS: &[&str] = &["api.eu-west-1.aws.dash0.com", "api.europe-west4.gcp.dash0.com"];
const API: &str = "https://api.eu-west-1.aws.dash0.com/api";

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[("region", "eu-west-1")], interactions)
}

fn get(path: &str, body: Value) -> Interaction {
    expect("GET", &format!("{API}{path}"), answer(200, body))
}

fn member(id: &str, email: &str, first: &str, last: &str, role: &str) -> Value {
    json!({
        "kind": "Dash0Member",
        "metadata": {
            "name": email,
            "labels": { "dash0.com/id": id, "dash0.com/userId": format!("u-{id}"), "dash0.com/role": role },
        },
        "spec": { "display": { "email": email, "firstName": first, "lastName": last } },
    })
}

fn invitation(id: &str, email: &str, role: &str) -> Value {
    json!({
        "kind": "Dash0MemberInvitation",
        "metadata": { "name": email, "labels": { "dash0.com/id": id, "dash0.com/role": role } },
        "spec": { "emailAddress": email },
    })
}

fn the_members() -> Value {
    json!([
        member("user_01STEN", "sten@acme.com", "Sten", "Owner", "admin"),
        member("user_01OLA", "ola@acme.com", "Ola", "Nordmann", "member"),
    ])
}

#[test]
fn lists_members_and_invitations() {
    let r = run(vec![
        get("/members", the_members()),
        get(
            "/members/invitations",
            json!([invitation("inv_1", "new@acme.com", "member")]),
        ),
    ]);

    let accounts = all_accounts(&Dash0, &r.ctx).unwrap();
    let emails: Vec<&str> = accounts.iter().map(|a| a.email.as_str()).collect();

    assert_eq!(emails, ["sten@acme.com", "ola@acme.com", "new@acme.com"]);
    assert_eq!(accounts[0].external_id, "user_01STEN");
    assert_eq!(accounts[1].display_name, "Ola Nordmann");
    assert_eq!(accounts[2].status, AccountStatus::Invited as i32);

    r.assert_all_used();
}

#[test]
fn grants_are_roles_and_teams() {
    let r = run(vec![
        get("/members", the_members()),
        get(
            "/members/invitations",
            json!([invitation("inv_1", "new@acme.com", "Admin")]),
        ),
        get(
            "/teams",
            json!([
                // The list has at most five members of each team.
                { "id": "team_1", "name": "Platform", "members": [], "totalMemberCount": 2 },
                { "id": "team_2", "name": "Web", "members": [], "totalMemberCount": 1 },
            ]),
        ),
        get(
            "/teams/team_1",
            json!({ "team": {}, "members": [member("user_01STEN", "sten@acme.com", "Sten", "Owner", "admin"), member("user_01OLA", "ola@acme.com", "Ola", "Nordmann", "member")] }),
        ),
        get(
            "/teams/team_2",
            json!({ "team": {}, "members": [member("user_01OLA", "ola@acme.com", "Ola", "Nordmann", "member")] }),
        ),
    ]);

    let grants = all_grants(&Dash0, &r.ctx).unwrap();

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
            want("sten@acme.com", "organization", "", "admin"),
            want("ola@acme.com", "organization", "", "member"),
            want("new@acme.com", "organization", "", "admin"),
            want("sten@acme.com", "team", "Platform", "member"),
            want("ola@acme.com", "team", "Platform", "member"),
            want("ola@acme.com", "team", "Web", "member"),
        ]
    );

    assert_eq!(grants[2].state, GrantState::Pending as i32);

    r.assert_all_used();
}

#[test]
fn many_teams_take_several_calls() {
    let count = TEAMS_PER_CALL + 1;
    let teams: Vec<Value> = (0..count)
        .map(|i| json!({ "id": format!("team_{i}"), "name": format!("T{i}") }))
        .collect();

    let mut interactions = vec![
        get("/members", json!([])),
        get("/members/invitations", json!([])),
        get("/teams", json!(teams)),
    ];

    for i in 0..TEAMS_PER_CALL {
        interactions.push(get(&format!("/teams/team_{i}"), json!({ "members": [] })));
    }

    // The second call reads the list again, then the last team.
    interactions.push(get("/teams", json!(teams)));
    interactions.push(get(
        &format!("/teams/team_{TEAMS_PER_CALL}"),
        json!({ "members": [member("user_01OLA", "ola@acme.com", "Ola", "Nordmann", "member")] }),
    ));

    let r = run(interactions);
    let grants = all_grants(&Dash0, &r.ctx).unwrap();

    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].resource.as_ref().unwrap().name, format!("T{TEAMS_PER_CALL}"));

    r.assert_all_used();
}

/// As Dash0 answered a made-up token on 2026-12-10.
#[test]
fn a_bad_token_says_what_dash0_said() {
    let r = run(vec![expect(
        "GET",
        &format!("{API}/members"),
        answer(
            401,
            json!({ "error": { "code": 401, "message": "The provided auth token is not known.", "traceId": "6e3923ca6b88b68a5968389976b45380" } }),
        ),
    )]);

    let err = all_accounts(&Dash0, &r.ctx).unwrap_err();

    assert!(
        err.message.contains("The provided auth token is not known."),
        "{}",
        err.message
    );
    assert!(err.hint.unwrap_or_default().contains("Auth Tokens"));
}

#[test]
fn region_picks_the_host() {
    let gcp = Run::new(
        HOSTS,
        &[("region", "europe-west4")],
        vec![
            expect(
                "GET",
                "https://api.europe-west4.gcp.dash0.com/api/members",
                answer(200, json!([])),
            ),
            expect(
                "GET",
                "https://api.europe-west4.gcp.dash0.com/api/members/invitations",
                answer(200, json!([])),
            ),
        ],
    );

    assert!(all_accounts(&Dash0, &gcp.ctx).unwrap().is_empty());
    gcp.assert_all_used();

    for config in [vec![("region", "eu")], vec![]] {
        let r = Run::new(HOSTS, &config, vec![]);

        assert_eq!(all_accounts(&Dash0, &r.ctx).unwrap_err().code, Code::InvalidRequest);
    }
}
