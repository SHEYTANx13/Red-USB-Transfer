//go:build windows

package identity

import (
	"fmt"
	"unsafe"

	"golang.org/x/sys/windows"
)

// DPAPI is used with documented Crypt32.dll exports. We define DATA_BLOB
// ourselves (identical C layout) so the struct remains explicit at this call
// boundary.
const cryptProtectUIForbidden = 0x1

type dataBlob struct {
	cbData uint32
	pbData *byte
}

var (
	modCrypt32             = windows.NewLazySystemDLL("Crypt32.dll")
	procCryptProtectData   = modCrypt32.NewProc("CryptProtectData")
	procCryptUnprotectData = modCrypt32.NewProc("CryptUnprotectData")

	modKernel32   = windows.NewLazySystemDLL("Kernel32.dll")
	procLocalFree = modKernel32.NewProc("LocalFree")
)

func bytesToBlob(b []byte) dataBlob {
	if len(b) == 0 {
		return dataBlob{}
	}
	return dataBlob{cbData: uint32(len(b)), pbData: &b[0]}
}

func blobToBytes(b dataBlob) []byte {
	if b.cbData == 0 || b.pbData == nil {
		return nil
	}
	out := make([]byte, b.cbData)
	copy(out, unsafe.Slice(b.pbData, b.cbData))
	return out
}

// dpapiProtect encrypts data with Windows DPAPI in the current-user scope.
// The output is an opaque DPAPI blob; only the same Windows user on the same
// machine can decrypt it. Plaintext keys never touch disk.
func dpapiProtect(plain []byte) ([]byte, error) {
	in := bytesToBlob(plain)
	descr, _ := windows.UTF16PtrFromString("rusbt-device-key")
	var out dataBlob
	r, _, err := procCryptProtectData.Call(
		uintptr(unsafe.Pointer(&in)),
		uintptr(unsafe.Pointer(descr)),
		0, // optional entropy
		0, // reserved
		0, // prompt struct
		cryptProtectUIForbidden,
		uintptr(unsafe.Pointer(&out)),
	)
	if r == 0 {
		return nil, fmt.Errorf("dpapi protect: %w", err)
	}
	defer localFree(out)
	return blobToBytes(out), nil
}

// dpapiUnprotect decrypts a DPAPI blob.
func dpapiUnprotect(blob []byte) ([]byte, error) {
	if len(blob) == 0 {
		return nil, fmt.Errorf("dpapi unprotect: empty blob")
	}
	in := bytesToBlob(blob)
	var out dataBlob
	r, _, err := procCryptUnprotectData.Call(
		uintptr(unsafe.Pointer(&in)),
		0, // description out
		0, // optional entropy
		0, // reserved
		0, // prompt struct
		cryptProtectUIForbidden,
		uintptr(unsafe.Pointer(&out)),
	)
	if r == 0 {
		return nil, fmt.Errorf("dpapi unprotect: %w", err)
	}
	defer localFree(out)
	return blobToBytes(out), nil
}

func localFree(b dataBlob) {
	if b.pbData != nil {
		_, _, _ = procLocalFree.Call(uintptr(unsafe.Pointer(b.pbData)))
	}
}
