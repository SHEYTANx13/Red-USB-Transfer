# Hardware compatibility

The authoritative facts here come from Microsoft's USB4 inter-domain
documentation and the USB4 connection-manager docs; deviations and unknowns
are labeled.

## Supported link classes (first release)

1. **Windows 11 USB4NET inter-domain adapter** (primary, mandatory).
   Windows 11's in-box connection manager enumerates a USB4 P2P network
   adapter (driver `USB4P2PNetAdapter.sys`, documented compatible ID
   `USB4\USB4NET`) and assigns a link-local IPv4 address (169.254/16).
2. **Thunderbolt 3 peer link** where Windows exposes the supported network
   adapter and the link verifies (Microsoft documents USB4↔TB3
   compatibility over suitable cables).
3. **Active USB bridge cable profiles** — only when the cable enumerates a
   standard network interface **and** the user enables a matching
   compatibility profile in settings. This is a separately tested profile,
   never "any USB cable works".

## What RUSBT classifies, and how

Signals (evidence recorded per adapter, visible in Diagnostics):

| Signal | Weight | Source |
| --- | --- | --- |
| Driver service `USB4P2PNetAdapter` | primary | SetupAPI driver key / registry correlation |
| Compatible ID `USB4\USB4NET` or hardware ID under `USB4\` | primary | PnP device properties |
| Thunderbolt networking bridge service | secondary profile | driver key |
| User-enabled bridge-cable profile match | opt-in only | settings |
| Description contains "USB4" | evidence only — never sufficient | IP Helper |
| 169.254/16 address | evidence only — never sufficient | IP Helper |

A "candidate" verdict only means "worth probing for a RUSBT peer". The link
is usable only after an interface-bound mutual-TLS handshake succeeds.
Wi-Fi (IfType 71) and loopback (24) are structurally rejected.

## Not supported

- **Passive USB-B ↔ USB-C / USB-A ↔ USB-C cables**: Type-A/Type-B are
  host-to-device; two PCs connected this way enumerate nothing usable.
- **Charge-only or USB 2.0 USB-C cables**: no PC-to-PC data path.
- **Generic USB Ethernet adapters** used to bridge two PCs through an
  external device: not a direct USB link; classified as ordinary NICs.
- **RDMA over USB4**: Microsoft ships this only as an Insider Experimental
  preview (build 29716.1001) requiring test signing and Secure Boot off.
  RUSBT v1 never uses it; see brief §17 and docs/security.md.
- Custom kernel USB drivers, libusb/WinUSB host-to-host tricks, and any
  modification of USB4 firmware or Windows networking internals.

## Negotiated speed honesty

The USB4 specification allows up to 80 Gbit/s on supported hardware and
certified cables — an upper protocol capability, never a file-copy rate.
RUSBT displays:

- the classified link type and adapter,
- the interface's link state and (when Windows reports it reliably) the
  negotiated rate, labeled as **link rate**,
- **measured application throughput** from real transfers,
- raw TCP capacity only from an NTTTCP run the user performs (Microsoft's
  documented 8-stream, 60,000-byte, 60-second guidance).

## Checklist before buying or connecting a cable

1. Both PCs: USB4 or Thunderbolt 3 over the intended port (OEM spec sheet).
2. Certified USB4 40 Gbit/s cable (Thunderbolt 3 cable if one PC is TB3).
3. Windows 11, current updates, on both machines.
4. If it doesn't come up: try another certified cable/port, install OEM
   chipset/USB4 firmware updates via OEM channels, and check that no MDM
   policy blocks the `USB4\USB4NET` compatible ID. Never install a custom
   driver for this.
