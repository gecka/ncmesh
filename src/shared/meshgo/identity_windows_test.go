package ncmesh

import (
	"encoding/binary"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"unsafe"

	"golang.org/x/sys/windows"
)

func TestWindowsStorePermissions(t *testing.T) {
	t.Run("DirectoryRepair", func(t *testing.T) {
		root := filepath.Join(t.TempDir(), "state")
		child := filepath.Join(root, "shared")
		if err := os.MkdirAll(child, 0700); err != nil {
			t.Fatal(err)
		}
		before := directoryACL(t, child)
		compareDirectoryACL(t, "repeat read", before, directoryACL(t, child))
		if err := ensureDir(root, ownedDir); err != nil {
			t.Fatal(err)
		}
		after := directoryACL(t, child)
		compareDirectoryACL(t, "parent repair", before, after)
		if err := ensureDir(child, externalDir); err != nil {
			t.Fatal(err)
		}
		compareDirectoryACL(t, "external open", after, directoryACL(t, child))
	})
	for _, peer := range []string{"Go", "Rust"} {
		t.Run(peer, func(t *testing.T) {
			node := os.Getenv("NCMESH_NODE")
			if peer == "Rust" && node == "" {
				t.Skip("set NCMESH_NODE to a built mesh-node executable")
			}
			open := func(root, shared string) error {
				if peer == "Rust" {
					args := []string{"keygen", "--state-dir", root}
					if shared != "" {
						args = append(args, "--seed-dir", shared)
					}
					return exec.Command(node, args...).Run()
				}
				s, _, err := openStore(root, shared)
				if err != nil {
					return err
				}
				return s.lock.Close()
			}
			t.Run("CreateAndReopen", func(t *testing.T) {
				root := filepath.Join(t.TempDir(), "state")
				shared := t.TempDir()
				before := storeDACL(t, shared).String()
				for range 2 {
					if err := open(root, shared); err != nil {
						t.Fatal(err)
					}
					checkPrivateStore(t, root, shared)
					if storeDACL(t, shared).String() != before {
						t.Fatal("external directory permissions changed")
					}
				}
			})
			t.Run("Upgrade", func(t *testing.T) {
				root := filepath.Join(t.TempDir(), "state")
				peers := filepath.Join(root, "peers")
				shared := filepath.Join(root, "shared")
				if err := os.MkdirAll(peers, 0700); err != nil {
					t.Fatal(err)
				}
				if err := os.Mkdir(shared, 0700); err != nil {
					t.Fatal(err)
				}
				// Model an old store with inherited permissions. Even a nested
				// external seed directory must keep its original ACL.
				for _, path := range []string{root, peers, shared} {
					control, _, err := storeDACL(t, path).Control()
					if err != nil || control&windows.SE_DACL_PROTECTED != 0 {
						t.Fatal("expected an unprotected directory before upgrade")
					}
				}
				before := directoryACL(t, shared)
				if err := open(root, shared); err != nil {
					t.Fatal(err)
				}
				checkPrivateStore(t, root, shared)
				compareDirectoryACL(t, "upgrade", before, directoryACL(t, shared))
			})
			t.Run("RepairOnReopen", func(t *testing.T) {
				root := filepath.Join(t.TempDir(), "state")
				if err := open(root, ""); err != nil {
					t.Fatal(err)
				}
				// Keep protection enabled but add an explicit directory listing grant.
				user, err := windows.GetCurrentProcessToken().GetTokenUser()
				if err != nil {
					t.Fatal(err)
				}
				sd, err := windows.SecurityDescriptorFromString("D:P(A;OICI;FA;;;" + user.User.Sid.String() + ")(A;OICI;FA;;;SY)(A;;0x1;;;BA)")
				if err != nil {
					t.Fatal(err)
				}
				acl, _, err := sd.DACL()
				if err != nil || acl == nil || acl.AceCount != 3 {
					t.Fatal("invalid test ACL")
				}
				for _, path := range []string{root, filepath.Join(root, "peers")} {
					if err := windows.SetNamedSecurityInfo(path, windows.SE_FILE_OBJECT,
						windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION, nil, nil, acl, nil); err != nil {
						t.Fatal(err)
					}
				}
				if err := open(root, ""); err != nil {
					t.Fatal(err)
				}
				checkPrivateStore(t, root, root)
			})
			t.Run("RejectJunction", func(t *testing.T) {
				base := t.TempDir()
				root := filepath.Join(base, "state")
				target := filepath.Join(base, "target")
				for _, dir := range []string{root, target} {
					if err := os.Mkdir(dir, 0700); err != nil {
						t.Fatal(err)
					}
				}
				cmd := exec.Command("cmd.exe", "/d", "/c", "mklink", "/J", "state\\peers", "target")
				cmd.Dir = base
				if err := cmd.Run(); err != nil {
					t.Fatal(err)
				}
				before := storeDACL(t, target).String()
				if err := open(root, ""); err == nil {
					t.Fatal("accepted a junction as the peers directory")
				}
				if storeDACL(t, target).String() != before {
					t.Fatal("changed the junction target's permissions")
				}
			})
		})
	}
}

// Compare file and kernel views of the same ACL. Compare every ACE byte in order, including
// the mask, inheritance flags and SID. Never log the descriptors or SIDs.
type aclSnapshot struct {
	named, handle, kernel string
	control               windows.SECURITY_DESCRIPTOR_CONTROL
	entries               uint16
}

func directoryACL(t *testing.T, path string) aclSnapshot {
	t.Helper()
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	sd, err := windows.GetSecurityInfo(windows.Handle(f.Fd()), windows.SE_FILE_OBJECT, windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		t.Fatal(err)
	}
	acl, _, err := sd.DACL()
	if err != nil || acl == nil {
		t.Fatal("missing directory ACL")
	}
	control, _, err := sd.Control()
	if err != nil {
		t.Fatal(err)
	}
	kernel, err := windows.GetSecurityInfo(windows.Handle(f.Fd()), windows.SE_KERNEL_OBJECT, windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		t.Fatal(err)
	}
	return aclSnapshot{aclEntries(t, storeDACL(t, path)), aclEntries(t, sd), aclEntries(t, kernel), control, acl.AceCount}
}

func compareDirectoryACL(t *testing.T, step string, before, after aclSnapshot) {
	t.Helper()
	if before == after {
		return
	}
	t.Errorf("%s changed directory ACL: named=%t handle=%t kernel=%t control=%x->%x entries=%d->%d",
		step, before.named != after.named, before.handle != after.handle, before.kernel != after.kernel,
		before.control, after.control, before.entries, after.entries)
	for _, view := range []struct{ name, a, b string }{
		{"file", before.handle, after.handle}, {"kernel", before.kernel, after.kernel},
	} {
		a, b := view.a, view.b
		for i := 0; len(a) >= 8 && len(b) >= 8; i++ {
			na, nb := int(binary.LittleEndian.Uint16([]byte(a[2:4]))), int(binary.LittleEndian.Uint16([]byte(b[2:4])))
			if na < 8 || nb < 8 || na > len(a) || nb > len(b) {
				t.Fatal("invalid ACE size")
			}
			if a[:na] != b[:nb] {
				t.Logf("%s entry %d type=%d->%d flags=%x->%x mask=%x->%x bodyChanged=%t",
					view.name, i, a[0], b[0], a[1], b[1], a[4:8], b[4:8], a[8:na] != b[8:nb])
			}
			a, b = a[na:], b[nb:]
		}
	}

}

func aclEntries(t *testing.T, sd *windows.SECURITY_DESCRIPTOR) string {
	t.Helper()
	acl, _, err := sd.DACL()
	if err != nil || acl == nil {
		t.Fatal("missing directory ACL")
	}
	var data []byte
	for i := uint32(0); i < uint32(acl.AceCount); i++ {
		var ace *windows.ACCESS_ALLOWED_ACE
		if err := windows.GetAce(acl, i, &ace); err != nil {
			t.Fatal(err)
		}
		// GetAce returns the variable-length entry, including its header.
		data = append(data, unsafe.Slice((*byte)(unsafe.Pointer(ace)), ace.Header.AceSize)...)
	}
	return string(data)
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
			if path == root || path == filepath.Join(root, "peers") {
				const inherit = windows.OBJECT_INHERIT_ACE | windows.CONTAINER_INHERIT_ACE
				if ace.Header.AceFlags&inherit != inherit {
					t.Fatal("private directory grants must cover new children")
				}
			}
			hasUser = hasUser || id.Equals(user.User.Sid)
			hasSystem = hasSystem || id.IsWellKnown(windows.WinLocalSystemSid)
		}
		if !hasUser || !hasSystem {
			t.Fatal("unexpected principals")
		}
	}
}
