//go:build !windows

package engine

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"net"
	"sync"
)

// SocketConn implements Conn over a stream socket (unix socket on
// non-Windows platforms; used for development and hosted tests).
type SocketConn struct {
	c  net.Conn
	r  *bufio.Reader
	wr sync.Mutex
	rd sync.Mutex
}

// DialUnix connects to the engine control unix socket.
func DialUnix(path string) (*SocketConn, error) {
	c, err := net.Dial("unix", path)
	if err != nil {
		return nil, err
	}
	return NewSocketConn(c), nil
}

// NewSocketConn wraps an already-connected stream socket.
func NewSocketConn(c net.Conn) *SocketConn {
	return &SocketConn{c: c, r: bufio.NewReaderSize(c, 64<<10)}
}

func (s *SocketConn) Send(r Request) error {
	b, err := encodeFrame(r)
	if err != nil {
		return err
	}
	s.wr.Lock()
	defer s.wr.Unlock()
	_, err = s.c.Write(append(b, '\n'))
	return err
}

func (s *SocketConn) Recv() (Event, error) {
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

func (s *SocketConn) Close() error { return s.c.Close() }
