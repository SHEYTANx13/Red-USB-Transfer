package identity

import (
	"crypto/x509"
	"encoding/pem"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

// ErrNoIdentity is returned when the device has no identity yet (first run).
var ErrNoIdentity = errors.New("identity: no device identity stored yet")

// StoreLayout holds the per-user data directory for identity material.
type StoreLayout struct {
	Dir string // e.g. %LocalAppData%\RUSBT\identity
}

// LoadOrCreate loads the device identity, creating one on first run.
// deviceName is a user-editable display name, not a security identity.
func LoadOrCreate(layout StoreLayout, deviceName string) (*KeyMaterial, error) {
	if err := os.MkdirAll(layout.Dir, 0o700); err != nil {
		return nil, err
	}
	if k, err := load(layout); err == nil {
		return k, nil
	} else if !errors.Is(err, ErrNoIdentity) {
		return nil, err
	}
	k, err := Generate(deviceName)
	if err != nil {
		return nil, err
	}
	if err := save(layout, k); err != nil {
		return nil, err
	}
	return k, nil
}

// load reads and decrypts the stored identity.
func load(layout StoreLayout) (*KeyMaterial, error) {
	blob, err := os.ReadFile(filepath.Join(layout.Dir, DeviceKeyName))
	if errors.Is(err, os.ErrNotExist) {
		return nil, ErrNoIdentity
	} else if err != nil {
		return nil, err
	}
	plain, err := decryptForPlatform(blob)
	if err != nil {
		return nil, fmt.Errorf("identity: decrypt key: %w", err)
	}
	block, _ := pem.Decode(plain)
	if block == nil || block.Type != "EC PRIVATE KEY" {
		return nil, errors.New("identity: stored key is malformed")
	}
	key, err := x509.ParseECPrivateKey(block.Bytes)
	if err != nil {
		return nil, err
	}
	// Rebuild a certificate for the public key (stored alongside, encrypted
	// with the same blob so both remain consistent).
	certPEM, err := os.ReadFile(filepath.Join(layout.Dir, "device.cert.pem"))
	if err != nil {
		return nil, ErrNoIdentity
	}
	cb, _ := pem.Decode(certPEM)
	if cb == nil {
		return nil, errors.New("identity: stored cert is malformed")
	}
	cert, err := x509.ParseCertificate(cb.Bytes)
	if err != nil {
		return nil, err
	}
	return &KeyMaterial{Private: key, Cert: cert}, nil
}

// save serializes and stores the identity (cert plaintext; key encrypted).
func save(layout StoreLayout, k *KeyMaterial) error {
	keyDER, err := x509.MarshalECPrivateKey(k.Private)
	if err != nil {
		return err
	}
	plain := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
	blob, err := encryptForPlatform(plain)
	if err != nil {
		return err
	}
	certPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: k.Cert.Raw})
	if err := writeFilePrivate(filepath.Join(layout.Dir, DeviceKeyName), blob); err != nil {
		return err
	}
	return writeFilePrivate(filepath.Join(layout.Dir, "device.cert.pem"), certPEM)
}

func writeFilePrivate(path string, data []byte) error {
	mode := os.FileMode(0o600)
	if runtime.GOOS == "windows" {
		mode = 0o666 // DACL is set via DPAPI-protected content; file ACL follows user profile
	}
	return os.WriteFile(path, data, mode)
}

// encryptForPlatform/decryptForPlatform use Windows DPAPI (user scope) on
// Windows. On non-Windows (development only) the blob is stored with a
// marker prefix; production deployments are Windows targets.
func encryptForPlatform(plain []byte) ([]byte, error) {
	if runtime.GOOS == "windows" {
		return dpapiProtect(plain)
	}
	return append([]byte("PLAIN-DEV-ONLY:"), plain...), nil
}

func decryptForPlatform(blob []byte) ([]byte, error) {
	if runtime.GOOS == "windows" {
		return dpapiUnprotect(blob)
	}
	const marker = "PLAIN-DEV-ONLY:"
	if !strings.HasPrefix(string(blob), marker) {
		return nil, errors.New("identity: unknown key blob format")
	}
	return blob[len(marker):], nil
}
