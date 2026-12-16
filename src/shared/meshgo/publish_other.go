//go:build unix && !linux && !darwin

package ncmesh

import "os"

func publishNoReplace(from, to string) error { return os.Link(from, to) }
