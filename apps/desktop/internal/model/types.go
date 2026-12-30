package model

type GateChoice struct {
	ID    string `json:"id"`
	Label string `json:"label"`
}

type Gate struct {
	ID           string       `json:"id"`
	TaskID       *string      `json:"taskId"`
	Kind         string       `json:"kind"`
	Status       string       `json:"status"`
	Title        string       `json:"title"`
	Summary      string       `json:"summary"`
	RiskClass    string       `json:"riskClass"`
	ActionDigest string       `json:"actionDigest"`
	Choices      []GateChoice `json:"choices"`
	Recommended  *string      `json:"recommended"`
	Revision     int64        `json:"revision"`
	Choice       *string      `json:"choice"`
	CreatedAt    int64        `json:"createdAt"`
}

type AttentionItem struct {
	ID           string       `json:"id"`
	Kind         string       `json:"kind"`
	Severity     string       `json:"severity"`
	Title        string       `json:"title"`
	Summary      string       `json:"summary"`
	GateID       string       `json:"gateId"`
	TaskID       string       `json:"taskId"`
	ActionDigest string       `json:"actionDigest"`
	Revision     int64        `json:"revision"`
	Choices      []GateChoice `json:"choices"`
	RiskClass    string       `json:"riskClass"`
}

type OverviewStats struct {
	ActiveTasks    int `json:"activeTasks"`
	OpenGates      int `json:"openGates"`
	DoneTasks      int `json:"doneTasks"`
	FailedTasks    int `json:"failedTasks"`
	AttentionCount int `json:"attentionCount"`
}

type TaskSummary struct {
	ID              string  `json:"id"`
	TaskID          string  `json:"taskId"`
	Title           string  `json:"title"`
	Objective       string  `json:"objective"`
	Status          string  `json:"status"`
	Mode            string  `json:"mode"`
	DriverKind      string  `json:"driverKind"`
	AutonomyProfile string  `json:"autonomyProfile"`
	SpentUSD        float64 `json:"spentUsd"`
	Attempt         int64   `json:"attempt"`
	MaxAttempts     int64   `json:"maxAttempts"`
	UpdatedAt       int64   `json:"updatedAt"`
	CWD             string  `json:"cwd"`
	EffectiveCWD    string  `json:"effectiveCwd"`
	PoolSlotID      *string `json:"poolSlotId"`
	ThreadID        *string `json:"threadId"`
	PhaseText       string  `json:"phaseText"`
}

type Overview struct {
	Attention struct {
		Total int             `json:"total"`
		Items []AttentionItem `json:"items"`
	} `json:"attention"`
	Missions  []TaskSummary `json:"missions"`
	OpenGates []Gate        `json:"openGates"`
	Stats     OverviewStats `json:"stats"`
}

type TaskRecord struct {
	ID              string   `json:"id"`
	Title           string   `json:"title"`
	Objective       string   `json:"objective"`
	Status          string   `json:"status"`
	Mode            string   `json:"mode"`
	DriverKind      string   `json:"driverKind"`
	CWD             string   `json:"cwd"`
	EffectiveCWD    string   `json:"effectiveCwd"`
	IsolationMode   string   `json:"isolationMode"`
	AutonomyProfile string   `json:"autonomyProfile"`
	VerifyCommands  []string `json:"verifyCommands"`
	ProtectedPaths  []string `json:"protectedPaths"`
	BudgetUSD       *float64 `json:"budgetUsd"`
	SpentUSD        float64  `json:"spentUsd"`
	Attempt         int64    `json:"attempt"`
	MaxAttempts     int64    `json:"maxAttempts"`
	ThreadID        *string  `json:"threadId"`
	PoolSlotID      *string  `json:"poolSlotId"`
	CreatedAt       int64    `json:"createdAt"`
	UpdatedAt       int64    `json:"updatedAt"`
}

type Hypothesis struct {
	ID        string `json:"id"`
	Statement string `json:"statement"`
	Status    string `json:"status"`
	Evidence  string `json:"evidence"`
}

type Decision struct {
	ID        string `json:"id"`
	Title     string `json:"title"`
	Rationale string `json:"rationale"`
}

type WorkUnit struct {
	ID     string `json:"id"`
	Title  string `json:"title"`
	Status string `json:"status"`
}

type PlanStep struct {
	ID     string `json:"id"`
	Title  string `json:"title"`
	Status string `json:"status"`
}

type VerificationInner struct {
	Status              string   `json:"status"`
	TreeHash            string   `json:"treeHash"`
	Summary             string   `json:"summary"`
	ProtectedViolations []string `json:"protectedViolations"`
}

type Verification struct {
	ID           string            `json:"id"`
	Attempt      int64             `json:"attempt"`
	Status       string            `json:"status"`
	Commands     []string          `json:"commands"`
	TreeHash     string            `json:"treeHash"`
	LogDigest    map[string]any    `json:"logDigest"`
	LogArtifact  *string           `json:"logArtifactId"`
	Verification VerificationInner `json:"verification"`
	CreatedAt    int64             `json:"createdAt"`
}

type SteerQueue struct {
	QueuedCount  int64 `json:"queuedCount"`
	TurnInFlight bool  `json:"turnInFlight"`
}

type Budget struct {
	BudgetUSD   *float64 `json:"budgetUsd"`
	SpentUSD    float64  `json:"spentUsd"`
	Attempt     int64    `json:"attempt"`
	MaxAttempts int64    `json:"maxAttempts"`
}

type Mission struct {
	Task          TaskRecord     `json:"task"`
	Mode          string         `json:"mode"`
	PhaseText     string         `json:"phaseText"`
	OpenGates     []Gate         `json:"openGates"`
	Hypotheses    []Hypothesis   `json:"hypotheses"`
	Decisions     []Decision     `json:"decisions"`
	WorkUnits     []WorkUnit     `json:"workUnits"`
	Verifications []Verification `json:"verifications"`
	Plan          []PlanStep     `json:"plan"`
	ActiveRunID   *string        `json:"activeRunId"`
	Budget        Budget         `json:"budget"`
	SteerQueue    SteerQueue     `json:"steerQueue"`
	WorkflowNodes []WorkflowNode `json:"workflowNodes"`
	MobileRuns    []MobileRun    `json:"mobileRuns"`
}

type PoolSlot struct {
	ID          string  `json:"id"`
	RootPath    string  `json:"rootPath"`
	Label       string  `json:"label"`
	State       string  `json:"state"`
	HolderTask  *string `json:"holderTaskId"`
	ProjectMode string  `json:"projectMode"`
}

type DeviceLease struct {
	DeviceID string  `json:"deviceId"`
	Platform string  `json:"platform"`
	Name     string  `json:"name"`
	State    string  `json:"state"`
	Holder   *string `json:"holderTaskId"`
}

type Resources struct {
	PoolSlots []PoolSlot    `json:"poolSlots"`
	Devices   []DeviceLease `json:"devices"`
}

type DiffFile struct {
	Path       string `json:"path"`
	OldPath    string `json:"oldPath"`
	Status     string `json:"status"`
	OldContent string `json:"oldContent"`
	NewContent string `json:"newContent"`
	Additions  int64  `json:"additions"`
	Deletions  int64  `json:"deletions"`
}

type LaunchResult struct {
	TaskID         string   `json:"taskId"`
	Mode           string   `json:"mode"`
	Status         string   `json:"status"`
	Reused         bool     `json:"reused"`
	Started        bool     `json:"started"`
	ThreadID       *string  `json:"threadId"`
	VerifyCommands []string `json:"verifyCommands"`
}

type WorkflowNode struct {
	NodeID      string  `json:"nodeId"`
	ID          string  `json:"id"`
	Title       string  `json:"title"`
	Kind        string  `json:"kind"`
	KindLabel   string  `json:"kindLabel"`
	Status      string  `json:"status"`
	ChildTaskID *string `json:"childTaskId"`
	Attempt     int64   `json:"attempt"`
	Summary     string  `json:"summary"`
	UpdatedAt   int64   `json:"updatedAt"`
}

type MobileStepResult struct {
	Index          int    `json:"index"`
	Action         string `json:"action"`
	Label          string `json:"label"`
	Status         string `json:"status"`
	Detail         string `json:"detail"`
	ScreenshotPath string `json:"screenshotPath,omitempty"`
	DurationMS     int64  `json:"durationMs"`
}

type MobileRun struct {
	ID          string             `json:"id"`
	TaskID      string             `json:"taskId"`
	Platform    string             `json:"platform"`
	DeviceID    string             `json:"deviceId"`
	Status      string             `json:"status"`
	Passed      bool               `json:"passed"`
	Summary     string             `json:"summary"`
	Steps       []MobileStepResult `json:"steps"`
	Screenshots []string           `json:"screenshots"`
	DurationMS  int64              `json:"durationMs"`
	CreatedAt   int64              `json:"createdAt"`
}

type MobileDevice struct {
	ID           string  `json:"id"`
	Udid         string  `json:"udid"`
	Serial       string  `json:"serial"`
	AvdName      string  `json:"avdName"`
	Name         string  `json:"name"`
	Platform     string  `json:"platform"`
	Runtime      string  `json:"runtime"`
	State        string  `json:"state"`
	LeaseKey     string  `json:"leaseKey"`
	LeaseState   string  `json:"leaseState"`
	HolderTaskID *string `json:"holderTaskId"`
}

type RepoEntry struct {
	Name  string `json:"name"`
	Path  string `json:"path"`
	IsDir bool   `json:"isDir"`
	Size  int64  `json:"size"`
}

type RepoTree struct {
	CWD     string      `json:"cwd"`
	Subdir  string      `json:"subdir"`
	Parent  *string     `json:"parent"`
	Entries []RepoEntry `json:"entries"`
}

type RepoFile struct {
	Path       string `json:"path"`
	Content    string `json:"content"`
	Truncated  bool   `json:"truncated"`
	TotalBytes int64  `json:"totalBytes"`
	Lines      int    `json:"lines"`
}

type MRItem struct {
	IID          int64  `json:"iid"`
	Title        string `json:"title"`
	State        string `json:"state"`
	SourceBranch string `json:"sourceBranch"`
	TargetBranch string `json:"targetBranch"`
	WebURL       string `json:"webUrl"`
	Author       string `json:"author"`
	Draft        bool   `json:"draft"`
	Description  string `json:"description"`
}

type GitLabProject struct {
	ID                int64  `json:"id"`
	Name              string `json:"name"`
	PathWithNamespace string `json:"pathWithNamespace"`
	WebURL            string `json:"webUrl"`
}

type GitLabConfig struct {
	BaseURL     string `json:"baseUrl"`
	HasToken    bool   `json:"hasToken"`
	TokenSource string `json:"tokenSource"`
}

type TimelineItem struct {
	Kind  string `json:"kind"`
	Title string `json:"title"`
	Text  string `json:"text"`
	Tone  string `json:"tone"`
	Icon  string `json:"icon"`
	Ts    int64  `json:"ts"`
	Seq   int64  `json:"seq"`
	State string `json:"state"`
}
