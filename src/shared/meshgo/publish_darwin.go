package ncmesh

import (
	"errors"
	"os"

	"golang.org/x/sys/unix"
)

func publishNoReplace(from, to string) error {
	err := unix.RenamexNp(from, to, unix.RENAME_EXCL)
	if errors.Is(err, unix.ENOSYS) || errors.Is(err, unix.EINVAL) || errors.Is(err, unix.ENOTSUP) {
		return os.Link(from, to)
	}
	return err
}
