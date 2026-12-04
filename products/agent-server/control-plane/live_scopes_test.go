package main

import (
	"context"
	"flag"
	"net/url"
	"strings"
	"testing"
	"time"

	"k8s.io/client-go/dynamic"
	"k8s.io/client-go/rest"
)

var (
	localAPI       = flag.String("local-api", "", "loopback kubectl proxy for the provisioning smoke")
	scopeNamespace = flag.String("scope-namespace", "", "temporary namespace created by the smoke")
	scopeImage     = flag.String("scope-image", "", "Runtime image available to the test cluster")
)

func TestProvisionIndependentScopes(t *testing.T) {
	if *localAPI == "" {
		t.Skip("requires disposable Kubernetes namespace")
	}
	u, err := url.Parse(*localAPI)
	if err != nil || u.Scheme != "http" || u.Hostname() != "127.0.0.1" || !strings.HasPrefix(*scopeNamespace, "jeeves-smoke-") || *scopeImage == "" {
		t.Fatal("expected local proxy, test image and smoke namespace")
	}
	client, err := dynamic.NewForConfig(&rest.Config{Host: *localAPI})
	if err != nil {
		t.Fatal(err)
	}
	p, err := loadProvisioning("http://model.invalid")
	if err != nil {
		t.Fatal(err)
	}
	k := kubernetes{client: client, namespace: *scopeNamespace, image: *scopeImage, desktopKey: []byte("isolated-cluster"), provisioning: p}
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute)
	defer cancel()
	for _, id := range []string{"u-100000000001", "u-100000000002"} {
		if err := k.ensure(ctx, tenant{id: id, ops: "fixture-" + id, model: "unused-model-token"}); err != nil {
			t.Fatal(err)
		}
	}
}
