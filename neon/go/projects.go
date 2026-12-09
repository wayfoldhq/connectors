package main

import (
	"net/url"
	"regexp"

	"wayfold.dev/sdk"
)

// Neon project ids look like "small-sound-12345678"; anything else is a name.
var projectIDPattern = regexp.MustCompile(`^[a-z]+-[a-z]+-\d{8}$`)

type projectPermission struct {
	ID             string `json:"id"`
	GrantedToEmail string `json:"granted_to_email"`
	RevokedAt      string `json:"revoked_at"`
}

// resolveProject finds the project a grant names, by id or by name, in this
// connection's organization.
func (c *connection) resolveProject(resource *sdk.ResourceRef) (*sdk.ResourceRef, error) {
	if projectIDPattern.MatchString(resource.GetExternalId()) {
		return resource, nil
	}

	var page struct {
		Projects []struct {
			ID   string `json:"id"`
			Name string `json:"name"`
		} `json:"projects"`
	}

	query := sdk.Query{"org_id": c.orgID, "search": resource.GetExternalId(), "limit": "100"}

	err := c.HTTP.Get("/projects", query, &page)
	if err != nil {
		return nil, err
	}

	var found []*sdk.ResourceRef

	for _, p := range page.Projects {
		if p.Name == resource.GetExternalId() {
			found = append(found, &sdk.ResourceRef{Kind: "project", ExternalId: p.ID, Name: p.Name})
		}
	}

	if len(found) == 0 {
		return nil, sdk.Errorf(sdk.NotFound, "No Neon project named %s in organization %s", resource.GetExternalId(), c.orgID)
	}

	if len(found) > 1 {
		return nil, sdk.Errorf(sdk.NotFound, "%d Neon projects are named %s; use the project id", len(found), resource.GetExternalId())
	}

	return found[0], nil
}

func permissionsPath(project *sdk.ResourceRef) string {
	return "/projects/" + url.PathEscape(project.GetExternalId()) + "/permissions"
}

// shareFor finds the account's share of a project, ignoring revoked ones.
func (c *connection) shareFor(project *sdk.ResourceRef, account *sdk.AccountRef) (*projectPermission, error) {
	var all struct {
		Permissions []projectPermission `json:"project_permissions"`
	}

	err := c.HTTP.Get(permissionsPath(project), nil, &all)
	if err != nil {
		return nil, err
	}

	if account.GetEmail() == "" {
		return nil, nil
	}

	for _, p := range all.Permissions {
		if p.RevokedAt != "" {
			continue
		}

		if sdk.SameEmail(p.GrantedToEmail, account.GetEmail()) {
			return &p, nil
		}
	}

	return nil, nil
}

func shareGrant(project *sdk.ResourceRef, p *projectPermission) *sdk.Grant {
	return &sdk.Grant{
		Account:  &sdk.AccountRef{ExternalId: p.ID, Email: p.GrantedToEmail},
		Resource: project,
		Role:     projectLevel,
		State:    sdk.GrantActive,
	}
}

func (c *connection) shareProject(want *sdk.Grant) (*sdk.GrantResponse, error) {
	if want.GetRole() != projectLevel {
		return nil, sdk.Errorf(sdk.InvalidRequest, "Neon projects have one access level: %s", projectLevel)
	}

	email := want.GetAccount().GetEmail()

	if email == "" {
		return nil, sdk.Errorf(sdk.InvalidRequest, "Sharing a Neon project needs an email address")
	}

	project, err := c.resolveProject(want.GetResource())
	if err != nil {
		return nil, err
	}

	existing, err := c.shareFor(project, want.GetAccount())
	if err != nil {
		return nil, err
	}

	if existing != nil {
		return &sdk.GrantResponse{Outcome: sdk.NoChange, Grant: shareGrant(project, existing)}, nil
	}

	var granted projectPermission

	err = c.HTTP.Post(permissionsPath(project), map[string]string{"email": email}, &granted)
	if err != nil {
		return nil, withKeyHint(err)
	}

	c.Log.Info("shared project", "project_id", project.GetExternalId(), "permission_id", granted.ID)

	return &sdk.GrantResponse{Outcome: sdk.Applied, Grant: shareGrant(project, &granted)}, nil
}

func (c *connection) unshareProject(grant *sdk.Grant) (*sdk.RevokeResponse, error) {
	project, err := c.resolveProject(grant.GetResource())
	if err != nil {
		return nil, err
	}

	existing, err := c.shareFor(project, grant.GetAccount())
	if err != nil {
		return nil, err
	}

	if existing == nil {
		return &sdk.RevokeResponse{Outcome: sdk.NoChange}, nil
	}

	err = c.HTTP.Delete(permissionsPath(project) + "/" + url.PathEscape(existing.ID))
	if err != nil {
		return nil, withKeyHint(err)
	}

	c.Log.Info("unshared project", "project_id", project.GetExternalId(), "permission_id", existing.ID)

	return &sdk.RevokeResponse{Outcome: sdk.Applied}, nil
}

func (c *connection) verifyProject(req *sdk.VerifyRequest) (*sdk.VerifyResponse, error) {
	project, err := c.resolveProject(req.GetGrant().GetResource())
	if err != nil {
		return nil, err
	}

	existing, err := c.shareFor(project, req.GetGrant().GetAccount())
	if err != nil {
		return nil, err
	}

	var observed *sdk.Grant

	if existing != nil {
		observed = shareGrant(project, existing)
	}

	matches := existing == nil

	if req.GetExpectation() == sdk.ExpectPresent {
		matches = existing != nil
	}

	return &sdk.VerifyResponse{Matches: matches, Observed: observed}, nil
}
