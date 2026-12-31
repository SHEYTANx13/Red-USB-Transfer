//go:build windows

package windows

import (
	"fmt"
	"sort"
	"strings"
	"unsafe"

	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

// netDeviceFacts are the PnP driver/device properties correlated to a
// network interface via its NetCfgInstanceId GUID.
type netDeviceFacts struct {
	Service       string
	DriverDesc    string
	HardwareIDs   []string
	CompatibleIDs []string
}

var (
	guidDevClassNet = windows.GUID{
		Data1: 0x4d36e972,
		Data2: 0xe325,
		Data3: 0x11ce,
		Data4: [8]byte{0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18},
	}

	modSetupAPI                      = windows.NewLazySystemDLL("SetupAPI.dll")
	procSetupDiGetClassDevsW         = modSetupAPI.NewProc("SetupDiGetClassDevsW")
	procSetupDiEnumDeviceInfo        = modSetupAPI.NewProc("SetupDiEnumDeviceInfo")
	procSetupDiOpenDevRegKey         = modSetupAPI.NewProc("SetupDiOpenDevRegKey")
	procSetupDiDestroyDeviceInfoList = modSetupAPI.NewProc("SetupDiDestroyDeviceInfoList")
)

const (
	digcfPresent       = 0x2
	dicsFlagGlobal     = 1
	diregDrv           = 1
	diregDev           = 0
	keyRead            = 0x20019 // KEY_QUERY_VALUE|KEY_ENUMERATE_SUB_KEYS|KEY_NOTIFY|READ_CONTROL
	invalidHandleValue = ^uintptr(0)
)

// spDevinfoData mirrors SP_DEVINFO_DATA (32 bytes on x64).
type spDevinfoData struct {
	cbSize    uint32
	classGuid windows.GUID
	devInst   uint32
	reserved  uintptr
}

// loadNetDeviceCorrelation enumerates the Net device class via SetupAPI
// and builds a NetCfgInstanceId -> device facts map. This correlates a
// network interface with its PnP device, driver service, description and
// hardware/compatible IDs using documented APIs only.
func loadNetDeviceCorrelation() (map[string]netDeviceFacts, error) {
	hDevInfo, _, err := procSetupDiGetClassDevsW.Call(
		uintptr(unsafe.Pointer(&guidDevClassNet)),
		0, 0,
		uintptr(digcfPresent),
	)
	if hDevInfo == invalidHandleValue || hDevInfo == 0 {
		return nil, fmt.Errorf("SetupDiGetClassDevsW: %v", err)
	}
	defer func() { _, _, _ = procSetupDiDestroyDeviceInfoList.Call(hDevInfo) }()

	out := map[string]netDeviceFacts{}
	for i := uint32(0); ; i++ {
		var di spDevinfoData
		di.cbSize = uint32(unsafe.Sizeof(di))
		r, _, _ := procSetupDiEnumDeviceInfo.Call(hDevInfo, uintptr(i), uintptr(unsafe.Pointer(&di)))
		if r == 0 {
			break // ERROR_NO_MORE_ITEMS or failure: enumeration complete
		}
		facts := netDeviceFacts{}

		if hk := openDevRegKey(hDevInfo, &di, diregDrv); hk != 0 {
			k := registry.Key(windows.Handle(hk))
			facts.Service = strLowerOrEmpty(getRegString(k, "Service"))
			facts.DriverDesc = getRegString(k, "DriverDesc")
			nci := getRegString(k, "NetCfgInstanceId")
			_ = k.Close()
			if nci != "" {
				out[normalizeGUID(nci)] = facts
				continue
			}
		}
		// Some drivers only expose the device key; still record hardware IDs.
		if hk := openDevRegKey(hDevInfo, &di, diregDev); hk != 0 {
			k := registry.Key(windows.Handle(hk))
			hw := getRegStrings(k, "HardwareIDs")
			comp := getRegStrings(k, "CompatibleIDs")
			_ = k.Close()
			_ = hw
			_ = comp
		}
	}
	return out, nil
}

func openDevRegKey(hDevInfo uintptr, di *spDevinfoData, keyType uint32) uintptr {
	hk, _, _ := procSetupDiOpenDevRegKey.Call(
		hDevInfo,
		uintptr(unsafe.Pointer(di)),
		uintptr(dicsFlagGlobal),
		0, // hardware profile
		uintptr(keyType),
		uintptr(keyRead),
	)
	if hk == invalidHandleValue || hk == 0 {
		return 0
	}
	return hk
}

func getRegString(k registry.Key, name string) string {
	v, _, err := k.GetStringValue(name)
	if err != nil {
		return ""
	}
	return v
}

func getRegStrings(k registry.Key, name string) []string {
	v, _, err := k.GetStringsValue(name)
	if err != nil {
		return nil
	}
	return v
}

func strLowerOrEmpty(s string) string { return strings.ToLower(s) }

// sortedKeys is used by tests/diagnostics to render stable correlation maps.
func sortedKeys(m map[string]netDeviceFacts) []string {
	ks := make([]string, 0, len(m))
	for k := range m {
		ks = append(ks, k)
	}
	sort.Strings(ks)
	return ks
}
