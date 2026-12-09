// Command benchfixture writes a fixture with 10,000 Neon members in 100
// pages and 20 invitations, for `wayfold connector bench`.
package main

import (
	"encoding/json"
	"fmt"
	"os"
)

const (
	org      = "org-morning-bread-81040908"
	base     = "https://console.neon.tech/api/v2/organizations/" + org
	pages    = 100
	pageSize = 100
)

type object = map[string]any

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: benchfixture <out.json>")
		os.Exit(2)
	}

	var invitations []object

	for i := range 20 {
		invitations = append(invitations, object{"id": fmt.Sprintf("inv-%d", i), "email": fmt.Sprintf("invited%d@example.com", i), "org_id": org, "role": "viewer"})
	}

	interactions := []object{answer(base+"/invitations", object{"invitations": invitations})}

	for p := range pages {
		url := base + "/members?limit=100"

		if p > 0 {
			url += fmt.Sprintf("&cursor=c%d", p)
		}

		var members []object

		for i := range pageSize {
			n := p*pageSize + i

			members = append(members, object{
				"member": object{"id": fmt.Sprintf("m-%d", n), "user_id": fmt.Sprintf("u-%d", n), "org_id": org, "role": "editor"},
				"user":   object{"email": fmt.Sprintf("person%d@example.com", n)},
			})
		}

		pagination := object{}

		if p < pages-1 {
			pagination["next"] = fmt.Sprintf("c%d", p+1)
		}

		interactions = append(interactions, answer(url, object{"members": members, "pagination": pagination}))
	}

	fixture := object{"source": "synthetic bench: 10,000 members in 100 pages, 20 invitations", "interactions": interactions}

	data, err := json.Marshal(fixture)
	if err != nil {
		panic(err)
	}

	err = os.WriteFile(os.Args[1], data, 0o644)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func answer(url string, body object) object {
	return object{
		"request":  object{"method": "GET", "url": url},
		"response": object{"status": 200, "headers": object{"content-type": "application/json"}, "body": body},
	}
}
