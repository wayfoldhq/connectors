// Neon organization membership and project sharing.
// API: https://neon.com/api_spec/release/v2.json (verified 2026-10-17).
//
// Quirks that shape this connector:
//   - Member paths use the membership id (member.id), not user_id.
//   - Members carry only an email (no name); a single-member GET has no email.
//   - Invitations have no status and the list may include accepted ones, so
//     "pending" means an invitation whose email is not a member.
//   - There is no API to cancel an invitation.
//   - Organization API keys cannot invite or remove; a personal admin key can.
//   - Projects can be shared with an email. There is no level, so the only
//     access level for a project is "collaborator". A grant can name the
//     project by id or by name.
package main

import (
	"net/url"
	"regexp"

	"wayfold.dev/sdk"
)

const (
	baseURL = "https://console.neon.tech/api/v2"

	pageSize = "100"

	// The only access level for a shared project.
	projectLevel = "collaborator"

	keyHint = "Inviting and removing members needs a personal API key of an organization admin. Organization API keys can only read and change roles."
)

var orgIDPattern = regexp.MustCompile(`^[a-z0-9-]{1,60}$`)

type Neon struct{}

func init() {
	sdk.Register(&Neon{})
}

// The SDK's exports are the plugin's entry points; main never runs.
func main() {}

// connection is one call's view of the connection: the organization it
// manages, and the API client pointed at Neon.
type connection struct {
	*sdk.Ctx

	orgID string
}

func connect(ctx *sdk.Ctx) (*connection, error) {
	orgID, err := ctx.Config("org_id")
	if err != nil {
		return nil, err
	}

	if !orgIDPattern.MatchString(orgID) {
		return nil, sdk.Errorf(sdk.InvalidRequest, "org_id should be a Neon organization id like org-morning-bread-81040908, not %q", orgID)
	}

	ctx.HTTP.BaseURL = baseURL

	return &connection{Ctx: ctx, orgID: orgID}, nil
}

func (c *connection) orgPath() string {
	return "/organizations/" + url.PathEscape(c.orgID)
}

func (c *connection) organization() *sdk.ResourceRef {
	return &sdk.ResourceRef{Kind: "organization", ExternalId: c.orgID}
}

// withKeyHint adds the key hint when Neon refuses an admin-only write. Neon
// says so with 401 or 403, and for organization API keys with a 404 ("This
// endpoint requires a personal API key").
func withKeyHint(err error) error {
	e := sdk.AsError(err)

	if e.Status == 401 || e.Status == 403 {
		return e.WithHint(keyHint)
	}

	if e.Status == 404 && personalKeyMessage.MatchString(e.Message) {
		return e.WithHint(keyHint)
	}

	return err
}

var personalKeyMessage = regexp.MustCompile(`(?i)personal api key`)

// WhoAmI: a personal API key acts as its user; an organization key as no one.
func (n *Neon) WhoAmI(ctx *sdk.Ctx) (*sdk.WhoAmIResponse, error) {
	c, err := connect(ctx)
	if err != nil {
		return nil, err
	}

	var auth struct {
		AccountID  string `json:"account_id"`
		AuthMethod string `json:"auth_method"`
	}

	err = c.HTTP.Get("/auth", nil, &auth)
	if err != nil {
		return nil, err
	}

	if auth.AuthMethod != "api_key_user" {
		return &sdk.WhoAmIResponse{Personal: false}, nil
	}

	var me struct {
		ID    string `json:"id"`
		Email string `json:"email"`
	}

	err = c.HTTP.Get("/users/me", nil, &me)
	if err != nil {
		return nil, err
	}

	return &sdk.WhoAmIResponse{Personal: true, Account: &sdk.AccountRef{ExternalId: me.ID, Email: me.Email}}, nil
}

func (n *Neon) Grant(ctx *sdk.Ctx, req *sdk.GrantRequest) (*sdk.GrantResponse, error) {
	c, err := connect(ctx)
	if err != nil {
		return nil, err
	}

	if req.GetGrant().GetResource().GetKind() == "project" {
		return c.shareProject(req.GetGrant())
	}

	return c.grantOrg(req.GetGrant())
}

func (n *Neon) Revoke(ctx *sdk.Ctx, req *sdk.RevokeRequest) (*sdk.RevokeResponse, error) {
	c, err := connect(ctx)
	if err != nil {
		return nil, err
	}

	if req.GetGrant().GetResource().GetKind() == "project" {
		return c.unshareProject(req.GetGrant())
	}

	return c.revokeOrg(req.GetGrant())
}

// Verify reads one project's shares, or re-lists the organization's members
// and invitations.
func (n *Neon) Verify(ctx *sdk.Ctx, req *sdk.VerifyRequest) (*sdk.VerifyResponse, error) {
	c, err := connect(ctx)
	if err != nil {
		return nil, err
	}

	if req.GetGrant().GetResource().GetKind() == "project" {
		return c.verifyProject(req)
	}

	return c.verifyOrg(req)
}
