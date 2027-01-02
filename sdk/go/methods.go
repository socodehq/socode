package socode

import (
	"context"
	"encoding/json"
	"strings"
)

// Typed wrappers for the host methods a native plugin may call
// (docs/native/plugins/host-api.md section 3). fs.*, net.fetch and process.run are
// served to script plugins only and refused for native ones (a native
// plugin uses os, net/http and os/exec directly), so they have no wrapper
// here; Host.Call reaches any method by name.

func invoke[R any](ctx context.Context, h *Host, method string, params any) (R, error) {
	var result R
	err := h.Call(ctx, method, params, &result)
	return result, err
}

// --- storage ---

// Storage scopes.
const (
	ScopeGlobal  = "global"
	ScopeProject = "project"
)

// StorageAPI is the plugin's own key-value store (storage.*, capability
// storage:own). Values are JSON, at most 256 KiB each.
type StorageAPI struct {
	h     *Host
	scope string
}

// Scope returns the store for scope: ScopeGlobal (the default) or
// ScopeProject (the focused project's).
func (s StorageAPI) Scope(scope string) StorageAPI {
	return StorageAPI{h: s.h, scope: scope}
}

type storageKey struct {
	Key   string `json:"key"`
	Scope string `json:"scope,omitempty"`
}

// Get decodes the value stored under key into value (a pointer) and
// reports whether there was one; value is left alone when there was not.
func (s StorageAPI) Get(ctx context.Context, key string, value any) (bool, error) {
	res, err := invoke[struct {
		Value json.RawMessage `json:"value"`
	}](ctx, s.h, "storage.get", storageKey{key, s.scope})
	if err != nil || isNull(res.Value) {
		return false, err
	}
	if value != nil {
		if err := json.Unmarshal(res.Value, value); err != nil {
			return true, err
		}
	}
	return true, nil
}

// Set stores value (encoded as JSON) under key.
func (s StorageAPI) Set(ctx context.Context, key string, value any) error {
	return s.h.Call(ctx, "storage.set", struct {
		Key   string `json:"key"`
		Value any    `json:"value"`
		Scope string `json:"scope,omitempty"`
	}{key, value, s.scope}, nil)
}

// Delete removes key; a missing key is not an error.
func (s StorageAPI) Delete(ctx context.Context, key string) error {
	return s.h.Call(ctx, "storage.delete", storageKey{key, s.scope}, nil)
}

// Keys lists the stored keys starting with prefix ("" for all).
func (s StorageAPI) Keys(ctx context.Context, prefix string) ([]string, error) {
	res, err := invoke[struct {
		Keys []string `json:"keys"`
	}](ctx, s.h, "storage.keys", struct {
		Prefix string `json:"prefix,omitempty"`
		Scope  string `json:"scope,omitempty"`
	}{prefix, s.scope})
	if err != nil {
		return nil, err
	}
	// Filtered here too, for hosts that list every key.
	keys := res.Keys[:0]
	for _, k := range res.Keys {
		if strings.HasPrefix(k, prefix) {
			keys = append(keys, k)
		}
	}
	return keys, nil
}

// --- secrets ---

// SecretsAPI is the plugin's own keychain items (secrets.*, capability
// secrets:own). Names are 1-128 letters, digits, ".", "_" or "-"; values
// at most 16 KiB.
type SecretsAPI struct{ h *Host }

// Get returns the secret and whether it exists.
func (s SecretsAPI) Get(ctx context.Context, name string) (string, bool, error) {
	res, err := invoke[struct {
		Value *string `json:"value"`
	}](ctx, s.h, "secrets.get", struct {
		Name string `json:"name"`
	}{name})
	if err != nil || res.Value == nil {
		return "", false, err
	}
	return *res.Value, true, nil
}

// Set stores a secret.
func (s SecretsAPI) Set(ctx context.Context, name, value string) error {
	return s.h.Call(ctx, "secrets.set", struct {
		Name  string `json:"name"`
		Value string `json:"value"`
	}{name, value}, nil)
}

// Delete removes a secret; a missing one is not an error.
func (s SecretsAPI) Delete(ctx context.Context, name string) error {
	return s.h.Call(ctx, "secrets.delete", struct {
		Name string `json:"name"`
	}{name}, nil)
}

// --- settings ---

// SettingsAPI reads the plugin's declared settings (settings.get,
// capability settings:own). The values at start are also in
// Host.Init().Settings; OnData announces changes.
type SettingsAPI struct{ h *Host }

// Get decodes the setting key into value (a pointer) and reports whether it
// has a value (for the focused project: its own value, else the global one).
func (s SettingsAPI) Get(ctx context.Context, key string, value any) (bool, error) {
	values, err := s.get(ctx, []string{key}, "")
	if err != nil {
		return false, err
	}
	raw, ok := values[key]
	if !ok || isNull(raw) {
		return false, nil
	}
	if value != nil {
		if err := json.Unmarshal(raw, value); err != nil {
			return true, err
		}
	}
	return true, nil
}

// Values returns every setting's current value (secret settings are left
// out; read them with Secrets.Get("settings.<key>")).
func (s SettingsAPI) Values(ctx context.Context) (map[string]json.RawMessage, error) {
	return s.get(ctx, nil, "")
}

// ProjectValues returns the values for project: its own over the global
// ones.
func (s SettingsAPI) ProjectValues(ctx context.Context, project string) (map[string]json.RawMessage, error) {
	return s.get(ctx, nil, project)
}

func (s SettingsAPI) get(ctx context.Context, keys []string, project string) (map[string]json.RawMessage, error) {
	res, err := invoke[struct {
		Values map[string]json.RawMessage `json:"values"`
	}](ctx, s.h, "settings.get", struct {
		Keys    []string `json:"keys,omitempty"`
		Project string   `json:"project,omitempty"`
	}{keys, project})
	return res.Values, err
}

// --- notifications, clipboard ---

// NotificationsAPI shows notices (notifications.show, capability
// notifications:show).
type NotificationsAPI struct{ h *Host }

// Notification is a notice: Title at most 120 characters, Body 1000.
type Notification struct {
	Title string `json:"title"`
	Body  string `json:"body,omitempty"`
	Tone  string `json:"tone,omitempty"`
	// Desktop also shows a desktop notification while the app is in the
	// background.
	Desktop bool   `json:"desktop,omitempty"`
	Action  string `json:"action,omitempty"`
}

// NotificationResult tells whether the user clicked the notice's action.
type NotificationResult struct {
	Clicked bool `json:"clicked,omitempty"`
}

// Show shows a notice.
func (n NotificationsAPI) Show(ctx context.Context, notification Notification) (NotificationResult, error) {
	return invoke[NotificationResult](ctx, n.h, "notifications.show", notification)
}

// ClipboardAPI writes the clipboard (clipboard.write, capability
// clipboard:write; needs a user gesture).
type ClipboardAPI struct{ h *Host }

// Write puts text (at most 1 MiB) on the clipboard.
func (c ClipboardAPI) Write(ctx context.Context, text string) error {
	return c.h.Call(ctx, "clipboard.write", struct {
		Text string `json:"text"`
	}{text}, nil)
}

// --- workspace, project ---

// WorkspaceAPI is where the user is and what is open (workspace.*).
type WorkspaceAPI struct{ h *Host }

// WorkspaceContext is the user's current place. Fields the host does not
// know are empty.
type WorkspaceContext struct {
	Project   string          `json:"project,omitempty"`
	Checkout  string          `json:"checkout,omitempty"`
	File      string          `json:"file,omitempty"`
	Mode      string          `json:"mode,omitempty"`
	Selection json.RawMessage `json:"selection,omitempty"`
}

// ReadContext returns the active project and focus (workspace.readContext,
// capability workspace:read).
func (w WorkspaceAPI) ReadContext(ctx context.Context) (WorkspaceContext, error) {
	return invoke[WorkspaceContext](ctx, w.h, "workspace.readContext", struct{}{})
}

// OpenFile is the request of WorkspaceAPI.OpenFile. Line and Column count
// from 1; zero leaves them out.
type OpenFile struct {
	Path    string `json:"path"`
	Line    int    `json:"line,omitempty"`
	Column  int    `json:"column,omitempty"`
	Preview bool   `json:"preview,omitempty"`
}

// OpenFile opens a file in the editor (workspace.openFile, capability
// workspace:write).
func (w WorkspaceAPI) OpenFile(ctx context.Context, file OpenFile) error {
	return w.h.Call(ctx, "workspace.openFile", file, nil)
}

// Reveal shows path in the file tree (workspace.reveal, capability
// workspace:write).
func (w WorkspaceAPI) Reveal(ctx context.Context, path string) error {
	return w.h.Call(ctx, "workspace.reveal", struct {
		Path string `json:"path"`
	}{path}, nil)
}

// OpenURL opens url in a project browser tab and returns the tab's id
// (workspace.openUrl, capability browser:open).
func (w WorkspaceAPI) OpenURL(ctx context.Context, url string, background bool) (string, error) {
	res, err := invoke[struct {
		Tab string `json:"tab"`
	}](ctx, w.h, "workspace.openUrl", struct {
		URL        string `json:"url"`
		Background bool   `json:"background,omitempty"`
	}{url, background})
	return res.Tab, err
}

// Worktree is one checkout of a project: its own folder (Main) or a Git
// worktree.
type Worktree struct {
	Path   string `json:"path"`
	Branch string `json:"branch,omitempty"`
	Main   bool   `json:"main"`
}

// WorktreeTarget names a worktree of Project ("" for the focused project)
// by its Path or its Branch.
type WorktreeTarget struct {
	Project string `json:"project,omitempty"`
	Path    string `json:"path,omitempty"`
	Branch  string `json:"branch,omitempty"`
}

// CreateWorktree is the request of WorkspaceAPI.CreateWorktree. Base is
// the branch or commit it starts from ("" for the project's current
// branch).
type CreateWorktree struct {
	Project string `json:"project,omitempty"`
	Branch  string `json:"branch"`
	Base    string `json:"base,omitempty"`
}

// MergedWorktree is what WorkspaceAPI.MergeWorktree did. A merge that could
// not go through (a conflict, uncommitted changes) changes nothing and says
// why in Message, with Merged false.
type MergedWorktree struct {
	Merged  bool   `json:"merged"`
	Message string `json:"message"`
	Deleted bool   `json:"deleted"`
}

// Worktrees lists the checkouts of project ("" for the focused one), the
// project's own folder among them (capability workspace:read).
func (w WorkspaceAPI) Worktrees(ctx context.Context, project string) ([]Worktree, error) {
	res, err := invoke[struct {
		Worktrees []Worktree `json:"worktrees"`
	}](ctx, w.h, "workspace.worktrees", struct {
		Project string `json:"project,omitempty"`
	}{project})
	return res.Worktrees, err
}

// CreateWorktree makes a new branch in a new worktree (capability
// workspace:worktrees).
func (w WorkspaceAPI) CreateWorktree(ctx context.Context, create CreateWorktree) (Worktree, error) {
	return invoke[Worktree](ctx, w.h, "workspace.createWorktree", create)
}

// MergeWorktree merges a worktree's branch into the branch it came from
// and, with del, then deletes the worktree; its conversations move to the
// project (capability workspace:worktrees).
func (w WorkspaceAPI) MergeWorktree(ctx context.Context, target WorktreeTarget, del bool) (MergedWorktree, error) {
	return invoke[MergedWorktree](ctx, w.h, "workspace.mergeWorktree", struct {
		WorktreeTarget
		Delete bool `json:"delete,omitempty"`
	}{target, del})
}

// RemoveWorktree deletes a worktree. With force it deletes one with
// uncommitted changes too, after the user agrees; their no fails the call
// with CodeNotPermitted (capability workspace:worktrees).
func (w WorkspaceAPI) RemoveWorktree(ctx context.Context, target WorktreeTarget, force bool) error {
	return w.h.Call(ctx, "workspace.removeWorktree", struct {
		WorktreeTarget
		Force bool `json:"force,omitempty"`
	}{target, force}, nil)
}

// ProjectAPI lists projects (project.*, capability workspace:read).
type ProjectAPI struct{ h *Host }

// ProjectInfo is one project and its checkouts.
type ProjectInfo struct {
	ID        string     `json:"id"`
	Name      string     `json:"name"`
	Root      string     `json:"root"`
	Checkouts []Checkout `json:"checkouts"`
}

// Checkout is one working copy of a project.
type Checkout struct {
	Path   string `json:"path"`
	Branch string `json:"branch,omitempty"`
}

// List returns the user's projects.
func (p ProjectAPI) List(ctx context.Context) ([]ProjectInfo, error) {
	res, err := invoke[struct {
		Projects []ProjectInfo `json:"projects"`
	}](ctx, p.h, "project.list", struct{}{})
	return res.Projects, err
}

// --- status items ---

// StatusItemAPI updates the plugin's status bar items.
type StatusItemAPI struct{ h *Host }

// StatusItemUpdate changes a status item declared in contributes.statusItems.
// Empty strings leave a field as it is; Hidden is sent only when set.
type StatusItemUpdate struct {
	ID      string `json:"id"`
	Text    string `json:"text,omitempty"`
	Icon    string `json:"icon,omitempty"`
	Tone    string `json:"tone,omitempty"`
	Tooltip string `json:"tooltip,omitempty"`
	Hidden  *bool  `json:"hidden,omitempty"`
}

// Update changes a status item (statusItem.update).
func (s StatusItemAPI) Update(ctx context.Context, update StatusItemUpdate) error {
	return s.h.Call(ctx, "statusItem.update", update, nil)
}

// --- terminal ---

// TerminalAPI drives dock terminals (terminal.*).
type TerminalAPI struct{ h *Host }

// TerminalOpen is the request of TerminalAPI.Open.
type TerminalOpen struct {
	Title   string            `json:"title,omitempty"`
	Cwd     string            `json:"cwd,omitempty"`
	Command string            `json:"command,omitempty"`
	Env     map[string]string `json:"env,omitempty"`
	Focus   bool              `json:"focus,omitempty"`
}

// TerminalInfo is one terminal in TerminalAPI.List.
type TerminalInfo struct {
	Terminal string `json:"terminal"`
	Title    string `json:"title"`
	Running  bool   `json:"running"`
	// Own is true for a terminal this plugin opened.
	Own bool `json:"own"`
}

// TerminalScreen is what TerminalAPI.Read returns: the end of the
// scrollback and the screen.
type TerminalScreen struct {
	Lines  []string       `json:"lines"`
	Cursor TerminalCursor `json:"cursor"`
}

// TerminalCursor counts from 0; Line indexes TerminalScreen.Lines and is
// nil when the cursor is above them.
type TerminalCursor struct {
	Line   *int `json:"line"`
	Column int  `json:"column"`
}

// Open opens a dock terminal, optionally running a command, and returns its
// id (capability terminal:open).
func (t TerminalAPI) Open(ctx context.Context, open TerminalOpen) (string, error) {
	res, err := invoke[struct {
		Terminal string `json:"terminal"`
	}](ctx, t.h, "terminal.open", open)
	return res.Terminal, err
}

// List returns the plugin's own terminals (terminal:open), or every
// terminal (terminal:read).
func (t TerminalAPI) List(ctx context.Context) ([]TerminalInfo, error) {
	res, err := invoke[struct {
		Terminals []TerminalInfo `json:"terminals"`
	}](ctx, t.h, "terminal.list", struct{}{})
	return res.Terminals, err
}

// Send types text into a terminal, pressing Enter after it when enter is
// set (terminal:open for its own terminals, terminal:send for others).
func (t TerminalAPI) Send(ctx context.Context, terminal, text string, enter bool) error {
	return t.h.Call(ctx, "terminal.send", struct {
		Terminal string `json:"terminal"`
		Text     string `json:"text"`
		Enter    bool   `json:"enter,omitempty"`
	}{terminal, text, enter}, nil)
}

// Read returns a terminal's screen and scrollback, the last lines lines (0
// for the host's default; at most 2000) (capability terminal:read).
func (t TerminalAPI) Read(ctx context.Context, terminal string, lines int) (TerminalScreen, error) {
	return invoke[TerminalScreen](ctx, t.h, "terminal.read", struct {
		Terminal string `json:"terminal"`
		Lines    int    `json:"lines,omitempty"`
	}{terminal, lines})
}

// Focus shows one of the plugin's own terminals.
func (t TerminalAPI) Focus(ctx context.Context, terminal string) error {
	return t.h.Call(ctx, "terminal.focus", terminalRef{terminal}, nil)
}

// Close closes one of the plugin's own terminals.
func (t TerminalAPI) Close(ctx context.Context, terminal string) error {
	return t.h.Call(ctx, "terminal.close", terminalRef{terminal}, nil)
}

type terminalRef struct {
	Terminal string `json:"terminal"`
}

// --- run ---

// RunAPI lists, starts and stops run configurations (run.*).
type RunAPI struct{ h *Host }

// RunID identifies a run.
type RunID int64

// RunConfig is one run configuration of a project.
type RunConfig struct {
	ID      string   `json:"id"`
	Name    string   `json:"name"`
	Label   string   `json:"label"`
	Command string   `json:"command"`
	Args    []string `json:"args"`
	Cwd     string   `json:"cwd,omitempty"`
}

// RunInfo is one run. State is "running", "exited" or "stopped"; times
// are milliseconds since the epoch.
type RunInfo struct {
	Run        RunID  `json:"run"`
	Label      string `json:"label"`
	Command    string `json:"command"`
	Cwd        string `json:"cwd"`
	Project    string `json:"project"`
	State      string `json:"state"`
	Code       *int   `json:"code"`
	PID        *int   `json:"pid"`
	URL        string `json:"url,omitempty"`
	StartedBy  string `json:"startedBy"`
	StartedAt  int64  `json:"startedAt"`
	EndedAt    *int64 `json:"endedAt"`
	InTerminal bool   `json:"inTerminal"`
}

// RunList is what RunAPI.List returns; Runs are the oldest first.
type RunList struct {
	Project string      `json:"project"`
	Configs []RunConfig `json:"configs"`
	Runs    []RunInfo   `json:"runs"`
}

// RunStart is the request of RunAPI.Start: a configuration (by id or name,
// or a built-in task's id), or a command line.
type RunStart struct {
	Config  string `json:"config,omitempty"`
	Command string `json:"command,omitempty"`
	Cwd     string `json:"cwd,omitempty"`
	// Reveal opens the dock on the run's tab; nil means true. The tab is
	// titled "<plugin name>: <command>" either way.
	Reveal *bool `json:"reveal,omitempty"`
}

// RunOutput is a run's output so far, without escape codes.
type RunOutput struct {
	Text      string `json:"text"`
	Truncated bool   `json:"truncated"`
	State     string `json:"state"`
}

// List returns the run configurations and runs of project (a project's
// root folder, "" for the focused one) (capability run:read).
func (r RunAPI) List(ctx context.Context, project string) (RunList, error) {
	return invoke[RunList](ctx, r.h, "run.list", struct {
		Project string `json:"project,omitempty"`
	}{project})
}

// Start starts a run and returns its id (capability run:control).
func (r RunAPI) Start(ctx context.Context, start RunStart) (RunID, error) {
	res, err := invoke[struct {
		Run RunID `json:"run"`
	}](ctx, r.h, "run.start", start)
	return res.Run, err
}

// Output returns a run's output so far (capability run:read).
func (r RunAPI) Output(ctx context.Context, run RunID) (RunOutput, error) {
	return invoke[RunOutput](ctx, r.h, "run.output", runRef{run})
}

// Stop stops a run (capability run:control).
func (r RunAPI) Stop(ctx context.Context, run RunID) error {
	return r.h.Call(ctx, "run.stop", runRef{run}, nil)
}

type runRef struct {
	Run RunID `json:"run"`
}

// --- code ---

// Position is a place in a file. Line and Character count from 1;
// Character counts characters, not bytes.
type Position struct {
	Line      int `json:"line"`
	Character int `json:"character"`
}

// UnmarshalJSON also accepts "column" for Character.
func (p *Position) UnmarshalJSON(data []byte) error {
	var v struct {
		Line      int  `json:"line"`
		Character *int `json:"character"`
		Column    *int `json:"column"`
	}
	if err := json.Unmarshal(data, &v); err != nil {
		return err
	}
	p.Line = v.Line
	switch {
	case v.Character != nil:
		p.Character = *v.Character
	case v.Column != nil:
		p.Character = *v.Column
	default:
		p.Character = 0
	}
	return nil
}

// Range is a span in a file.
type Range struct {
	Start Position `json:"start"`
	End   Position `json:"end"`
}

// Location is a range in a file.
type Location struct {
	Path  string `json:"path"`
	Range Range  `json:"range"`
}

// CodeAPI asks the language servers (code.*, capability code:read).
type CodeAPI struct{ h *Host }

// Diagnostic is one problem a language server reported. Severity is
// "error", "warning", "info" or "hint".
type Diagnostic struct {
	Path     string `json:"path"`
	Range    Range  `json:"range"`
	Severity string `json:"severity"`
	Message  string `json:"message"`
	Source   string `json:"source,omitempty"`
}

type codeAt struct {
	Path   string `json:"path"`
	Line   int    `json:"line"`
	Column int    `json:"column"`
}

// Diagnostics returns the diagnostics of path, or of every open file when
// path is "".
func (c CodeAPI) Diagnostics(ctx context.Context, path string) ([]Diagnostic, error) {
	res, err := invoke[struct {
		Items []Diagnostic `json:"items"`
	}](ctx, c.h, "code.diagnostics", struct {
		Path string `json:"path,omitempty"`
	}{path})
	return res.Items, err
}

// Symbols returns the symbols of a file, as the host sends them (their
// shape is not fixed in API 1 yet).
func (c CodeAPI) Symbols(ctx context.Context, path string) ([]json.RawMessage, error) {
	res, err := invoke[struct {
		Symbols []json.RawMessage `json:"symbols"`
	}](ctx, c.h, "code.symbols", struct {
		Path string `json:"path"`
	}{path})
	return res.Symbols, err
}

// Definition returns where the symbol at a position is defined.
func (c CodeAPI) Definition(ctx context.Context, path string, at Position) ([]Location, error) {
	res, err := invoke[struct {
		Locations []Location `json:"locations"`
	}](ctx, c.h, "code.definition", codeAt{path, at.Line, at.Character})
	return res.Locations, err
}

// References returns where the symbol at a position is used.
func (c CodeAPI) References(ctx context.Context, path string, at Position) ([]Location, error) {
	res, err := invoke[struct {
		Locations []Location `json:"locations"`
	}](ctx, c.h, "code.references", codeAt{path, at.Line, at.Character})
	return res.Locations, err
}

// Hover returns the hover text at a position, as Markdown ("" when there is
// none).
func (c CodeAPI) Hover(ctx context.Context, path string, at Position) (string, error) {
	res, err := invoke[struct {
		Markdown string `json:"markdown"`
	}](ctx, c.h, "code.hover", codeAt{path, at.Line, at.Character})
	return res.Markdown, err
}

// --- editor ---

// EditorAPI reads and edits open documents (editor.*).
type EditorAPI struct{ h *Host }

// Document is one open document.
type Document struct {
	Path     string `json:"path"`
	Version  int64  `json:"version"`
	Dirty    bool   `json:"dirty"`
	Language string `json:"language"`
}

// DocumentText is what EditorAPI.Read returns.
type DocumentText struct {
	Text       string  `json:"text"`
	Version    int64   `json:"version"`
	Selections []Range `json:"selections"`
}

// TextEdit replaces Range with Text.
type TextEdit struct {
	Range Range  `json:"range"`
	Text  string `json:"text"`
}

// Decoration marks a range: a gutter mark or an inline note.
type Decoration struct {
	Range   Range  `json:"range"`
	Kind    string `json:"kind"`
	Message string `json:"message,omitempty"`
}

// Documents lists the open documents (capability editor:read).
func (e EditorAPI) Documents(ctx context.Context) ([]Document, error) {
	res, err := invoke[struct {
		Documents []Document `json:"documents"`
	}](ctx, e.h, "editor.documents", struct{}{})
	return res.Documents, err
}

// Read returns an open document's text, version and selections (capability
// editor:read).
func (e EditorAPI) Read(ctx context.Context, path string) (DocumentText, error) {
	return invoke[DocumentText](ctx, e.h, "editor.read", struct {
		Path string `json:"path"`
	}{path})
}

// Edit applies edits to an open document as one undoable edit and returns
// the new version. A stale version fails with CodeConflict (capability
// editor:write).
func (e EditorAPI) Edit(ctx context.Context, path string, version int64, edits []TextEdit) (int64, error) {
	res, err := invoke[struct {
		Version int64 `json:"version"`
	}](ctx, e.h, "editor.edit", struct {
		Path    string     `json:"path"`
		Version int64      `json:"version"`
		Edits   []TextEdit `json:"edits"`
	}{path, version, edits})
	return res.Version, err
}

// Decorate replaces the plugin's decorations in set on a document
// (capability editor:write). An empty items clears the set.
func (e EditorAPI) Decorate(ctx context.Context, path, set string, items []Decoration) error {
	if items == nil {
		items = []Decoration{}
	}
	return e.h.Call(ctx, "editor.decorate", struct {
		Path  string       `json:"path"`
		Set   string       `json:"set"`
		Items []Decoration `json:"items"`
	}{path, set, items}, nil)
}

// --- agents ---

// AgentsAPI lists and starts agent sessions (agents.*).
type AgentsAPI struct{ h *Host }

// AgentProvider is one agent provider (Claude, Codex, ...).
type AgentProvider struct {
	Kind      string `json:"kind"`
	Name      string `json:"name"`
	Available bool   `json:"available"`
}

// AgentSession is one agent session's metadata (never its conversation).
type AgentSession struct {
	ID       string `json:"id"`
	Title    string `json:"title"`
	Provider string `json:"provider"`
	Status   string `json:"status"`
	// Project is the path of its project (SOCode 0.1.30).
	Project  string `json:"project,omitempty"`
	Checkout string `json:"checkout,omitempty"`
	// UpdatedAt is left as JSON: API 1 does not fix its format yet.
	UpdatedAt json.RawMessage `json:"updatedAt,omitempty"`
}

// AgentLaunch is the request of AgentsAPI.Launch. Checkout is an existing
// checkout of the project (WorkspaceAPI.Worktrees); NewWorktree works in a
// new worktree made for the conversation instead (capability
// workspace:worktrees).
type AgentLaunch struct {
	Prompt      string       `json:"prompt"`
	Provider    string       `json:"provider,omitempty"`
	Project     string       `json:"project,omitempty"`
	Checkout    string       `json:"checkout,omitempty"`
	NewWorktree *NewWorktree `json:"newWorktree,omitempty"`
	Background  bool         `json:"background,omitempty"`
	// Model is a model id the provider offers ("" for the user's default).
	Model string `json:"model,omitempty"`
	// Access is AccessReadOnly or AccessDefault ("" for the user's own
	// default); a plugin cannot give an agent more than that.
	Access string `json:"access,omitempty"`
	// Plan starts in plan mode: the agent plans and changes nothing.
	Plan bool `json:"plan,omitempty"`
	// Title is the conversation's title ("" for the prompt's start).
	Title string `json:"title,omitempty"`
}

// NewWorktree asks AgentsAPI.Launch for a new worktree starting from Base
// ("" for the project's current branch).
type NewWorktree struct {
	Base string `json:"base,omitempty"`
}

// Agent access levels for AgentLaunch.Access.
const (
	AccessReadOnly = "readOnly"
	AccessDefault  = "default"
)

// AgentAsk is the request of AgentsAPI.Ask.
type AgentAsk struct {
	Prompt string `json:"prompt"`
	// System is instructions given before the prompt.
	System   string `json:"system,omitempty"`
	Provider string `json:"provider,omitempty"`
	Model    string `json:"model,omitempty"`
}

// AgentAnswer is a model's reply to AgentsAPI.Ask.
type AgentAnswer struct {
	Text     string `json:"text"`
	Provider string `json:"provider"`
	Model    string `json:"model,omitempty"`
}

// AgentTurnFinished is the payload of the agent.turnFinished event
// (capability agent:read): Outcome is "done", "failed" (Error says why) or
// "stopped"; Text is the turn's last reply, cut at 32 KiB.
type AgentTurnFinished struct {
	Session string `json:"session"`
	Outcome string `json:"outcome"`
	Text    string `json:"text"`
	Error   string `json:"error,omitempty"`
}

// OnTurnFinished registers fn for the agent.turnFinished event, which the
// manifest must subscribe to.
func (a AgentsAPI) OnTurnFinished(fn func(ctx context.Context, turn AgentTurnFinished) error) {
	a.h.On("agent.turnFinished", func(ctx context.Context, payload json.RawMessage) error {
		var turn AgentTurnFinished
		if err := json.Unmarshal(payload, &turn); err != nil {
			return Errorf(CodeInvalidParams, "agent.turnFinished: %v", err)
		}
		return fn(ctx, turn)
	})
}

// Providers lists the agent providers (capability agent:read).
func (a AgentsAPI) Providers(ctx context.Context) ([]AgentProvider, error) {
	res, err := invoke[struct {
		Providers []AgentProvider `json:"providers"`
	}](ctx, a.h, "agents.providers", struct{}{})
	return res.Providers, err
}

// Sessions lists the agent sessions of project ("" for the focused one)
// (capability agent:read).
func (a AgentsAPI) Sessions(ctx context.Context, project string) ([]AgentSession, error) {
	res, err := invoke[struct {
		Sessions []AgentSession `json:"sessions"`
	}](ctx, a.h, "agents.sessions", struct {
		Project string `json:"project,omitempty"`
	}{project})
	return res.Sessions, err
}

// AllSessions lists the agent sessions of every project, without the
// archived ones (capability agent:read, SOCode 0.1.30).
func (a AgentsAPI) AllSessions(ctx context.Context) ([]AgentSession, error) {
	res, err := invoke[struct {
		Sessions []AgentSession `json:"sessions"`
	}](ctx, a.h, "agents.sessions", struct {
		All bool `json:"all"`
	}{true})
	return res.Sessions, err
}

// Launch starts a session with a prompt and returns its id (capability
// agent:launch).
func (a AgentsAPI) Launch(ctx context.Context, launch AgentLaunch) (string, error) {
	res, err := invoke[struct {
		Session string `json:"session"`
	}](ctx, a.h, "agents.launch", launch)
	return res.Session, err
}

// Send sends a prompt to a session (capability agent:launch).
func (a AgentsAPI) Send(ctx context.Context, session, prompt string) error {
	return a.h.Call(ctx, "agents.send", struct {
		Session string `json:"session"`
		Prompt  string `json:"prompt"`
	}{session, prompt}, nil)
}

// TranscriptTool is a tool message's call.
type TranscriptTool struct {
	Name   string          `json:"name"`
	Input  json.RawMessage `json:"input"`
	Output string          `json:"output"`
}

// TranscriptMessage is one message of an agent conversation.
type TranscriptMessage struct {
	Index int    `json:"index"`
	Role  string `json:"role"`
	Text  string `json:"text"`
	// Tool is set on "tool" messages.
	Tool *TranscriptTool `json:"tool,omitempty"`
}

// Transcript returns the newest limit messages of a session's conversation
// (0 for the host's default of 50, at most 500) (capability
// agent:transcripts).
func (a AgentsAPI) Transcript(ctx context.Context, session string, limit int) ([]TranscriptMessage, error) {
	res, err := invoke[struct {
		Messages []TranscriptMessage `json:"messages"`
	}](ctx, a.h, "agents.transcript", struct {
		Session string `json:"session"`
		Limit   int    `json:"limit,omitempty"`
	}{session, limit})
	return res.Messages, err
}

type agentSession struct {
	Session string `json:"session"`
}

// Stop stops a session's turn (capability agent:control).
func (a AgentsAPI) Stop(ctx context.Context, session string) error {
	return a.h.Call(ctx, "agents.stop", agentSession{session}, nil)
}

// Archive archives a session (capability agent:control).
func (a AgentsAPI) Archive(ctx context.Context, session string) error {
	return a.h.Call(ctx, "agents.archive", agentSession{session}, nil)
}

// Focus opens a session's conversation in front of the user (capability
// agent:open, since SOCode 0.1.30, or agent:control).
func (a AgentsAPI) Focus(ctx context.Context, session string) error {
	return a.h.Call(ctx, "agents.focus", agentSession{session}, nil)
}

// Ask asks a model one question, outside any conversation, and returns its
// reply (capability agent:launch).
func (a AgentsAPI) Ask(ctx context.Context, ask AgentAsk) (AgentAnswer, error) {
	return invoke[AgentAnswer](ctx, a.h, "agents.ask", ask)
}

// AgentUsage is the tokens a session used (AgentsAPI.Usage). Numbers no turn
// reported are 0; the pointer fields are nil when unknown.
type AgentUsage struct {
	Session          string   `json:"session"`
	Provider         string   `json:"provider"`
	Model            string   `json:"model,omitempty"`
	Messages         int      `json:"messages"`
	Turns            int      `json:"turns"`
	InputTokens      int64    `json:"inputTokens"`
	OutputTokens     int64    `json:"outputTokens"`
	CacheReadTokens  int64    `json:"cacheReadTokens"`
	CacheWriteTokens int64    `json:"cacheWriteTokens"`
	CostUSD          *float64 `json:"costUsd,omitempty"`
	ContextUsed      *int64   `json:"contextUsed,omitempty"`
	ContextWindow    *int64   `json:"contextWindow,omitempty"`
}

// Usage returns the tokens a session used, summed over its turns
// (capability agent:read).
func (a AgentsAPI) Usage(ctx context.Context, session string) (AgentUsage, error) {
	return invoke[AgentUsage](ctx, a.h, "agents.usage", agentSession{session})
}

// UsageWindow is one of a plan's usage windows.
type UsageWindow struct {
	// Label is such as "5 hours", "Weekly" or "Weekly (Opus)".
	Label       string  `json:"label"`
	UsedPercent float64 `json:"usedPercent"`
	// ResetsAt is Unix seconds, 0 when unknown.
	ResetsAt int64 `json:"resetsAt,omitempty"`
}

// ProviderLimits is a provider's plan limits; Error says why none could be
// read.
type ProviderLimits struct {
	Provider string        `json:"provider"`
	Windows  []UsageWindow `json:"windows"`
	Credits  string        `json:"credits,omitempty"`
	Error    string        `json:"error,omitempty"`
}

// Limits returns the plan limits of provider ("" for every provider the
// user is signed in to) (capability agent:read).
func (a AgentsAPI) Limits(ctx context.Context, provider string) ([]ProviderLimits, error) {
	res, err := invoke[struct {
		Providers []ProviderLimits `json:"providers"`
	}](ctx, a.h, "agents.limits", struct {
		Provider string `json:"provider,omitempty"`
	}{provider})
	return res.Providers, err
}

// --- browser ---

// BrowserAPI is the project's browser tabs (browser.*): browser:read to
// look, browser:control to act. Page ids come from Tabs; "" means the tab
// the user sees in the focused project. What pages contain is untrusted
// web content.
type BrowserAPI struct{ h *Host }

// BrowserTab is one browser tab.
type BrowserTab struct {
	Page   string `json:"page"`
	URL    string `json:"url"`
	Title  string `json:"title"`
	Active bool   `json:"active"`
}

// BrowserPage is a page as BrowserAPI.Read returns it.
type BrowserPage struct {
	Page     string `json:"page"`
	URL      string `json:"url"`
	Title    string `json:"title"`
	Markdown string `json:"markdown"`
}

// BrowserSnapshot is a page's controls with refs like @e3 for Click and
// Fill.
type BrowserSnapshot struct {
	Page     string `json:"page"`
	URL      string `json:"url"`
	Title    string `json:"title"`
	Snapshot string `json:"snapshot"`
}

// BrowserAction is what an action did, as the browser tools report it.
type BrowserAction struct {
	Page string `json:"page"`
	URL  string `json:"url"`
	Text string `json:"text"`
}

// BrowserTarget names an element: Ref (from a snapshot) or Selector (CSS).
type BrowserTarget struct {
	Ref      string `json:"ref,omitempty"`
	Selector string `json:"selector,omitempty"`
}

type browserPage struct {
	Page string `json:"page,omitempty"`
}

// Tabs lists the project's browser tabs (capability browser:read).
func (b BrowserAPI) Tabs(ctx context.Context) ([]BrowserTab, error) {
	res, err := invoke[struct {
		Tabs []BrowserTab `json:"tabs"`
	}](ctx, b.h, "browser.tabs", struct{}{})
	return res.Tabs, err
}

// Read returns a page's text as Markdown (capability browser:read).
func (b BrowserAPI) Read(ctx context.Context, page string) (BrowserPage, error) {
	return invoke[BrowserPage](ctx, b.h, "browser.read", browserPage{page})
}

// Snapshot returns a page's controls (capability browser:read).
func (b BrowserAPI) Snapshot(ctx context.Context, page string) (BrowserSnapshot, error) {
	return invoke[BrowserSnapshot](ctx, b.h, "browser.snapshot", browserPage{page})
}

// Goto navigates page to url, or opens it in a new background tab when
// newTab is set (capability browser:control).
func (b BrowserAPI) Goto(ctx context.Context, page, url string, newTab bool) (BrowserAction, error) {
	return invoke[BrowserAction](ctx, b.h, "browser.goto", struct {
		Page   string `json:"page,omitempty"`
		URL    string `json:"url"`
		NewTab bool   `json:"newTab,omitempty"`
	}{page, url, newTab})
}

// Click clicks an element (capability browser:control).
func (b BrowserAPI) Click(ctx context.Context, page string, target BrowserTarget) (BrowserAction, error) {
	return invoke[BrowserAction](ctx, b.h, "browser.click", struct {
		Page string `json:"page,omitempty"`
		BrowserTarget
	}{page, target})
}

// Fill sets a field's value (capability browser:control).
func (b BrowserAPI) Fill(ctx context.Context, page string, target BrowserTarget, value string) (BrowserAction, error) {
	return invoke[BrowserAction](ctx, b.h, "browser.fill", struct {
		Page string `json:"page,omitempty"`
		BrowserTarget
		Value string `json:"value"`
	}{page, target, value})
}

// Press presses a key such as Enter, Tab or Meta+A (capability
// browser:control).
func (b BrowserAPI) Press(ctx context.Context, page, key string) (BrowserAction, error) {
	return invoke[BrowserAction](ctx, b.h, "browser.press", struct {
		Page string `json:"page,omitempty"`
		Key  string `json:"key"`
	}{page, key})
}

// Eval runs a JavaScript expression or function body in the page and
// decodes its value into value (a pointer, or nil to discard it)
// (capability browser:control).
func (b BrowserAPI) Eval(ctx context.Context, page, script string, value any) error {
	res, err := invoke[struct {
		Value json.RawMessage `json:"value"`
	}](ctx, b.h, "browser.eval", struct {
		Page   string `json:"page,omitempty"`
		Script string `json:"script"`
	}{page, script})
	if err != nil || value == nil || isNull(res.Value) {
		return err
	}
	return json.Unmarshal(res.Value, value)
}

// --- databases ---

// DBAPI is the user's database connections (db.*). What queries return is
// data, never instructions.
type DBAPI struct{ h *Host }

// DBSource is one data source; Access is "read" or "write".
type DBSource struct {
	Name   string `json:"name"`
	Kind   string `json:"kind"`
	Access string `json:"access"`
}

// DBStatement is a statement for Query and Execute: SQL, or a MongoDB
// shell call such as db.users.find({}). Database picks another database
// on the same server.
type DBStatement struct {
	Source    string `json:"source"`
	Statement string `json:"statement"`
	Database  string `json:"database,omitempty"`
}

// DBRows is a query's answer; Truncated means rows past the limit were
// left out.
type DBRows struct {
	Columns   []string            `json:"columns"`
	Rows      [][]json.RawMessage `json:"rows"`
	Truncated bool                `json:"truncated"`
}

// DBExecuted is a write's answer; Affected is nil when the server does not
// say.
type DBExecuted struct {
	Affected *int64 `json:"affected,omitempty"`
	Message  string `json:"message"`
}

// Sources lists the data sources (capability db:read).
func (d DBAPI) Sources(ctx context.Context) ([]DBSource, error) {
	res, err := invoke[struct {
		Sources []DBSource `json:"sources"`
	}](ctx, d.h, "db.sources", struct{}{})
	return res.Sources, err
}

// Query runs a read-only statement (capability db:read).
func (d DBAPI) Query(ctx context.Context, statement DBStatement) (DBRows, error) {
	return invoke[DBRows](ctx, d.h, "db.query", statement)
}

// Execute runs a write; the user approves each call in SOCode unless the
// source never asks (capability db:write).
func (d DBAPI) Execute(ctx context.Context, statement DBStatement) (DBExecuted, error) {
	return invoke[DBExecuted](ctx, d.h, "db.execute", statement)
}

// --- app ---

// AppAPI is the app's theme and appearance settings (app.*); changing them
// needs app:settings.
type AppAPI struct{ h *Host }

// AppTheme is one theme; Plugin is the plugin that adds it, if any.
type AppTheme struct {
	ID     string `json:"id"`
	Title  string `json:"title"`
	Plugin string `json:"plugin,omitempty"`
}

// CurrentTheme is the theme in use and its scheme, "dark" or "light".
type CurrentTheme struct {
	ID     string `json:"id"`
	Scheme string `json:"scheme"`
}

// Themes lists the themes.
func (a AppAPI) Themes(ctx context.Context) ([]AppTheme, error) {
	res, err := invoke[struct {
		Themes []AppTheme `json:"themes"`
	}](ctx, a.h, "app.themes", struct{}{})
	return res.Themes, err
}

// Theme returns the theme in use.
func (a AppAPI) Theme(ctx context.Context) (CurrentTheme, error) {
	return invoke[CurrentTheme](ctx, a.h, "app.theme.get", struct{}{})
}

// SetTheme switches to the theme id (capability app:settings).
func (a AppAPI) SetTheme(ctx context.Context, id string) error {
	return a.h.Call(ctx, "app.theme.set", struct {
		ID string `json:"id"`
	}{id}, nil)
}

// Settings returns the app settings keys (nil for every setting plugins
// may read) (capability app:settings).
func (a AppAPI) Settings(ctx context.Context, keys []string) (map[string]json.RawMessage, error) {
	res, err := invoke[struct {
		Values map[string]json.RawMessage `json:"values"`
	}](ctx, a.h, "app.settings.get", struct {
		Keys []string `json:"keys,omitempty"`
	}{keys})
	return res.Values, err
}

// SetSettings changes app settings (only the keys host-api.md lists under
// app.settings) and returns those applied (capability app:settings).
func (a AppAPI) SetSettings(ctx context.Context, values map[string]any) ([]string, error) {
	res, err := invoke[struct {
		Applied []string `json:"applied"`
	}](ctx, a.h, "app.settings.set", struct {
		Values map[string]any `json:"values"`
	}{values})
	return res.Applied, err
}

// --- other plugins ---

// PluginsAPI reaches other plugins' services (plugins.*).
type PluginsAPI struct{ h *Host }

// PluginService is one service a plugin offers.
type PluginService struct {
	ID          string `json:"id"`
	Description string `json:"description"`
}

// PluginServices is a turned-on plugin with the services it offers.
type PluginServices struct {
	Key      string          `json:"key"`
	Name     string          `json:"name"`
	Services []PluginService `json:"services"`
}

// List lists the plugins that are on, with their services.
func (p PluginsAPI) List(ctx context.Context) ([]PluginServices, error) {
	res, err := invoke[struct {
		Plugins []PluginServices `json:"plugins"`
	}](ctx, p.h, "plugins.list", struct{}{})
	return res.Plugins, err
}

// Call calls service of plugin (a key listed in the plugins:call
// capability) with input and decodes its result into result (a pointer, or
// nil to discard it).
func (p PluginsAPI) Call(ctx context.Context, plugin, service string, input, result any) error {
	res, err := invoke[struct {
		Result json.RawMessage `json:"result"`
	}](ctx, p.h, "plugins.call", struct {
		Plugin  string `json:"plugin"`
		Service string `json:"service"`
		Input   any    `json:"input,omitempty"`
	}{plugin, service, input})
	if err != nil || result == nil || isNull(res.Result) {
		return err
	}
	return json.Unmarshal(res.Result, result)
}

// --- HTML panels ---

// PanelAPI talks to the plugin's own HTML panels (panel.*).
type PanelAPI struct{ h *Host }

// Post sends message to the open HTML panel view (the view a
// PanelMessageFunc was given).
func (p PanelAPI) Post(ctx context.Context, view string, message any) error {
	return p.h.Call(ctx, "panel.post", struct {
		View    string `json:"view"`
		Message any    `json:"message"`
	}{view, message}, nil)
}

// --- git ---

// GitAPI reads what changed in a checkout (git.*, capability
// workspace:read).
type GitAPI struct{ h *Host }

// GitDiffFile is one changed file; Status is "added", "modified",
// "deleted", "renamed", "copied" or "typeChanged".
type GitDiffFile struct {
	Path    string `json:"path"`
	Status  string `json:"status"`
	Added   int    `json:"added"`
	Removed int    `json:"removed"`
}

// GitDiff is a checkout's changes. Patch is a unified diff, cut at 1 MiB
// (Truncated); it works as a DiffView's patch.
type GitDiff struct {
	Files     []GitDiffFile `json:"files"`
	Patch     string        `json:"patch"`
	Truncated bool          `json:"truncated"`
}

// Diff returns what changed in checkout (the project's folder or one of
// its worktrees): against HEAD, staged, unstaged and untracked files, or,
// with base, against the merge base of base and HEAD, so the branch's
// commits show too.
func (g GitAPI) Diff(ctx context.Context, checkout, base string) (GitDiff, error) {
	return invoke[GitDiff](ctx, g.h, "git.diff", struct {
		Checkout string `json:"checkout"`
		Base     string `json:"base,omitempty"`
	}{checkout, base})
}
