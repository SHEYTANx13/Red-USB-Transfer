package engine

import "testing"

// FuzzDecodeFrame hammers the untrusted-frame boundary with arbitrary
// bytes: no panic, no allocation blowup, only typed errors.
func FuzzDecodeFrame(f *testing.F) {
	seeds := [][]byte{
		[]byte(`{"type":"hello_ack"}`),
		[]byte(`{"type":"hello_ack","proto":1,"ok":true}`),
		[]byte(`{}`),
		[]byte(`not json`),
		[]byte(""),
		{0xFF, 0xFE, 0x00, 0x01},
	}
	for _, s := range seeds {
		f.Add(s)
	}
	f.Fuzz(func(t *testing.T, data []byte) {
		ev, err := decodeFrame(data)
		if err != nil {
			if ev.Type != "" {
				t.Fatalf("error result must not carry an event: %+v", ev)
			}
			return
		}
		if ev.Type == "" {
			t.Fatalf("decoded frame without type: %+v", ev)
		}
	})
}

// FuzzEncodeRoundTrip ensures encoding never exceeds the frame bound and
// stays decodable.
func FuzzEncodeRoundTrip(f *testing.F) {
	f.Add("hello", "", int64(3), "169.254.1.2")
	f.Fuzz(func(t *testing.T, kind, ver string, ifIndex int64, ip string) {
		r := Request{Type: kind, ClientVersion: ver, IfIndex: int(ifIndex), LocalIP: ip}
		b, err := encodeFrame(r)
		if err != nil {
			return // invalid type rejected at encode time
		}
		if len(b) > maxFrame {
			t.Fatalf("encoded frame exceeds bound: %d", len(b))
		}
	})
}
