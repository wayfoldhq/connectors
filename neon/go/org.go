package main

import (
	"net/url"
	"slices"

	"wayfold.dev/sdk"
)

type member struct {
	Member struct {
		ID     string `json:"id"`
		UserID string `json:"user_id"`
		OrgID  string `json:"org_id"`
		Role   string `json:"role"`
	} `json:"member"`

	User struct {
		Email         string `json:"email"`
		DeactivatedAt string `json:"deactivated_at"`
	} `json:"user"`
}

type membersPage struct {
	Members    []member `json:"members"`
	Pagination struct {
		Next string `json:"next"`
	} `json:"pagination"`
}

type invitation struct {
	ID    string `json:"id"`
	Email string `json:"email"`
	OrgID string `json:"org_id"`
	Role  string `json:"role"`
}

type invitations struct {
	Invitations []invitation `json:"invitations"`
}

func (m member) ref() *sdk.AccountRef {
	return &sdk.AccountRef{ExternalId: m.Member.ID, Email: m.User.Email}
}

func (i invitation) ref() *sdk.AccountRef {
	return &sdk.AccountRef{ExternalId: i.ID, Email: i.Email}
}

func (c *connection) memberGrant(m member) *sdk.Grant {
	return &sdk.Grant{Account: m.ref(), Resource: c.organization(), Role: m.Member.Role, State: sdk.GrantActive}
}

func (c *connection) invitationGrant(i invitation) *sdk.Grant {
	return &sdk.Grant{Account: i.ref(), Resource: c.organization(), Role: i.Role, State: sdk.GrantPending}
}

// orgCursor is what one page of the organization's members leaves for the
// next: Neon's cursor, the invitations not yet matched to a member, and the
// cursors already seen (Neon has returned the same one twice).
type orgCursor struct {
	Next        string       `json:"next"`
	Invitations []invitation `json:"invitations"`
	Seen        []string     `json:"seen"`
}

// orgPage is one page of the organization: members, and after the last
// page, the invitations no member has accepted.
type orgPage struct {
	members []member
	pending []invitation
	next    []byte
}

// readOrgPage reads one page of members. The invitations are read with the
// first page and carried in the cursor: each one a member accepts is dropped
// as its member's page goes by, and what's left after the last page is
// pending.
func (c *connection) readOrgPage(cursor []byte) (*orgPage, error) {
	state := orgCursor{}

	err := sdk.DecodeCursor(cursor, &state)
	if err != nil {
		return nil, err
	}

	if len(cursor) == 0 {
		var all invitations

		err = c.HTTP.Get(c.orgPath()+"/invitations", nil, &all)
		if err != nil {
			return nil, err
		}

		state.Invitations = all.Invitations
	}

	var page membersPage

	err = c.HTTP.Get(c.orgPath()+"/members", sdk.Query{"limit": pageSize, "cursor": state.Next}, &page)
	if err != nil {
		return nil, err
	}

	state.Invitations = slices.DeleteFunc(state.Invitations, func(i invitation) bool {
		return slices.ContainsFunc(page.Members, func(m member) bool {
			return sdk.SameEmail(m.User.Email, i.Email)
		})
	})

	next := page.Pagination.Next

	if len(page.Members) == 0 {
		next = ""
	}

	if next == "" {
		return &orgPage{members: page.Members, pending: state.Invitations}, nil
	}

	if slices.Contains(state.Seen, next) {
		return nil, sdk.Errorf(sdk.Upstream, "Neon returned the same members cursor twice")
	}

	state.Seen = append(state.Seen, next)
	state.Next = next

	encoded, err := sdk.EncodeCursor(state)
	if err != nil {
		return nil, err
	}

	return &orgPage{members: page.Members, next: encoded}, nil
}

// ListAccounts lists members, then invitations not yet accepted.
func (n *Neon) ListAccounts(ctx *sdk.Ctx, cursor []byte) (*sdk.AccountsPage, error) {
	c, err := connect(ctx)
	if err != nil {
		return nil, err
	}

	page, err := c.readOrgPage(cursor)
	if err != nil {
		return nil, err
	}

	result := &sdk.AccountsPage{NextCursor: page.next}

	for _, m := range page.members {
		status := sdk.AccountActive

		if m.User.DeactivatedAt != "" {
			status = sdk.AccountSuspended
		}

		result.Accounts = append(result.Accounts, &sdk.Account{ExternalId: m.Member.ID, Email: m.User.Email, Status: status})
	}

	for _, i := range page.pending {
		result.Accounts = append(result.Accounts, &sdk.Account{ExternalId: i.ID, Email: i.Email, Status: sdk.AccountInvited})
	}

	return result, nil
}

// ListGrants lists the organization only: listing project shares would read
// every project.
func (n *Neon) ListGrants(ctx *sdk.Ctx, cursor []byte) (*sdk.GrantsPage, error) {
	c, err := connect(ctx)
	if err != nil {
		return nil, err
	}

	page, err := c.readOrgPage(cursor)
	if err != nil {
		return nil, err
	}

	result := &sdk.GrantsPage{NextCursor: page.next}

	for _, m := range page.members {
		result.Grants = append(result.Grants, c.memberGrant(m))
	}

	for _, i := range page.pending {
		result.Grants = append(result.Grants, c.invitationGrant(i))
	}

	return result, nil
}

// eachMember pages through members within one call until visit returns
// true. It returns the member visit stopped at, and the emails of the
// members before it.
func (c *connection) eachMember(visit func(m member) bool) (*member, []string, error) {
	var emails []string
	var seen []string
	next := ""

	for {
		var page membersPage

		err := c.HTTP.Get(c.orgPath()+"/members", sdk.Query{"limit": pageSize, "cursor": next}, &page)
		if err != nil {
			return nil, nil, err
		}

		for _, m := range page.Members {
			if visit(m) {
				return &m, emails, nil
			}

			emails = append(emails, m.User.Email)
		}

		next = page.Pagination.Next

		if len(page.Members) == 0 || next == "" {
			return nil, emails, nil
		}

		if slices.Contains(seen, next) {
			return nil, nil, sdk.Errorf(sdk.Upstream, "Neon returned the same members cursor twice")
		}

		seen = append(seen, next)
	}
}

func (c *connection) findMember(account *sdk.AccountRef) (*member, []string, error) {
	return c.eachMember(func(m member) bool {
		return sdk.SameAccount(m.ref(), account)
	})
}

// pendingInvitations are invitations whose email is not a member.
func (c *connection) pendingInvitations(memberEmails []string) ([]invitation, error) {
	var all invitations

	err := c.HTTP.Get(c.orgPath()+"/invitations", nil, &all)
	if err != nil {
		return nil, err
	}

	pending := slices.DeleteFunc(all.Invitations, func(i invitation) bool {
		return slices.ContainsFunc(memberEmails, func(email string) bool {
			return sdk.SameEmail(email, i.Email)
		})
	})

	return pending, nil
}

func (c *connection) checkOurOrg(resource *sdk.ResourceRef) error {
	if resource.GetKind() == "organization" && resource.GetExternalId() == c.orgID {
		return nil
	}

	return sdk.Errorf(sdk.InvalidRequest, "This connection manages organization %s, not %s %s", c.orgID, resource.GetKind(), resource.GetExternalId())
}

func (c *connection) grantOrg(want *sdk.Grant) (*sdk.GrantResponse, error) {
	err := c.checkOurOrg(want.GetResource())
	if err != nil {
		return nil, err
	}

	found, emails, err := c.findMember(want.GetAccount())
	if err != nil {
		return nil, err
	}

	if found != nil {
		return c.changeRole(*found, want.GetRole())
	}

	email := want.GetAccount().GetEmail()

	if email == "" {
		return nil, sdk.Errorf(sdk.InvalidRequest, "Inviting to Neon needs an email address")
	}

	pending, err := c.pendingInvitations(emails)
	if err != nil {
		return nil, err
	}

	for _, i := range pending {
		if !sdk.SameEmail(i.Email, email) {
			continue
		}

		if i.Role == want.GetRole() {
			return &sdk.GrantResponse{Outcome: sdk.NoChange, Grant: c.invitationGrant(i)}, nil
		}

		conflict := sdk.Errorf(sdk.Conflict, "%s already has a pending invitation as %s", email, i.Role)

		return nil, conflict.WithHint("Neon can't change or cancel invitations through its API. Wait for the invitation to be accepted, then change the role.")
	}

	return c.invite(email, want.GetRole())
}

func (c *connection) changeRole(m member, role string) (*sdk.GrantResponse, error) {
	if m.Member.Role == role {
		return &sdk.GrantResponse{Outcome: sdk.NoChange, Grant: c.memberGrant(m)}, nil
	}

	from := m.Member.Role
	body := map[string]string{"role": role}

	err := c.HTTP.Patch(c.orgPath()+"/members/"+url.PathEscape(m.Member.ID), body, &m.Member)
	if err != nil {
		return nil, err
	}

	c.Log.Info("changed member role", "member_id", m.Member.ID, "from", from, "to", m.Member.Role)

	return &sdk.GrantResponse{Outcome: sdk.Applied, Grant: c.memberGrant(m)}, nil
}

func (c *connection) invite(email string, role string) (*sdk.GrantResponse, error) {
	body := map[string]any{
		"invitations": []map[string]string{{"email": email, "role": role}},
	}

	var sent invitations

	err := c.HTTP.Post(c.orgPath()+"/invitations", body, &sent)
	if err != nil {
		return nil, withKeyHint(err)
	}

	for _, i := range sent.Invitations {
		if !sdk.SameEmail(i.Email, email) {
			continue
		}

		c.Log.Info("invited member", "invitation_id", i.ID, "role", i.Role)

		return &sdk.GrantResponse{Outcome: sdk.PendingAccept, Grant: c.invitationGrant(i)}, nil
	}

	return nil, sdk.Errorf(sdk.Upstream, "Neon accepted the invitation for %s but did not return it", email)
}

func (c *connection) revokeOrg(grant *sdk.Grant) (*sdk.RevokeResponse, error) {
	err := c.checkOurOrg(grant.GetResource())
	if err != nil {
		return nil, err
	}

	found, emails, err := c.findMember(grant.GetAccount())
	if err != nil {
		return nil, err
	}

	if found != nil {
		err = c.HTTP.Delete(c.orgPath() + "/members/" + url.PathEscape(found.Member.ID))
		if err != nil {
			return nil, withKeyHint(err)
		}

		c.Log.Info("removed member", "member_id", found.Member.ID)

		return &sdk.RevokeResponse{Outcome: sdk.Applied}, nil
	}

	pending, err := c.pendingInvitations(emails)
	if err != nil {
		return nil, err
	}

	for _, i := range pending {
		if !sdk.SameAccount(i.ref(), grant.GetAccount()) {
			continue
		}

		unsupported := sdk.Errorf(sdk.Unsupported, "Neon has no API to cancel the pending invitation for %s", i.Email)

		return nil, unsupported.WithHint("Cancel the invitation in the Neon Console.")
	}

	return &sdk.RevokeResponse{Outcome: sdk.NoChange}, nil
}

// verifyOrg looks for the account among members, then among invitations not
// yet accepted, and stops at the first match.
func (c *connection) verifyOrg(req *sdk.VerifyRequest) (*sdk.VerifyResponse, error) {
	want := req.GetGrant()

	found, emails, err := c.findMember(want.GetAccount())
	if err != nil {
		return nil, err
	}

	var observed *sdk.Grant

	if found != nil {
		observed = c.memberGrant(*found)
	}

	if found == nil {
		pending, err := c.pendingInvitations(emails)
		if err != nil {
			return nil, err
		}

		for _, i := range pending {
			if sdk.SameAccount(i.ref(), want.GetAccount()) {
				observed = c.invitationGrant(i)

				break
			}
		}
	}

	if req.GetExpectation() == sdk.ExpectPresent {
		matches := observed != nil && observed.GetRole() == want.GetRole()

		return &sdk.VerifyResponse{Matches: matches, Observed: observed}, nil
	}

	return &sdk.VerifyResponse{Matches: observed == nil, Observed: observed}, nil
}
