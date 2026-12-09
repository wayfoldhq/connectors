//! Shapes follow Microsoft Graph v1.0 (learn.microsoft.com, 2026-10-17).

use serde_json::{Value, json};
use wayfold_connector::pb::{ConsentType, DiscoverySource};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, empty, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, AccountStatus, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState,
    Outcome, ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts,
    all_discovered_apps, all_grants,
};

use crate::EntraId;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const TENANT: &str = "6a1c3f0e-2b7d-4c59-9e81-3f4d5a6b7c8d";
const G: &str = "https://graph.microsoft.com/v1.0";
const USER_SELECT: &str = "id,userPrincipalName,mail,displayName,accountEnabled,userType,externalUserState";
const GROUP_SELECT: &str =
    "id,displayName,groupTypes,mailEnabled,securityEnabled,onPremisesSyncEnabled,isAssignableToRole";
const ENG: &str = "22222222-bbbb-4bbb-8bbb-000000000001";

const HOSTS: &[&str] = &["graph.microsoft.com"];
const CONFIG: &[(&str, &str)] = &[("tenant_id", TENANT)];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, CONFIG, interactions)
}

fn from_fixture(name: &str) -> Run {
    Run::from_fixture(HOSTS, CONFIG, fixture(DIR, name))
}

fn get(url: &str, body: Value) -> Interaction {
    expect("GET", url, answer(200, body))
}

fn not_found(url: &str) -> Interaction {
    expect("GET", url, answer(404, json!({ "error": { "message": "not found" } })))
}

fn user_url(key: &str) -> String {
    format!("{G}/users/{key}?$select={USER_SELECT}")
}

fn group_url() -> String {
    format!("{G}/groups/{ENG}?$select={GROUP_SELECT}")
}

fn user(id: &str, email: &str, account_enabled: bool) -> Value {
    json!({
        "id": id,
        "userPrincipalName": email,
        "mail": email,
        "displayName": email.split('@').next().unwrap(),
        "accountEnabled": account_enabled,
        "userType": "Member",
        "externalUserState": null,
    })
}

fn kari() -> Value {
    user("u-kari", "kari@example.com", true)
}

fn group(extra: Value) -> Value {
    let mut g = json!({
        "id": ENG,
        "displayName": "Engineering",
        "groupTypes": [],
        "mailEnabled": false,
        "securityEnabled": true,
        "onPremisesSyncEnabled": null,
        "isAssignableToRole": false,
    });

    for (key, value) in extra.as_object().unwrap() {
        g[key] = value.clone();
    }

    g
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn resource(kind: &str, id: &str) -> ResourceRef {
    ResourceRef {
        kind: kind.into(),
        external_id: id.into(),
        name: String::new(),
    }
}

fn grant_of(account: AccountRef, resource: ResourceRef, role: &str) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(resource),
        role: role.into(),
        state: GrantState::Active as i32,
        ..Default::default()
    }
}

fn group_grant(email: &str) -> Grant {
    grant_of(by_email(email), resource("group", ENG), "member")
}

fn tenant_grant(email: &str) -> Grant {
    grant_of(by_email(email), resource("tenant", TENANT), "user")
}

fn grant(r: &Run, grant: Grant) -> Result<GrantResponse, Error> {
    let req = GrantRequest {
        grant: Some(grant),
        ..Default::default()
    };

    EntraId.grant(&r.ctx, &req)
}

fn revoke(r: &Run, grant: Grant) -> Result<RevokeResponse, Error> {
    let req = RevokeRequest {
        grant: Some(grant),
        ..Default::default()
    };

    EntraId.revoke(&r.ctx, &req)
}

fn verify(r: &Run, grant: &Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(grant.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    EntraId.verify(&r.ctx, &req).unwrap()
}

fn outcome_of_grant(result: Result<GrantResponse, Error>) -> Outcome {
    result.unwrap().outcome()
}

fn outcome_of_revoke(result: Result<RevokeResponse, Error>) -> Outcome {
    result.unwrap().outcome()
}

// The scenario's lifecycle: list, add Kari to Engineering, verify, remove,
// verify.

#[test]
fn the_lifecycle_fixture_replays() {
    let r = from_fixture("lifecycle");

    let accounts = all_accounts(&EntraId, &r.ctx).unwrap();

    assert_eq!(accounts.len(), 4);
    assert_eq!(accounts[1].status(), AccountStatus::Suspended);

    // A guest: no email from the #EXT# sign-in name, but the mail is theirs.
    assert_eq!(accounts[3].email, "anna@partner.io");
    assert_eq!(accounts[3].status(), AccountStatus::Invited);

    let grants = all_grants(&EntraId, &r.ctx).unwrap();

    // Ola is disabled: no sign-in grant.
    assert!(
        grants
            .iter()
            .all(|g| g.account.as_ref().unwrap().email != "ola@example.com" || g.role != "user")
    );
    assert!(grants.iter().any(|g| g.role == "member"));

    let result = grant(&r, group_grant("kari@example.com")).unwrap();

    assert_eq!(result.outcome(), Outcome::Applied);

    let granted = result.grant.unwrap();

    assert!(verify(&r, &granted, Expectation::Present).matches);
    assert_eq!(outcome_of_revoke(revoke(&r, granted.clone())), Outcome::Applied);
    assert!(verify(&r, &granted, Expectation::Absent).matches);

    r.assert_all_used();
}

// Discovery.

#[test]
fn discovery_reports_third_party_apps_with_their_signals() {
    let r = from_fixture("discovery");
    let apps = all_discovered_apps(&EntraId, &r.ctx, None).unwrap();

    r.assert_all_used();

    // Microsoft's apps, the tenant's own app, managed identities and apps with no signal are left out.
    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();

    assert_eq!(names, ["Notion", "Slack", "CloudBackup Pro"]);

    let notion = &apps[0];

    assert_eq!(notion.external_id, "aaaaaaaa-0000-4000-8000-000000000003");
    assert_eq!(notion.publisher, "Notion Labs, Inc.");
    assert!(notion.verified_publisher);
    assert_eq!(notion.domains, ["notion.so"]);
    assert_eq!(notion.sources, [DiscoverySource::Consent as i32]);
    assert_eq!(notion.consent(), ConsentType::User);
    assert_eq!(notion.scopes, ["User.Read", "offline_access", "openid"]);
    assert_eq!(notion.user_count, 2);

    let mut emails: Vec<&str> = notion.users.iter().map(|u| u.email.as_str()).collect();
    emails.sort();

    assert_eq!(emails, ["kari@example.com", "ola@example.com"]);

    let slack = &apps[1];

    assert_eq!(slack.sources, [DiscoverySource::Sso as i32]);
    assert_eq!(slack.domains, ["slack.com", "example.slack.com"]);
    assert_eq!(slack.user_count, 1);
    assert!(!slack.verified_publisher);
    assert_eq!(slack.users[0].email, "sten@example.com");

    let backup = &apps[2];

    assert_eq!(backup.sources, [DiscoverySource::AppPermission as i32]);
    assert_eq!(backup.scopes, ["Directory.Read.All", "User.Read.All"]);
    assert_eq!(backup.domains, ["app.cloudbackup.example"]);
    assert_eq!(backup.user_count, 0);
}

#[test]
fn discovery_pages_carry_the_directory_in_the_cursor() {
    use crate::Connection;

    let r = from_fixture("discovery");
    let c = Connection::new(&r.ctx).unwrap();

    let mut names = Vec::new();
    let mut cursor = Vec::new();
    let mut pages = 0;

    // One app per page: the directory is read once, role names once.
    loop {
        let page = c.discover(&cursor, 1).unwrap();

        names.extend(page.apps.into_iter().map(|a| a.name));
        cursor = page.next_cursor;
        pages += 1;

        if cursor.is_empty() {
            break;
        }
    }

    r.assert_all_used();

    assert_eq!(names, ["Notion", "Slack", "CloudBackup Pro"]);
    assert_eq!(pages, 4);
}

// Groups.

#[test]
fn adding_an_existing_member_is_a_no_op() {
    let r = run(vec![
        get(&user_url("kari%40example.com"), kari()),
        get(&group_url(), group(json!({}))),
        expect(
            "POST",
            &format!("{G}/groups/{ENG}/members/$ref"),
            answer(
                400,
                json!({ "error": { "code": "Request_BadRequest", "message": "One or more added object references already exist for the following modified properties: 'members'." } }),
            ),
        ),
    ]);

    assert_eq!(
        outcome_of_grant(grant(&r, group_grant("kari@example.com"))),
        Outcome::NoChange
    );

    r.assert_all_used();
}

#[test]
fn refuses_to_change_read_only_groups() {
    let cases = [
        ("dynamic", json!({ "groupTypes": ["DynamicMembership"] }), "rule-based"),
        (
            "on-premises synced",
            json!({ "onPremisesSyncEnabled": true }),
            "on-premises",
        ),
        ("role-assignable", json!({ "isAssignableToRole": true }), "admin roles"),
        (
            "distribution",
            json!({ "mailEnabled": true, "securityEnabled": false }),
            "Exchange",
        ),
    ];

    for (name, extra, reason) in cases {
        let r = run(vec![
            get(&user_url("kari%40example.com"), kari()),
            get(&group_url(), group(extra)),
        ]);

        let err = grant(&r, group_grant("kari@example.com")).unwrap_err();

        assert_eq!(err.code, Code::Unsupported, "{name}");
        assert!(err.message.contains(reason), "{name}: {}", err.message);
        assert!(err.hint.is_some(), "{name}");
    }
}

#[test]
fn removing_someone_who_isnt_a_member_is_a_no_op() {
    let r = run(vec![
        get(&user_url("kari%40example.com"), kari()),
        get(&group_url(), group(json!({}))),
        expect(
            "DELETE",
            &format!("{G}/groups/{ENG}/members/u-kari/$ref"),
            answer(404, json!({ "error": { "message": "does not exist" } })),
        ),
    ]);

    assert_eq!(
        outcome_of_revoke(revoke(&r, group_grant("kari@example.com"))),
        Outcome::NoChange
    );

    r.assert_all_used();
}

#[test]
fn finds_people_by_mail_when_it_differs_from_their_sign_in_name() {
    let r = run(vec![
        not_found(&user_url("kari.n%40example.com")),
        get(
            &format!("{G}/users?$filter=mail eq 'kari.n@example.com'&$select={USER_SELECT}"),
            json!({ "value": [kari()] }),
        ),
        get(&group_url(), group(json!({}))),
        expect("POST", &format!("{G}/groups/{ENG}/members/$ref"), empty(204)),
    ]);

    let result = grant(&r, group_grant("kari.n@example.com")).unwrap();

    assert_eq!(result.outcome(), Outcome::Applied);
    assert_eq!(result.grant.unwrap().account.unwrap().external_id, "u-kari");

    r.assert_all_used();
}

// Sign-in access.

#[test]
fn offboarding_disables_the_account_and_revokes_sessions() {
    let r = run(vec![
        get(&user_url("kari%40example.com"), kari()),
        expect_body(
            "PATCH",
            &format!("{G}/users/u-kari"),
            json!({ "accountEnabled": false }),
            empty(204),
        ),
        expect(
            "POST",
            &format!("{G}/users/u-kari/revokeSignInSessions"),
            answer(200, json!({ "value": true })),
        ),
    ]);

    assert_eq!(
        outcome_of_revoke(revoke(&r, tenant_grant("kari@example.com"))),
        Outcome::Applied
    );

    r.assert_all_used();
}

#[test]
fn an_already_disabled_account_is_a_no_op() {
    let r = run(vec![get(
        &user_url("kari%40example.com"),
        user("u-kari", "kari@example.com", false),
    )]);

    assert_eq!(
        outcome_of_revoke(revoke(&r, tenant_grant("kari@example.com"))),
        Outcome::NoChange
    );

    r.assert_all_used();
}

#[test]
fn admins_cant_be_disabled_by_the_app_and_the_hint_says_where_to_do_it() {
    let r = run(vec![
        get(
            &user_url("sten%40example.com"),
            user("u-sten", "sten@example.com", true),
        ),
        expect(
            "PATCH",
            &format!("{G}/users/u-sten"),
            answer(
                403,
                json!({ "error": { "code": "Authorization_RequestDenied", "message": "Insufficient privileges to complete the operation." } }),
            ),
        ),
    ]);

    let err = revoke(&r, tenant_grant("sten@example.com")).unwrap_err();

    assert_eq!(err.code, Code::PermissionDenied);
    assert!(err.message.contains("Insufficient privileges"), "{}", err.message);
    assert!(err.hint.unwrap().contains("Entra admin center"));
}

#[test]
fn re_enables_an_existing_account_but_never_creates_one() {
    let enable = run(vec![
        get(&user_url("ola%40example.com"), user("u-ola", "ola@example.com", false)),
        expect_body(
            "PATCH",
            &format!("{G}/users/u-ola"),
            json!({ "accountEnabled": true }),
            empty(204),
        ),
    ]);

    assert_eq!(
        outcome_of_grant(grant(&enable, tenant_grant("ola@example.com"))),
        Outcome::Applied
    );

    enable.assert_all_used();

    let missing = run(vec![
        not_found(&user_url("new%40example.com")),
        get(
            &format!("{G}/users?$filter=mail eq 'new@example.com'&$select={USER_SELECT}"),
            json!({ "value": [] }),
        ),
    ]);

    let err = grant(&missing, tenant_grant("new@example.com")).unwrap_err();

    assert_eq!(err.code, Code::Unsupported);

    missing.assert_all_used();
}

#[test]
fn refuses_other_tenants_and_wrong_roles() {
    let r = run(Vec::new());

    let other = grant_of(
        by_email("kari@example.com"),
        resource("tenant", "00000000-0000-0000-0000-000000000000"),
        "user",
    );

    assert_eq!(revoke(&r, other).unwrap_err().code, Code::InvalidRequest);

    let mut owner = group_grant("kari@example.com");
    owner.role = "owner".into();

    assert_eq!(grant(&r, owner).unwrap_err().code, Code::InvalidRequest);
}

#[test]
fn refuses_a_tenant_id_that_isnt_a_guid() {
    let r = Run::new(HOSTS, &[("tenant_id", "contoso.onmicrosoft.com")], Vec::new());

    let err = EntraId.list_grants(&r.ctx, &[]).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}
