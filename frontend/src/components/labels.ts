// Adapter-kind labels mirror the Go classification (internal/classify).
export function LinkKindLabel(kind: string): string {
  switch (kind) {
    case "usb4net":
      return "USB4 P2P (USB4NET)";
    case "thunderbolt-bridge":
      return "Thunderbolt bridge";
    case "bridge-cable":
      return "USB bridge cable (profile)";
    default:
      return "Not a direct USB link";
  }
}
