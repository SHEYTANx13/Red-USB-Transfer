//go:build windows

package windows

import (
	"fmt"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

// PnP notifications via CM_Register_Notification (Configuration Manager,
// documented API) and IP interface changes via NotifyIpInterfaceChange
// (IP Helper, documented API). Callbacks do no work: they only signal a
// channel so the scan loop performs all enumeration asynchronously
// (brief §3.C: callbacks must be fast).

var (
	modCfgMgr32                  = windows.NewLazySystemDLL("CfgMgr32.dll")
	procCMRegisterNotification   = modCfgMgr32.NewProc("CM_Register_Notification")
	procCMUnregisterNotification = modCfgMgr32.NewProc("CM_Unregister_Notification")

	modIphlpapi                 = windows.NewLazySystemDLL("Iphlpapi.dll")
	procNotifyIpInterfaceChange = modIphlpapi.NewProc("NotifyIpInterfaceChange")
	procCancelMibChangeNotify2  = modIphlpapi.NewProc("CancelMibChangeNotify2")
)

// CM_NOTIFY_FILTER_TYPE constants (cfgmgr32.h).
const (
	cmNotifyFilterTypeDeviceInterface       = 0
	cmNotifyFilterTypeDeviceInstance        = 1
	cmNotifyFilterTypeAllDeviceInterfaces   = 2
	cmNotifyFilterFlagAllInterfaceInstances = 0x1
)

// cmNotifyFilter mirrors CM_NOTIFY_FILTER using the AllDeviceInterfaces
// union member (x64 layout: 4x DWORD header + GUID = 32 bytes).
type cmNotifyFilter struct {
	cbSize     uint32
	flags      uint32
	filterType uint32
	reserved   uint32
	classGuid  windows.GUID
}

// cmNotifyEventData mirrors CM_NOTIFY_EVENT_DATA. We only need the header;
// the payload is never parsed in callbacks.
type cmNotifyEventData struct {
	filterType uint32
	reserved   uint32
	classGuid  windows.GUID
}

// RegisterDeviceNotifications registers an all-device-interfaces PnP filter
// and returns (notify handle, event channel). The channel receives a value
// whenever the callback fires; the receiver must trigger a debounced rescan.
func RegisterDeviceNotifications() (uintptr, <-chan struct{}, error) {
	var filter cmNotifyFilter
	filter.cbSize = uint32(unsafe.Sizeof(filter))
	filter.filterType = cmNotifyFilterTypeAllDeviceInterfaces
	filter.flags = cmNotifyFilterFlagAllInterfaceInstances

	ch := make(chan struct{}, 16)
	callback := syscall.NewCallback(func(h uintptr, ctx uintptr, action uint32, data *cmNotifyEventData, dataSize uint32) uintptr {
		// Non-blocking signal: the scan loop owns all work.
		select {
		case ch <- struct{}{}:
		default:
		}
		return 0 // ERROR_SUCCESS
	})

	var hNotify uintptr
	r, _, err := procCMRegisterNotification.Call(
		uintptr(unsafe.Pointer(&filter)),
		uintptr(filter.cbSize),
		callback,
		uintptr(unsafe.Pointer(&hNotify)),
	)
	if r != 0 {
		return 0, nil, fmt.Errorf("CM_Register_Notification: configret=0x%x err=%v", r, err)
	}
	return hNotify, ch, nil
}

// UnregisterDeviceNotifications releases the CM notification handle.
func UnregisterDeviceNotifications(hNotify uintptr) {
	if hNotify != 0 {
		_, _, _ = procCMUnregisterNotification.Call(hNotify)
	}
}

// MIB_IPINTERFACE_ROW x64 layout (netioapi.h). Only InterfaceLuid and
// InterfaceIndex are read; the full struct is reproduced to keep offsets
// exact. ZoneIndices[16], offload bitfields as ULONG, enums as ULONG.
type mibIpInterfaceRow struct {
	family                               uint16
	_                                    [6]byte // padding before 8-aligned NET_LUID
	interfaceLuid                        uint64
	interfaceIndex                       uint32
	maxReassemblySize                    uint32
	interfaceIdentifier                  uint64
	minRouterAdvertisementInterval       uint32
	maxRouterAdvertisementInterval       uint32
	advertisingEnabled                   uint8
	forwardingEnabled                    uint8
	weakHostSend                         uint8
	weakHostReceive                      uint8
	useAutomaticMetric                   uint8
	useNeighborUnreachabilityDetection   uint8
	managedAddressConfigurationSupported uint8
	otherStatefulConfigurationSupported  uint8
	advertiseDefaultRoute                uint8
	routerDiscoveryBehavior              uint32
	dadTransmits                         uint32
	baseReachableTime                    uint32
	retransmitTime                       uint32
	pathMtuDiscoveryTimeout              uint32
	linkLocalAddressBehavior             uint32
	linkLocalAddressTimeout              uint32
	zoneIndices                          [16]uint32
	sitePrefixLength                     uint32
	metric                               uint32
	nlMtu                                uint32
	connected                            uint8
	supportsWakeUpPatterns               uint8
	supportsNeighborDiscovery            uint8
	supportsRouterDiscovery              uint8
	reachableTime                        uint32
	transmitOffload                      uint32
	receiveOffload                       uint32
	disableDefaultRoutes                 uint8
}

// RegisterIpInterfaceNotifications registers a NotifyIpInterfaceChange
// callback for all address families and returns (handle, event channel).
// InitialNotification is disabled: the scan loop performs initial
// enumeration itself, avoiding a notification/enumeration race.
func RegisterIpInterfaceNotifications() (uintptr, <-chan struct{}, error) {
	ch := make(chan struct{}, 16)
	callback := syscall.NewCallback(func(ctx uintptr, row *mibIpInterfaceRow, notifyType uint32) uintptr {
		select {
		case ch <- struct{}{}:
		default:
		}
		return 0
	})
	var h uintptr
	r, _, err := procNotifyIpInterfaceChange.Call(
		uintptr(afUnspec),
		callback,
		0, // caller context
		0, // InitialNotification = FALSE
		uintptr(unsafe.Pointer(&h)),
	)
	if r != 0 {
		return 0, nil, fmt.Errorf("NotifyIpInterfaceChange: status=0x%x err=%v", r, err)
	}
	return h, ch, nil
}

// UnregisterIpInterfaceNotifications cancels the IP notification.
func UnregisterIpInterfaceNotifications(h uintptr) {
	if h != 0 {
		_, _, _ = procCancelMibChangeNotify2.Call(h)
	}
}
