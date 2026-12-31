package state

import "sync"

// JobState is the user-visible state of one transfer job.
type JobState string

const (
	JobQueued    JobState = "queued"
	JobRunning   JobState = "running"
	JobPaused    JobState = "paused"
	JobVerifying JobState = "verifying"
	JobCompleted JobState = "completed"
	JobFailed    JobState = "failed"
	JobCanceled  JobState = "canceled"
	JobConflict  JobState = "conflict"
)

// Job is the UI-facing view of one transfer job. Values only ever come from
// engine events; the UI never invents progress.
type Job struct {
	ID            string   `json:"id"`
	Direction     string   `json:"direction"` // "send" | "receive"
	PeerName      string   `json:"peerName"`
	State         JobState `json:"state"`
	BytesTotal    uint64   `json:"bytesTotal"`
	BytesDone     uint64   `json:"bytesDone"`
	BytesVerified uint64   `json:"bytesVerified"`
	FileCount     int      `json:"fileCount"`
	FilesDone     int      `json:"filesDone"`
	CurrentFile   string   `json:"currentFile,omitempty"`
	Error         string   `json:"error,omitempty"`
}

// Queue aggregates jobs and derives simple summaries. It is safe for use from
// the UI goroutine and engine event reader goroutine.
type Queue struct {
	mu   sync.Mutex
	jobs map[string]*Job
	// ordered job ids for stable UI rendering
	order []string
}

func NewQueue() *Queue { return &Queue{jobs: map[string]*Job{}} }

func (q *Queue) snapshotLocked() []Job {
	out := make([]Job, 0, len(q.order))
	for _, id := range q.order {
		if j, ok := q.jobs[id]; ok {
			out = append(out, *j)
		}
	}
	return out
}

// Snapshot returns a copy of all jobs in insertion order.
func (q *Queue) Snapshot() []Job {
	q.mu.Lock()
	defer q.mu.Unlock()
	return q.snapshotLocked()
}

// ApplyJobAdded inserts or resets a job.
func (q *Queue) ApplyJobAdded(j Job) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if _, exists := q.jobs[j.ID]; !exists {
		q.order = append(q.order, j.ID)
	}
	jj := j
	q.jobs[j.ID] = &jj
}

// ApplyProgress updates counters; bytes only ever move forward.
func (q *Queue) ApplyProgress(id string, bytesDone, bytesVerified uint64, currentFile string) {
	q.mu.Lock()
	defer q.mu.Unlock()
	j, ok := q.jobs[id]
	if !ok {
		return
	}
	if bytesDone > j.BytesDone {
		j.BytesDone = bytesDone
	}
	if bytesVerified > j.BytesVerified {
		j.BytesVerified = bytesVerified
	}
	if currentFile != "" {
		j.CurrentFile = currentFile
	}
	if j.State == JobQueued || j.State == JobPaused {
		j.State = JobRunning
	}
}

// ApplyState transitions a job into a terminal or user-controlled state.
func (q *Queue) ApplyState(id string, st JobState, errMsg string) {
	q.mu.Lock()
	defer q.mu.Unlock()
	j, ok := q.jobs[id]
	if !ok {
		return
	}
	j.State = st
	if errMsg != "" {
		j.Error = errMsg
	}
	if st == JobCompleted {
		j.BytesDone = j.BytesTotal
		j.BytesVerified = j.BytesTotal
		j.FilesDone = j.FileCount
	}
}

// ActiveCount returns the number of jobs currently running.
func (q *Queue) ActiveCount() int {
	q.mu.Lock()
	defer q.mu.Unlock()
	n := 0
	for _, j := range q.jobs {
		if j.State == JobRunning || j.State == JobVerifying {
			n++
		}
	}
	return n
}
