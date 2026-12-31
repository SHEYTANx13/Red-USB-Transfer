package state

import "testing"

func TestQueueProgressAndStates(t *testing.T) {
	q := NewQueue()
	q.ApplyJobAdded(Job{ID: "j1", Direction: "send", State: JobQueued, BytesTotal: 1000, FileCount: 2})
	q.ApplyProgress("j1", 400, 400, "a.bin")
	snap := q.Snapshot()
	if len(snap) != 1 || snap[0].State != JobRunning || snap[0].BytesDone != 400 {
		t.Fatalf("unexpected snapshot: %+v", snap)
	}
	// Regressed bytes must be ignored.
	q.ApplyProgress("j1", 100, 50, "")
	snap = q.Snapshot()
	if snap[0].BytesDone != 400 || snap[0].BytesVerified != 400 {
		t.Fatalf("bytes regressed: %+v", snap[0])
	}
	q.ApplyState("j1", JobCompleted, "")
	snap = q.Snapshot()
	j := snap[0]
	if j.State != JobCompleted || j.BytesDone != 1000 || j.FilesDone != 2 {
		t.Fatalf("completed job wrong: %+v", j)
	}
	if q.ActiveCount() != 0 {
		t.Fatalf("no active jobs expected")
	}
}

func TestQueueConflictAndPause(t *testing.T) {
	q := NewQueue()
	q.ApplyJobAdded(Job{ID: "j2", Direction: "receive", State: JobQueued, BytesTotal: 10})
	q.ApplyState("j2", JobConflict, "destination exists")
	if s := q.Snapshot(); s[0].State != JobConflict || s[0].Error == "" {
		t.Fatalf("conflict state wrong: %+v", s[0])
	}
	q.ApplyState("j2", JobPaused, "")
	if q.Snapshot()[0].State != JobPaused {
		t.Fatal("want paused")
	}
	q.ApplyProgress("j2", 5, 5, "f")
	if q.Snapshot()[0].State != JobRunning {
		t.Fatal("resume via progress expected running")
	}
}

func TestQueueUnknownJobIgnored(t *testing.T) {
	q := NewQueue()
	q.ApplyProgress("nope", 1, 1, "x")
	q.ApplyState("nope", JobFailed, "boom")
	if len(q.Snapshot()) != 0 {
		t.Fatal("unknown job must be ignored")
	}
}
