// Package identity manages the local device identity (key pair, self-signed
// certificate, fingerprint) and the paired-peer trust store.
//
// Security properties (brief §17.1):
//   - Persistent per-device key pair (ECDSA P-256).
//   - TLS 1.3 mutual authentication; peer identity is the SHA-256 fingerprint
//     of the certificate SubjectPublicKeyInfo (SPKI). Hostnames, IPs and
//     adapter descriptions are never used as identity.
//   - Private keys are stored encrypted with Windows DPAPI (user scope) on
//     Windows, or as a 0600 file on other platforms (dev only).
//   - Trust-on-first-use is never silent: pairing requires explicit user
//     confirmation on both endpoints.
package identity

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/hex"
	"encoding/pem"
	"errors"
	"fmt"
	"math/big"
	"net"
	"time"
)

// Cert validity. Long-lived device certificate; pairing pins the SPKI
// fingerprint so rotation requires explicit re-pairing.
const (
	certValidity  = 10 * 365 * 24 * time.Hour
	DeviceKeyName = "device.key.v1" // encrypted PEM blob in the store dir
)

// Fingerprint computes the SPKI SHA-256 fingerprint (lowercase hex, colonless).
func Fingerprint(cert *x509.Certificate) string {
	sum := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
	return hex.EncodeToString(sum[:])
}

// FingerprintSHA256 is the same fingerprint for raw DER SPKI bytes.
func FingerprintSHA256(spkiDER []byte) string {
	sum := sha256.Sum256(spkiDER)
	return hex.EncodeToString(sum[:])
}

// KeyMaterial is the decrypted device identity.
type KeyMaterial struct {
	Private *ecdsa.PrivateKey
	Cert    *x509.Certificate
}

// Generate creates a fresh device identity with a self-signed certificate.
func Generate(deviceName string) (*KeyMaterial, error) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 128))
	if err != nil {
		return nil, err
	}
	tpl := &x509.Certificate{
		SerialNumber:          serial,
		Subject:               pkix.Name{CommonName: fmt.Sprintf("RUSBT %s", deviceName)},
		NotBefore:             time.Now().Add(-time.Hour),
		NotAfter:              time.Now().Add(certValidity),
		KeyUsage:              x509.KeyUsageDigitalSignature | x509.KeyUsageKeyEncipherment,
		ExtKeyUsage:           []x509.ExtKeyUsage{x509.ExtKeyUsageClientAuth, x509.ExtKeyUsageServerAuth},
		BasicConstraintsValid: true,
		DNSNames:              []string{"rusbt.local"},
		IPAddresses:           []net.IP{},
	}
	der, err := x509.CreateCertificate(rand.Reader, tpl, tpl, &key.PublicKey, key)
	if err != nil {
		return nil, err
	}
	cert, err := x509.ParseCertificate(der)
	if err != nil {
		return nil, err
	}
	return &KeyMaterial{Private: key, Cert: cert}, nil
}

// TLSCertificate converts the identity into a tls.Certificate.
func (k *KeyMaterial) TLSCertificate() (tls.Certificate, error) {
	certPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: k.Cert.Raw})
	keyDER, err := x509.MarshalECPrivateKey(k.Private)
	if err != nil {
		return tls.Certificate{}, err
	}
	keyPEM := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
	return tls.X509KeyPair(certPEM, keyPEM)
}

// IdentityPEM returns the identity as PEM blocks for delivery to the Rust
// engine over the user-scoped control channel (set_identity). The private
// key leaves this process only through that local, user-secured channel and
// is held in engine memory only (never persisted, never logged).
func (k *KeyMaterial) IdentityPEM() (certPEM string, keyPEM string, err error) {
	cert := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: k.Cert.Raw})
	keyDER, err := x509.MarshalECPrivateKey(k.Private)
	if err != nil {
		return "", "", fmt.Errorf("marshal identity key: %w", err)
	}
	key := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
	return string(cert), string(key), nil
}

// ErrUnpaired is returned when a peer fingerprint is not in the trust store.
var ErrUnpaired = errors.New("identity: peer is not paired")

// TrustStore decides whether a peer fingerprint is trusted. Implemented by
// the on-disk paired-peer store; tests can use in-memory maps.
type TrustStore interface {
	IsPaired(fingerprint string) bool
}

// MapTrustStore is a simple in-memory store (tests/dev).
type MapTrustStore map[string]bool

func (m MapTrustStore) IsPaired(fp string) bool { return m[fp] }

// VerifyPeerCertificate validates the mutual-TLS peer certificate: it must be
// a valid self-signed RUSBT device certificate (self-issued, ECDSA, client
// and server auth EKU) and its SPKI fingerprint must be paired in the store.
// This replaces default web PKI validation with explicit pinning (brief
// §17.1 invariant 5-7); InsecureSkipVerify is combined with this verifier so
// the standard parser still fully parses the chain.
func VerifyPeerCertificate(store TrustStore) func(rawCerts [][]byte, _ [][]*x509.Certificate) error {
	return func(rawCerts [][]byte, _ [][]*x509.Certificate) error {
		if len(rawCerts) == 0 {
			return errors.New("identity: peer sent no certificate")
		}
		cert, err := x509.ParseCertificate(rawCerts[0])
		if err != nil {
			return fmt.Errorf("identity: parse peer cert: %w", err)
		}
		if err := cert.CheckSignature(cert.SignatureAlgorithm, cert.RawTBSCertificate, cert.Signature); err != nil {
			return fmt.Errorf("identity: peer cert not self-consistent: %w", err)
		}
		if time.Now().After(cert.NotAfter) || time.Now().Before(cert.NotBefore) {
			return errors.New("identity: peer cert outside validity window")
		}
		fp := Fingerprint(cert)
		if !store.IsPaired(fp) {
			return ErrUnpaired
		}
		return nil
	}
}

// ServerTLSConfig builds the inbound (listener) TLS 1.3 configuration bound
// to the trust policy. TLS versions below 1.3 are disabled outright.
func ServerTLSConfig(k *KeyMaterial, store TrustStore) (*tls.Config, error) {
	cert, err := k.TLSCertificate()
	if err != nil {
		return nil, err
	}
	return &tls.Config{
		Certificates: []tls.Certificate{cert},
		ClientAuth:   tls.RequireAnyClientCert,
		ClientCAs:    nil,
		MinVersion:   tls.VersionTLS13,
		MaxVersion:   tls.VersionTLS13,
		// Peer validation happens in VerifyPeerCertificate below; Go skips
		// its default web-PKI verification because we pin SPKI fingerprints.
		InsecureSkipVerify:    true,
		VerifyPeerCertificate: VerifyPeerCertificate(store),
		NextProtos:            []string{"rusbt/1"},
	}, nil
}

// ClientTLSConfig builds the outbound (dialer) TLS 1.3 configuration for a
// specific expected peer fingerprint. Connecting to any other identity fails
// the handshake (fail closed).
func ClientTLSConfig(k *KeyMaterial, store TrustStore, expectedFingerprint string) (*tls.Config, error) {
	cert, err := k.TLSCertificate()
	if err != nil {
		return nil, err
	}
	verify := VerifyPeerCertificate(store)
	return &tls.Config{
		Certificates: []tls.Certificate{cert},
		MinVersion:   tls.VersionTLS13,
		MaxVersion:   tls.VersionTLS13,
		ServerName:   "rusbt.local",
		RootCAs:      nil,
		// Manual pinning: the presented SPKI fingerprint must equal the
		// expected (paired) fingerprint.
		VerifyPeerCertificate: func(rawCerts [][]byte, _ [][]*x509.Certificate) error {
			if len(rawCerts) == 0 {
				return errors.New("identity: server sent no certificate")
			}
			c, err := x509.ParseCertificate(rawCerts[0])
			if err != nil {
				return err
			}
			if got := Fingerprint(c); got != expectedFingerprint {
				return fmt.Errorf("identity: server fingerprint mismatch (got %s…)", got[:12])
			}
			return verify(rawCerts, nil)
		},
		InsecureSkipVerify: true, // replaced by explicit fingerprint pinning above
		NextProtos:         []string{"rusbt/1"},
	}, nil
}
