//go:build !windows

package identity

import "fmt"

// dpapiProtect has no non-Windows implementation: non-Windows platforms are
// development targets only, and the store uses the PLAIN-DEV-ONLY marker.
func dpapiProtect(plain []byte) ([]byte, error) {
	return nil, fmt.Errorf("dpapi is only available on Windows; non-Windows is a dev target")
}

func dpapiUnprotect(blob []byte) ([]byte, error) {
	return nil, fmt.Errorf("dpapi is only available on Windows; non-Windows is a dev target")
}
