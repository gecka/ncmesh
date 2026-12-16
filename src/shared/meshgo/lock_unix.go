//go:build unix

package ncmesh

import (
	"os"
	"path/filepath"

	"golang.org/x/sys/unix"
)

func lockFile(f *os.File) error { return unix.Flock(int(f.Fd()), unix.LOCK_EX|unix.LOCK_NB) }
func syncDir(path string) error {
	dir, err := os.Open(path)
	if err != nil {
		return err
	}
	defer dir.Close()
	return dir.Sync()
}

func openNoFollow(path string, flags int) (*os.File, error) {
	return os.OpenFile(path, flags|unix.O_NOFOLLOW|unix.O_NONBLOCK, 0600)
}

func ensureDir(dir string, kind directoryKind) error {
	if err := os.MkdirAll(dir, 0700); err != nil || kind == externalDir {
		return err
	}
	// MkdirAll accepts links to existing directories. Check the final
	// component before creating the lock or writing peer state.
	f, err := openNoFollow(filepath.Clean(dir), os.O_RDONLY|unix.O_DIRECTORY)
	if err != nil {
		return err
	}
	return f.Close()
}

func createPrivateTemp(dir string) (*os.File, error) { return os.CreateTemp(dir, ".mesh-*.tmp") }
