// RUSBT — Red USB Transfer.
// Desktop application entry point (Go + Wails v3). The transfer data plane
// lives in the Rust engine (rusbt-engine); this process orchestrates
// detection, pairing, settings, the queue UI, and the engine lifecycle.
package main

import (
	"embed"
	"encoding/json"
	"flag"
	"fmt"
	"log/slog"
	"os"

	"github.com/wailsapp/wails/v3/pkg/application"

	"rusbt/app"
	"rusbt/internal/config"
	"rusbt/internal/engine"
	"rusbt/internal/identity"
	"rusbt/internal/logging"
	"rusbt/internal/platform/loader"
)

//go:embed all:frontend/dist
var assets embed.FS

func main() {
	var (
		showVersion bool
		diagnostics bool
		portable    bool
		verbose     bool
	)
	flag.BoolVar(&showVersion, "version", false, "print version and exit")
	flag.BoolVar(&diagnostics, "diagnostics", false, "enumerate network adapters, classify USB link candidates and exit")
	flag.BoolVar(&portable, "portable", false, "store settings and logs beside the executable instead of per-user AppData")
	flag.BoolVar(&verbose, "verbose", false, "debug logging")
	flag.Parse()

	if showVersion {
		fmt.Printf("RUSBT %s (control protocol %d)\n", app.Version, engine.ProtocolVersion)
		return
	}

	dataDir := config.DataDir(portable)
	level := slog.LevelInfo
	if verbose {
		level = slog.LevelDebug
	}
	logging.Setup(dataDir, level)

	cfg := config.Load(dataDir)
	if cfg.DeviceName == "" {
		host, _ := os.Hostname()
		cfg.DeviceName = host
		_ = config.Save(dataDir, cfg)
	}

	// --diagnostics is the hardware feasibility tool (brief Phase 0):
	// headless adapter enumeration + classification, no UI, no claims.
	if diagnostics {
		runDiagnostics(cfg)
		return
	}

	if err := run(cfg, dataDir, portable); err != nil {
		slog.Error("startup failed", "err", err)
		fmt.Fprintln(os.Stderr, "RUSBT failed to start:", err)
		os.Exit(1)
	}
}

// runDiagnostics prints the adapter classification report as JSON.
func runDiagnostics(cfg config.Settings) {
	rep, err := loader.ScanOnce(cfg.BridgeProfiles)
	if err != nil {
		fmt.Fprintln(os.Stderr, "diagnostics failed:", err)
		os.Exit(2)
	}
	out, err := json.MarshalIndent(rep, "", "  ")
	if err != nil {
		os.Exit(2)
	}
	fmt.Println(string(out))
	extra := loader.ExtraDiagnostics()
	if len(extra) > 0 {
		b, _ := json.MarshalIndent(extra, "", "  ")
		fmt.Println(string(b))
	}
}

func run(cfg config.Settings, dataDir string, portable bool) error {
	key, err := identity.LoadOrCreate(identity.StoreLayout{Dir: dataDir + string(os.PathSeparator) + "identity"}, cfg.DeviceName)
	if err != nil {
		return fmt.Errorf("device identity: %w", err)
	}
	peers, err := identity.OpenPeerStore(dataDir + string(os.PathSeparator) + "peers")
	if err != nil {
		return fmt.Errorf("peer store: %w", err)
	}

	provider := loader.NewProvider(cfg.BridgeProfiles)
	svc := app.NewAppService(cfg, dataDir, portable, key, peers, provider, nil)

	a := application.New(application.Options{
		Name:        "Red USB Transfer",
		Description: "PC-to-PC file transfer over a supported USB4/Thunderbolt direct link",
		LogLevel:    slog.LevelInfo,
		Services: []application.Service{
			application.NewService(svc),
		},
		Assets: application.AssetOptions{
			Handler: application.BundledAssetFileServer(assets),
		},
	})

	a.Window.NewWithOptions(application.WebviewWindowOptions{
		Title:     "Red USB Transfer (RUSBT)",
		Width:     1240,
		Height:    800,
		MinWidth:  980,
		MinHeight: 640,
	})

	if err := a.Run(); err != nil {
		return err
	}
	return nil
}
