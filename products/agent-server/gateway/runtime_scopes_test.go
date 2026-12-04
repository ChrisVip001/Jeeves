package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"flag"
	"fmt"
	"net/http"
	"net/http/cookiejar"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"jeeves/products/agent-server/cloudkit"
)

var runtimeBinary = flag.String("runtime-binary", "", "Jeeves executable for the two-scope process smoke")

func tenantRuntime(t *testing.T, marker int) cloudkit.RuntimeEndpoint {
	t.Helper()
	home := t.TempDir()
	token := fmt.Sprintf("tenant-machine-credential-%d", marker)
	if err := os.WriteFile(filepath.Join(home, "settings.json"), []byte(fmt.Sprintf(`{"consolidateEvery":%d}`, marker)), 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cmd := exec.CommandContext(ctx, *runtimeBinary, "runtime")
	cmd.Env = []string{"HOME=" + home, "PATH=" + os.Getenv("PATH"), "JEEVES_HOME=" + home, "JEEVES_PORT=0", "JEEVES_OPS_TOKEN=" + token}
	log, err := os.Create(filepath.Join(home, "runtime.log"))
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	cmd.Stdout, cmd.Stderr = log, log
	if err := cmd.Start(); err != nil {
		cancel()
		log.Close()
		t.Fatal(err)
	}
	t.Cleanup(func() { cancel(); _ = cmd.Wait(); log.Close() })
	for deadline := time.Now().Add(20 * time.Second); time.Now().Before(deadline); {
		var endpoint struct{ Port int }
		b, err := os.ReadFile(filepath.Join(home, "runtime-endpoint.json"))
		if err == nil && json.Unmarshal(b, &endpoint) == nil && endpoint.Port > 0 {
			return cloudkit.RuntimeEndpoint{URL: fmt.Sprintf("http://127.0.0.1:%d", endpoint.Port), Token: token, Ready: true}
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatalf("Runtime did not publish its endpoint")
	return cloudkit.RuntimeEndpoint{}
}

func TestTwoRuntimeScopes(t *testing.T) {
	if *runtimeBinary == "" {
		t.Skip("requires linked Runtime executable")
	}
	g := testGateway(t)
	ctx := context.Background()
	var owners [2]user
	routes := map[string]cloudkit.RuntimeEndpoint{}
	for i := range owners {
		err := g.transaction(ctx, func(tx *sql.Tx) error {
			var err error
			owners[i], err = g.store.create(ctx, tx, fmt.Sprintf("scope%d@example.test", i), "", "", true)
			return err
		})
		if err != nil {
			t.Fatal(err)
		}
		routes[owners[i].id] = tenantRuntime(t, 51+i)
	}
	cp := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var req cloudkit.RuntimeRequest
		if !cloudkit.Authorized(r, "scope-service-token") || json.NewDecoder(r.Body).Decode(&req) != nil {
			http.Error(w, "invalid route request", 403)
			return
		}
		endpoint, ok := routes[req.Tenant]
		if !ok {
			http.NotFound(w, r)
			return
		}
		cloudkit.JSON(w, 200, endpoint)
	}))
	defer cp.Close()
	g.controlURL, g.controlToken = cp.URL, "scope-service-token"
	server := httptest.NewTLSServer(g.handler())
	defer server.Close()
	g.origin, _ = url.Parse(server.URL)
	for i, owner := range owners {
		token, err := g.store.session(ctx, owner, "Scope integration")
		if err != nil {
			t.Fatal(err)
		}
		jar, _ := cookiejar.New(nil)
		jar.SetCookies(g.origin, []*http.Cookie{{Name: g.cookieName(), Value: token, Path: "/", Secure: true}})
		client := &http.Client{Transport: server.Client().Transport, Jar: jar, Timeout: 5 * time.Second}
		for _, target := range owners {
			res, err := client.Get(server.URL + "/app/" + target.id + "/api/config")
			if err != nil {
				t.Fatal(err)
			}
			if target.id == owner.id {
				var data struct {
					Config struct{ ConsolidateEvery int }
				}
				err = json.NewDecoder(res.Body).Decode(&data)
				res.Body.Close()
				if res.StatusCode != 200 || err != nil || data.Config.ConsolidateEvery != 51+i {
					t.Fatalf("scope %d read %d, status %d: %v", i, data.Config.ConsolidateEvery, res.StatusCode, err)
				}
			} else {
				res.Body.Close()
				if res.StatusCode != 403 {
					t.Fatalf("cross-scope request returned %d", res.StatusCode)
				}
			}
		}
	}
}
