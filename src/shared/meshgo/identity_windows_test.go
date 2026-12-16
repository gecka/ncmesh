package ncmesh

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"unsafe"

	"golang.org/x/sys/windows"
)

func TestWindowsStorePermissions(t *testing.T) {
	for _, peer := range []string{"Go", "Rust"} {
		t.Run(peer, func(t *testing.T) {
			root := filepath.Join(t.TempDir(), "state")
			shared := t.TempDir()
			before := storeDACL(t, shared).String()
			for range 2 {
				if peer == "Rust" {
					node := os.Getenv("NCMESH_NODE")
					if node == "" {
						t.Skip("set NCMESH_NODE to a built mesh-node executable")
					}
					if err := exec.Command(node, "keygen", "--state-dir", root, "--seed-dir", shared).Run(); err != nil {
						t.Fatal(err)
					}
				} else {
					s, _, err := openStore(root, shared)
					if err != nil {
						t.Fatal(err)
					}
					if err := s.lock.Close(); err != nil {
						t.Fatal(err)
					}
				}
				checkPrivateStore(t, root, shared)
				if storeDACL(t, shared).String() != before {
					t.Fatal("external directory permissions changed")
				}
			}
		})
	}
}

func storeDACL(t *testing.T, path string) *windows.SECURITY_DESCRIPTOR {
	t.Helper()
	sd, err := windows.GetNamedSecurityInfo(path, windows.SE_FILE_OBJECT, windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		t.Fatal(err)
	}
	return sd
}

func checkPrivateStore(t *testing.T, root, shared string) {
	t.Helper()
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{root, filepath.Join(root, "peers"), filepath.Join(root, "identity.pub"), filepath.Join(root, ".store.lock"), filepath.Join(shared, ".crypto_seed")} {
		sd := storeDACL(t, path)
		control, _, err := sd.Control()
		if err != nil || control&windows.SE_DACL_PROTECTED == 0 {
			t.Fatal("unprotected state ACL")
		}
		acl, _, err := sd.DACL()
		if err != nil || acl == nil || acl.AceCount != 2 {
			t.Fatal("unexpected state ACL")
		}
		var hasUser, hasSystem bool
		for i := uint32(0); i < uint32(acl.AceCount); i++ {
			var ace *windows.ACCESS_ALLOWED_ACE
			if err = windows.GetAce(acl, i, &ace); err != nil {
				t.Fatal(err)
			}
			id := (*windows.SID)(unsafe.Pointer(&ace.SidStart))
			if ace.Header.AceType != windows.ACCESS_ALLOWED_ACE_TYPE || ace.Header.AceFlags&windows.INHERITED_ACE != 0 {
				t.Fatal("expected explicit allow entries")
			}
			hasUser = hasUser || id.Equals(user.User.Sid)
			hasSystem = hasSystem || id.IsWellKnown(windows.WinLocalSystemSid)
		}
		if !hasUser || !hasSystem {
			t.Fatal("unexpected principals")
		}
	}
}
