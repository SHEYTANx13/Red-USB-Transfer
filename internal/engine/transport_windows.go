//go:build windows

package engine

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"sync"

	"golang.org/x/sys/windows"
)

// PipeConn implements Conn over a local named pipe. The engine creates the
// pipe server instance with FILE_FLAG_FIRST_PIPE_INSTANCE so a hijacked pipe
// name cannot already exist; this client connects read/write. The pipe is
// additionally created by the engine with a DACL scoped to the current user.
type PipeConn struct {
	h  windows.Handle
	r  *bufio.Reader
	wr sync.Mutex
	rd sync.Mutex
}

// DialPipe connects to the named pipe (path like \\.\pipe\rusbt-<id>-ctl).
func DialPipe(path string) (*PipeConn, error) {
	p, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	const (
		genericRead  = 0x80000000
		genericWrite = 0x40000000
		openExisting = 3
	)
	h, err := windows.CreateFile(p, genericRead|genericWrite, 0, nil, openExisting, 0, 0)
	if err != nil {
		return nil, fmt.Errorf("ipc: connect pipe: %w", err)
	}
	return &PipeConn{h: h, r: bufio.NewReaderSize(&pipeReader{h: h}, 64<<10)}, nil
}

type pipeReader struct{ h windows.Handle }

func (pr *pipeReader) Read(p []byte) (int, error) {
	var n uint32
	err := windows.ReadFile(pr.h, p, &n, nil)
	if err != nil {
		return int(n), err
	}
	if n == 0 {
		return 0, errors.New("ipc: pipe EOF")
	}
	return int(n), nil
}

func (s *PipeConn) Send(r Request) error {
	b, err := encodeFrame(r)
	if err != nil {
		return err
	}
	s.wr.Lock()
	defer s.wr.Unlock()
	var n uint32
	if err := windows.WriteFile(s.h, append(b, '\n'), &n, nil); err != nil {
		return err
	}
	return nil
}

func (s *PipeConn) Recv() (Event, error) {
	s.rd.Lock()
	defer s.rd.Unlock()
	var buf bytes.Buffer
	for {
		chunk, err := s.r.ReadSlice('\n')
		if errors.Is(err, bufio.ErrBufferFull) {
			buf.Write(chunk)
			if buf.Len() > maxFrame {
				return Event{}, fmt.Errorf("ipc: frame exceeds %d bytes", maxFrame)
			}
			continue
		}
		if err != nil {
			return Event{}, err
		}
		buf.Write(chunk)
		return decodeFrame(bytes.TrimSuffix(buf.Bytes(), []byte("\n")))
	}
}

func (s *PipeConn) Close() error {
	if s.h != 0 {
		_ = windows.CloseHandle(s.h)
		s.h = 0
	}
	return nil
}

// EnginePipeName builds the per-user control pipe name from a stable user
// key (e.g. DOMAIN\User). The key is hashed so the pipe name leaks nothing
// about the account, and per-user names cannot collide on one machine.
func EnginePipeName(userKey string) string {
	sum := sha256.Sum256([]byte("rusbt-pipe\x00" + userKey))
	return fmt.Sprintf(`\\.\pipe\rusbt-%s-ctl`, hex.EncodeToString(sum[:6]))
}
