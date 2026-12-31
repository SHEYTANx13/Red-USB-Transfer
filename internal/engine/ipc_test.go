package engine

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestDecodeFrameBounds(t *testing.T) {
	if _, err := decodeFrame([]byte{}); err == nil {
		t.Fatal("empty frame must fail")
	}
	if _, err := decodeFrame([]byte(`{"type":"hello_ack"}`)); err != nil {
		t.Fatalf("valid frame rejected: %v", err)
	}
	big := `{"type":"x","path":"` + strings.Repeat("a", maxFrame+1) + `"}`
	if _, err := decodeFrame([]byte(big)); err == nil {
		t.Fatal("oversized frame must fail")
	}
	if _, err := decodeFrame([]byte(`{"no_type":1}`)); err == nil {
		t.Fatal("frame without type must fail")
	}
	var junk = []byte("not json at all\n")
	if _, err := decodeFrame(junk); err == nil {
		t.Fatal("junk must fail")
	}
}

func TestEncodeFrame(t *testing.T) {
	b, err := encodeFrame(Request{Type: "shutdown"})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(b), `"type":"shutdown"`) {
		t.Fatalf("unexpected encoding: %s", b)
	}
	if _, err := encodeFrame(Request{}); err == nil {
		t.Fatal("request without type must fail")
	}
}

func TestFrameRoundTrip(t *testing.T) {
	r := Request{Type: "select_interface", IfIndex: 7, LocalIP: "169.254.1.2"}
	b, _ := encodeFrame(r)
	var back map[string]any
	if err := json.Unmarshal(b, &back); err != nil {
		t.Fatal(err)
	}
	if back["type"] != "select_interface" || back["if_index"].(float64) != 7 {
		t.Fatalf("roundtrip mismatch: %v", back)
	}
}
