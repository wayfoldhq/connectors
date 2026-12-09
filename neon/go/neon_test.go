package main

import (
	"errors"
	"strings"
	"testing"

	"wayfold.dev/sdk"
	"wayfold.dev/sdk/replay"
	"wayfold.dev/sdk/sdktest"
)

// The connector's folder: manifest, fixtures, scenario.
const dir = ".."

const (
	org      = "org-morning-bread-81040908"
	base     = "https://console.neon.tech/api/v2/organizations/" + org
	projects = "https://console.neon.tech/api/v2/projects"
	project  = "small-sound-12345678"
)

var (
	hosts  = []string{"console.neon.tech"}
	config = map[string]string{"org_id": org}

	organization = &sdk.ResourceRef{Kind: "organization", ExternalId: org}
	projectRef   = &sdk.ResourceRef{Kind: "project", ExternalId: project}
)

func run(t *testing.T, interactions ...replay.Interaction) *sdktest.Run {
	return sdktest.New(t, hosts, config, interactions...)
}

func fromFixture(t *testing.T, name string) *sdktest.Run {
	return sdktest.FromFixture(t, hosts, config, sdktest.Fixture(t, dir, name))
}

func memberJSON(id string, email string, role string, extra map[string]string) map[string]any {
	user := map[string]any{"email": email}

	for key, value := range extra {
		user[key] = value
	}

	return map[string]any{
		"member": map[string]any{"id": id, "user_id": "u-" + id, "org_id": org, "role": role},
		"user":   user,
	}
}

func invitationJSON(id string, email string, role string) map[string]any {
	return map[string]any{"id": id, "email": email, "org_id": org, "role": role}
}

func getMembers(cursor string, next string, members ...map[string]any) replay.Interaction {
	url := base + "/members?limit=100"

	if cursor != "" {
		url += "&cursor=" + cursor
	}

	body := map[string]any{"members": members, "pagination": map[string]any{}}

	if next != "" {
		body["pagination"] = map[string]any{"next": next}
	}

	return sdktest.Expect("GET", url, sdktest.JSON(200, body))
}

func getInvitations(invitations ...map[string]any) replay.Interaction {
	return sdktest.Expect("GET", base+"/invitations", sdktest.JSON(200, map[string]any{"invitations": invitations}))
}

func orgGrant(email string, role string) *sdk.Grant {
	return &sdk.Grant{Account: &sdk.AccountRef{Email: email}, Resource: organization, Role: role}
}

func grant(t *testing.T, r *sdktest.Run, want *sdk.Grant) (*sdk.GrantResponse, *sdk.Error) {
	t.Helper()

	res, err := (&Neon{}).Grant(r.Ctx, &sdk.GrantRequest{Grant: want})
	if err != nil {
		return nil, sdk.AsError(err)
	}

	return res, nil
}

func revoke(t *testing.T, r *sdktest.Run, g *sdk.Grant) (*sdk.RevokeResponse, *sdk.Error) {
	t.Helper()

	res, err := (&Neon{}).Revoke(r.Ctx, &sdk.RevokeRequest{Grant: g})
	if err != nil {
		return nil, sdk.AsError(err)
	}

	return res, nil
}

func verify(t *testing.T, r *sdktest.Run, g *sdk.Grant, expectation sdk.Expectation) *sdk.VerifyResponse {
	t.Helper()

	res, err := sdk.VerifyGrant(&Neon{}, r.Ctx, &sdk.VerifyRequest{Grant: g, Expectation: expectation})
	if err != nil {
		t.Fatal(err)
	}

	return res
}

func TestPagesThroughMembersAndSkipsAcceptedInvitations(t *testing.T) {
	r := run(t,
		getInvitations(invitationJSON("i1", "kari@example.com", "viewer"), invitationJSON("i2", "ola@example.com", "editor")),
		getMembers("", "c2", memberJSON("m1", "sten@example.com", "admin", nil)),
		getMembers("c2", "", memberJSON("m2", "Ola@Example.com", "editor", map[string]string{"deactivated_at": "2026-09-01T00:00:00Z"})),
	)

	accounts, err := sdk.AllAccounts(&Neon{}, r.Ctx)
	if err != nil {
		t.Fatal(err)
	}

	got := []string{}

	for _, a := range accounts {
		got = append(got, a.GetExternalId()+" "+a.GetEmail()+" "+a.GetStatus().String())
	}

	want := []string{
		"m1 sten@example.com ACCOUNT_STATUS_ACTIVE",
		"m2 Ola@Example.com ACCOUNT_STATUS_SUSPENDED",
		"i1 kari@example.com ACCOUNT_STATUS_INVITED",
	}

	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Errorf("accounts:\n%s\nwant:\n%s", strings.Join(got, "\n"), strings.Join(want, "\n"))
	}

	r.AssertAllUsed(t)
}

func TestStopsOnARepeatingCursor(t *testing.T) {
	m := memberJSON("m1", "sten@example.com", "admin", nil)
	r := run(t, getInvitations(), getMembers("", "same", m), getMembers("same", "same", m))

	_, err := sdk.AllGrants(&Neon{}, r.Ctx)

	if err == nil || !strings.Contains(err.Error(), "same members cursor") {
		t.Fatalf("want the repeating-cursor error, got %v", err)
	}
}

func TestInvitesANewPerson(t *testing.T) {
	r := run(t,
		getMembers("", "", memberJSON("m1", "sten@example.com", "admin", nil)),
		getInvitations(),
		sdktest.ExpectBody("POST", base+"/invitations",
			map[string]any{"invitations": []map[string]string{{"email": "kari@example.com", "role": "editor"}}},
			sdktest.JSON(200, map[string]any{"invitations": []any{invitationJSON("i9", "kari@example.com", "editor")}})),
	)

	res, err := grant(t, r, orgGrant("kari@example.com", "editor"))
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.PendingAccept || res.GetGrant().GetAccount().GetExternalId() != "i9" || res.GetGrant().GetState() != sdk.GrantPending {
		t.Errorf("unexpected result: %v", res)
	}

	if len(r.Log) != 1 || r.Log[0].GetMessage() != "invited member" {
		t.Errorf("want one log record for the invitation, got %v", r.Log)
	}

	r.AssertAllUsed(t)
}

func TestGrantingAnExistingRoleIsANoOp(t *testing.T) {
	r := run(t, getMembers("", "", memberJSON("m1", "sten@example.com", "admin", nil)))

	res, err := grant(t, r, orgGrant("STEN@example.com", "admin"))
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.NoChange {
		t.Errorf("want no change, got %v", res.GetOutcome())
	}
}

func TestAMatchingPendingInvitationIsANoOpAndADifferentRoleConflicts(t *testing.T) {
	setup := func() *sdktest.Run {
		return run(t, getMembers("", ""), getInvitations(invitationJSON("i1", "kari@example.com", "viewer")))
	}

	res, err := grant(t, setup(), orgGrant("kari@example.com", "viewer"))
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.NoChange {
		t.Errorf("want no change, got %v", res.GetOutcome())
	}

	_, err = grant(t, setup(), orgGrant("kari@example.com", "admin"))

	if err == nil || err.Code != sdk.Conflict {
		t.Errorf("want a conflict, got %v", err)
	}
}

func TestAnOrganizationKeyThatCannotInviteGetsAHint(t *testing.T) {
	r := run(t,
		getMembers("", ""),
		getInvitations(),
		sdktest.Expect("POST", base+"/invitations", sdktest.JSON(403, map[string]string{"code": "", "message": "action is not allowed for organization API keys"})),
	)

	_, err := grant(t, r, orgGrant("kari@example.com", "editor"))

	if err == nil || err.Code != sdk.PermissionDenied || !strings.Contains(err.Hint, "personal API key") {
		t.Errorf("want permission denied with the key hint, got %+v", err)
	}
}

func TestAnOrganizationKeyGetsTheHintWhenNeonAnswers404(t *testing.T) {
	r := run(t,
		getMembers("", "", memberJSON("m1", "sten@example.com", "admin", nil)),
		getInvitations(),
		sdktest.Expect("POST", base+"/invitations", sdktest.JSON(404, map[string]string{"code": "", "message": "This endpoint requires a personal API key. Organization API keys are not supported."})),
	)

	_, err := grant(t, r, orgGrant("kari@example.com", "editor"))

	if err == nil || !strings.Contains(err.Hint, "personal API key of an organization admin") {
		t.Errorf("want the key hint, got %+v", err)
	}
}

func TestRevokingAPendingInvitationIsUnsupported(t *testing.T) {
	r := run(t, getMembers("", ""), getInvitations(invitationJSON("i1", "kari@example.com", "viewer")))

	_, err := revoke(t, r, orgGrant("kari@example.com", "viewer"))

	if err == nil || err.Code != sdk.Unsupported || err.Hint == "" {
		t.Errorf("want unsupported with a hint, got %+v", err)
	}
}

func TestRevokingSomeoneWhoIsNotThereIsANoOp(t *testing.T) {
	r := run(t, getMembers("", ""), getInvitations())

	res, err := revoke(t, r, orgGrant("gone@example.com", "viewer"))
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.NoChange {
		t.Errorf("want no change, got %v", res.GetOutcome())
	}
}

func TestRefusesOtherOrganizations(t *testing.T) {
	r := run(t)
	other := orgGrant("kari@example.com", "viewer")
	other.Resource = &sdk.ResourceRef{Kind: "organization", ExternalId: "org-other"}

	_, err := grant(t, r, other)

	if err == nil || err.Code != sdk.InvalidRequest {
		t.Errorf("want invalid request, got %v", err)
	}
}

func TestRejectsMalformedResponses(t *testing.T) {
	r := run(t, getInvitations(), sdktest.Expect("GET", base+"/members?limit=100", sdktest.JSON(200, map[string]any{"members": []any{map[string]any{"member": map[string]any{"id": 1}}}})))

	_, err := sdk.AllGrants(&Neon{}, r.Ctx)

	if err == nil || !strings.Contains(err.Error(), "Unexpected response") {
		t.Errorf("want an unexpected-response error, got %v", err)
	}
}

func TestOnboardingInvitesAndVerifySeesThePendingInvitation(t *testing.T) {
	r := fromFixture(t, "onboard")

	res, err := grant(t, r, orgGrant("new.hire@example.com", "editor"))
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.PendingAccept {
		t.Fatalf("want pending accept, got %v", res.GetOutcome())
	}

	verified := verify(t, r, res.GetGrant(), sdk.ExpectPresent)

	if !verified.GetMatches() || verified.GetObserved().GetState() != sdk.GrantPending {
		t.Errorf("verify should see the pending invitation, got %v", verified)
	}

	r.AssertAllUsed(t)
}

func TestAfterTheInvitationIsAcceptedVerifySeesAnActiveMember(t *testing.T) {
	r := fromFixture(t, "accepted")

	pending := orgGrant("new.hire@example.com", "editor")
	pending.State = sdk.GrantPending

	verified := verify(t, r, pending, sdk.ExpectPresent)

	if !verified.GetMatches() || verified.GetObserved().GetState() != sdk.GrantActive {
		t.Errorf("verify should see an active member, got %v", verified)
	}

	r.AssertAllUsed(t)
}

func TestOffboardingRemovesTheMemberAndVerifySeesThemGone(t *testing.T) {
	r := fromFixture(t, "offboard")
	g := orgGrant("new.hire@example.com", "editor")

	res, err := revoke(t, r, g)
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.Applied {
		t.Fatalf("want applied, got %v", res.GetOutcome())
	}

	if !verify(t, r, g, sdk.ExpectAbsent).GetMatches() {
		t.Error("verify should see the member gone")
	}

	r.AssertAllUsed(t)
}

func TestSyncListsEveryMemberAndPendingInvitation(t *testing.T) {
	r := fromFixture(t, "sync")

	grants, err := sdk.AllGrants(&Neon{}, r.Ctx)
	if err != nil {
		t.Fatal(err)
	}

	got := []string{}

	for _, g := range grants {
		got = append(got, g.GetAccount().GetEmail()+" "+g.GetRole()+" "+g.GetState().String())
	}

	want := []string{
		"sten@example.com admin GRANT_STATE_ACTIVE",
		"new.hire@example.com editor GRANT_STATE_ACTIVE",
		"contractor@elsewhere.example viewer GRANT_STATE_ACTIVE",
		"kari@example.com viewer GRANT_STATE_PENDING",
	}

	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Errorf("grants:\n%s\nwant:\n%s", strings.Join(got, "\n"), strings.Join(want, "\n"))
	}

	r.AssertAllUsed(t)
}

func TestSharesAProjectByName(t *testing.T) {
	share := func(id string, email string) map[string]string {
		return map[string]string{"id": id, "granted_to_email": email, "granted_at": "2026-10-18T09:00:00Z"}
	}

	r := run(t,
		sdktest.Expect("GET", projects+"?org_id="+org+"&search=staging&limit=100",
			sdktest.JSON(200, map[string]any{"projects": []map[string]string{{"id": project, "name": "staging"}, {"id": "other-name-87654321", "name": "staging-old"}}})),
		sdktest.Expect("GET", projects+"/"+project+"/permissions", sdktest.JSON(200, map[string]any{"project_permissions": []any{share("p1", "sten@example.com")}})),
		sdktest.ExpectBody("POST", projects+"/"+project+"/permissions", map[string]string{"email": "kari@example.com"}, sdktest.JSON(200, share("p2", "kari@example.com"))),
	)

	res, err := grant(t, r, &sdk.Grant{
		Account:  &sdk.AccountRef{Email: "kari@example.com"},
		Resource: &sdk.ResourceRef{Kind: "project", ExternalId: "staging"},
		Role:     "collaborator",
	})
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.Applied || res.GetGrant().GetResource().GetExternalId() != project || res.GetGrant().GetResource().GetName() != "staging" {
		t.Errorf("unexpected result: %v", res)
	}

	r.AssertAllUsed(t)
}

func TestProjectsHaveOneLevel(t *testing.T) {
	r := run(t)

	_, err := grant(t, r, &sdk.Grant{Account: &sdk.AccountRef{Email: "kari@example.com"}, Resource: projectRef, Role: "admin"})

	if err == nil || !strings.Contains(err.Message, "one access level") {
		t.Errorf("want the one-level error, got %v", err)
	}
}

func TestUnsharesAndVerifyChecksThatProjectOnly(t *testing.T) {
	share := map[string]string{"id": "p2", "granted_to_email": "kari@example.com"}
	permissions := projects + "/" + project + "/permissions"

	r := run(t,
		sdktest.Expect("GET", permissions, sdktest.JSON(200, map[string]any{"project_permissions": []any{share}})),
		sdktest.Expect("DELETE", permissions+"/p2", sdktest.JSON(200, share)),
		sdktest.Expect("GET", permissions, sdktest.JSON(200, map[string]any{"project_permissions": []any{}})),
	)

	g := &sdk.Grant{Account: &sdk.AccountRef{Email: "kari@example.com"}, Resource: projectRef, Role: "collaborator", State: sdk.GrantActive}

	res, err := revoke(t, r, g)
	if err != nil {
		t.Fatal(err)
	}

	if res.GetOutcome() != sdk.Applied {
		t.Fatalf("want applied, got %v", res.GetOutcome())
	}

	if !verify(t, r, g, sdk.ExpectAbsent).GetMatches() {
		t.Error("verify should see the share gone")
	}

	r.AssertAllUsed(t)
}

func TestANameThatMatchesNoProjectSaysSo(t *testing.T) {
	r := run(t, sdktest.Expect("GET", projects+"?org_id="+org+"&search=nope&limit=100", sdktest.JSON(200, map[string]any{"projects": []any{}})))

	_, err := grant(t, r, &sdk.Grant{
		Account:  &sdk.AccountRef{Email: "kari@example.com"},
		Resource: &sdk.ResourceRef{Kind: "project", ExternalId: "nope"},
		Role:     "collaborator",
	})

	if err == nil || !strings.Contains(err.Message, "No Neon project named nope") {
		t.Errorf("want the not-found error, got %v", err)
	}
}

func TestAPersonalAPIKeyActsAsItsUser(t *testing.T) {
	r := fromFixture(t, "whoami")

	res, err := (&Neon{}).WhoAmI(r.Ctx)
	if err != nil {
		t.Fatal(err)
	}

	if !res.GetPersonal() || res.GetAccount().GetExternalId() != "b107d689-6dd2-4c9a-8b9e-0b25e457cf56" || res.GetAccount().GetEmail() != "sten@example.com" {
		t.Errorf("unexpected result: %v", res)
	}

	r.AssertAllUsed(t)
}

func TestAnOrganizationAPIKeyActsAsNoOne(t *testing.T) {
	r := run(t, sdktest.Expect("GET", "https://console.neon.tech/api/v2/auth", sdktest.JSON(200, map[string]string{"account_id": org, "auth_method": "api_key_org"})))

	res, err := (&Neon{}).WhoAmI(r.Ctx)
	if err != nil {
		t.Fatal(err)
	}

	if res.GetPersonal() || res.GetAccount() != nil {
		t.Errorf("want no one, got %v", res)
	}
}

func TestAnUnknownHostIsRefused(t *testing.T) {
	r := run(t)

	err := r.Ctx.HTTP.Get("https://evil.example/steal", nil, nil)

	var e *sdk.Error

	if err == nil || errors.As(err, &e) && e.Code != sdk.Upstream {
		t.Errorf("want the replay to refuse an unknown host, got %v", err)
	}
}
