//go:build unix

package ncmesh

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

func TestOwnedStoreDirectoriesRejectSymlinks(t *testing.T) {
	for _, name := range []string{"state", "state/peers"} {
		t.Run(name, func(t *testing.T) {
			base, other := t.TempDir(), t.TempDir()
			link := filepath.Join(base, name)
			if err := os.MkdirAll(filepath.Dir(link), 0700); err != nil {
				t.Fatal(err)
			}
			if err := os.Symlink(other, link); err != nil {
				t.Fatal(err)
			}
			if s, _, err := openStore(filepath.Join(base, "state"), ""); err == nil {
				s.lock.Close()
				t.Fatal("accepted a symlinked state directory")
			}
			if entries, err := os.ReadDir(other); err != nil || len(entries) != 0 {
				t.Fatal("unexpected access to the link target")
			}
		})
	}
}

func TestExistingSeedAndSharedDirectoryArePreserved(t *testing.T) {
	root, shared := t.TempDir(), t.TempDir()
	if err := os.Chmod(shared, 0750); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(shared, ".crypto_seed")
	want := bytes.Repeat([]byte{1}, 32)
	if err := os.WriteFile(path, want, 0600); err != nil {
		t.Fatal(err)
	}
	s, _, err := openStore(root, shared)
	if err != nil {
		t.Fatal(err)
	}
	defer s.lock.Close()
	if got, err := os.ReadFile(path); err != nil || !bytes.Equal(got, want) {
		t.Fatal("existing seed changed")
	}
	if info, err := os.Stat(shared); err != nil || info.Mode().Perm() != 0750 {
		t.Fatal("external directory permissions changed")
	}
}
