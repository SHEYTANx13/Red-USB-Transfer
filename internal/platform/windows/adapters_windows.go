//go:build windows

// Package windows implements the Windows platform integration for RUSBT:
// network adapter enumeration (IP Helper), PnP device correlation
// (SetupAPI), and change notifications (Configuration Manager / IP Helper).
// All access uses documented APIs; nothing here modifies system state.
package windows

import (
	"fmt"
	"unsafe"

	"golang.org/x/sys/windows"

	"rusbt/internal/classify"
)

const (
	afUnspec = 0
	afInet   = 2
)

// utf16PtrString reads a null-terminated UTF-16 string from a pointer.
func utf16PtrString(p *uint16) string {
	if p == nil {
		return ""
	}
	var buf []uint16
	for i := uintptr(0); i < 8192; i++ {
		c := *(*uint16)(unsafe.Pointer(uintptr(unsafe.Pointer(p)) + i*2))
		if c == 0 {
			return string(utf16Decode(buf))
		}
		buf = append(buf, c)
	}
	return string(utf16Decode(buf))
}

func utf16Decode(s []uint16) []rune {
	var out []rune
	for i := 0; i < len(s); i++ {
		r := rune(s[i])
		if r >= 0xD800 && r < 0xDC00 && i+1 < len(s) {
			r2 := rune(s[i+1])
			if r2 >= 0xDC00 && r2 < 0xE000 {
				out = append(out, ((r-0xD800)<<10|(r2-0xDC00))+0x10000)
				i++
				continue
			}
		}
		out = append(out, r)
	}
	return out
}

func cStringToGo(p *byte) string {
	if p == nil {
		return ""
	}
	var b []byte
	for i := uintptr(0); i < 512; i++ {
		c := *(*byte)(unsafe.Pointer(uintptr(unsafe.Pointer(p)) + i))
		if c == 0 {
			return string(b)
		}
		b = append(b, c)
	}
	return string(b)
}

// firstIPv4LinkLocal returns the adapter's IPv4 link-local (169.254/16)
// address — the documented norm for USB4NET — so the transfer engine can
// bind to the exact address instead of guessing.
func firstIPv4LinkLocal(first *windows.IpAdapterUnicastAddress) (string, bool) {
	for a := first; a != nil; a = a.Next {
		ip := a.Address.IP()
		if ip == nil {
			continue
		}
		ip4 := ip.To4()
		if ip4 != nil && ip4.IsLinkLocalUnicast() {
			return ip4.String(), true
		}
	}
	return "", false
}

// enumerateAdapters gathers facts for every present network adapter using
// GetAdaptersAddresses (IP Helper, documented API).
func enumerateAdapters() ([]classify.AdapterFacts, error) {
	var size uint32
	flags := uint32(windows.GAA_FLAG_SKIP_ANYCAST | windows.GAA_FLAG_SKIP_MULTICAST | windows.GAA_FLAG_SKIP_DNS_SERVER)
	err := windows.GetAdaptersAddresses(afUnspec, flags, 0, nil, &size)
	if err != nil && err != windows.ERROR_BUFFER_OVERFLOW {
		return nil, fmt.Errorf("GetAdaptersAddresses (size probe): %w", err)
	}
	if size == 0 {
		return nil, nil
	}
	buf := make([]byte, size)
	head := (*windows.IpAdapterAddresses)(unsafe.Pointer(&buf[0]))
	if err := windows.GetAdaptersAddresses(afUnspec, flags, 0, head, &size); err != nil {
		return nil, fmt.Errorf("GetAdaptersAddresses: %w", err)
	}

	devInfo, err := loadNetDeviceCorrelation()
	if err != nil {
		// Non-fatal: correlation is a primary signal, but a partial failure
		// must not hide the adapter from diagnostics.
		devInfo = map[string]netDeviceFacts{}
	}

	var out []classify.AdapterFacts
	for a := head; a != nil; a = a.Next {
		guid := ""
		if a.AdapterName != nil {
			// AdapterName is a null-terminated ANSI string: the NetCfgInstanceId.
			guid = cStringToGo(a.AdapterName)
		}
		f := classify.AdapterFacts{
			InterfaceIndex: int(a.IfIndex),
			AdapterGUID:    guid,
			FriendlyName:   utf16PtrString(a.FriendlyName),
			Description:    utf16PtrString(a.Description),
			IfType:         a.IfType,
			OperStatus:     a.OperStatus,
		}
		if ll, ok := firstIPv4LinkLocal(a.FirstUnicastAddress); ok {
			f.HasIPv4LinkLocal = true
			f.LocalIPv4 = ll
		}
		if d, ok := devInfo[normalizeGUID(guid)]; ok {
			f.ServiceName = d.Service
			f.DriverDesc = d.DriverDesc
			f.HardwareIDs = d.HardwareIDs
			f.CompatibleIDs = d.CompatibleIDs
		}
		out = append(out, f)
	}
	return out, nil
}

// normalizeGUID strips braces and lower-cases for stable correlation.
func normalizeGUID(g string) string {
	s := []byte(g)
	if len(s) >= 2 && s[0] == '{' && s[len(s)-1] == '}' {
		s = s[1 : len(s)-1]
	}
	out := make([]byte, len(s))
	for i, c := range s {
		if c >= 'A' && c <= 'Z' {
			c += 32
		}
		out[i] = c
	}
	return string(out)
}
