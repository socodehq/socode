// Types for SOCode script plugins (`@socode/plugin`, host API 1).
//
// A script plugin is one ES module that SOCode runs in QuickJS inside its
// plugin host. Its `activate` export receives the `socode` object described
// here; the runtime that builds it is
// crates/socode-core/src/plugin_script/prelude.js. Methods and their
// params come from `socode_plugins::host_api::METHODS` and
// docs/native/plugins/host-api.md; events from host-api.md §4; error codes
// from protocol.md §3.
//
// Views (ui.md): `socode.views.handle` with the component catalog v1 as
// typed JSX (`jsxImportSource: "@socode/plugin"`) or `socode.ui.h`, the
// host-owned data behind `Table`, `Tree` and `LogView`
// (`socode.ui.table`, `socode.ui.tree`, `socode.streams.open`). The
// package's runtime is tiny: component names as string constants and the
// JSX functions, which forward to the plugin host's runtime
// (`globalThis.__socode_jsx`). Agent tools are not declared yet.

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/** A JSON value: what storage keeps and what crosses the protocol. */
export type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

/** A JSON object. */
export type JsonObject = { [key: string]: Json };

/** No params and no result fields. */
export type Empty = Record<string, never>;

/**
 * A file path for `fs.*`: absolute, or starting with `${project}`, `${home}`
 * or `${pluginData}` like capability scopes. `.` and `..` parts are refused.
 */
export type ScopedPath = string;

// ---------------------------------------------------------------------------
// Errors (protocol.md §3)
// ---------------------------------------------------------------------------

/** The closed set of error codes. A plugin throwing another code has it rewritten to `action_failed`. */
export type ErrorCode =
  | "invalid_params"
  | "unknown_method"
  | "capability_denied"
  | "consent_required"
  | "not_permitted"
  | "not_found"
  | "conflict"
  | "timeout"
  | "rate_limited"
  | "too_large"
  | "unavailable"
  | "cancelled"
  | "action_failed";

/** What a `SocodeError` is built from (an error as it travels on the wire). */
export interface WireError {
  code?: ErrorCode;
  message?: string;
  retryable?: boolean;
  retryAfterMs?: number;
}

/**
 * A refused or failed host call rejects with this. Throw one from a command
 * handler to answer with a specific code:
 * `throw new socode.SocodeError({ code: "not_found", message: "No such pod." })`.
 */
export interface SocodeError extends Error {
  name: "SocodeError";
  /** Defaults to `action_failed`. */
  code: ErrorCode;
  /** `conflict`, `timeout`, `rate_limited` and `unavailable` are retryable. */
  retryable: boolean;
  /** Set with `rate_limited`: how long to wait before trying again. */
  retryAfterMs?: number;
}

/** `socode.SocodeError`: the class, for `instanceof` and `throw new`. */
export interface SocodeErrorConstructor {
  new (error?: WireError): SocodeError;
  readonly prototype: SocodeError;
}

// ---------------------------------------------------------------------------
// Capabilities (host-api.md §2)
// ---------------------------------------------------------------------------

export type CapabilityKind =
  | "workspace:read"
  | "workspace:write"
  | "fs:read"
  | "fs:write"
  | "net"
  | "process:run"
  | "terminal:open"
  | "terminal:send"
  | "terminal:read"
  | "run:read"
  | "run:control"
  | "code:read"
  | "editor:read"
  | "editor:write"
  | "agent:read"
  | "agent:launch"
  | "agent:tools"
  | "agent:hooks"
  | "browser:read"
  | "browser:open"
  | "browser:control"
  | "db:read"
  | "db:write"
  | "app:settings"
  | "agent:transcripts"
  | "agent:control"
  | "agent:open"
  | "workspace:worktrees"
  | "plugins:call"
  | "notifications:show"
  | "clipboard:read"
  | "clipboard:write"
  | "storage:own"
  | "secrets:own"
  | "settings:own";

/** One capability from the manifest, as `socode.capabilities` lists it. */
export interface Capability {
  kind: CapabilityKind;
  /** `fs:read`, `fs:write`: `${project}`, `${project}/sub`, `${pluginData}`, `${home}/dir`. */
  paths?: string[];
  /** `net`: host names, `*.example.com` allowed. */
  hosts?: string[];
  /** `net`: keys of its settings in which the user enters one more server each (SOCode 0.1.30). */
  hostSettings?: string[];
  /** `process:run`: program names on `PATH`, or absolute paths. */
  programs?: string[];
  /** `plugins:call`: plugin keys whose services it may call. */
  plugins?: string[];
}

// ---------------------------------------------------------------------------
// What `init` gives the plugin
// ---------------------------------------------------------------------------

/** `socode.plugin`. */
export interface PluginInfo {
  /** The installed plugin's key (`local.todo`, `publisher.id`). */
  key: string;
  version: string;
  /** The plugin's folder. */
  root: string;
  /** The plugin's own data folder (`${pluginData}`). */
  dataDir: string;
  /** Loaded in place from a development folder. */
  development: boolean;
}

export type ColorScheme = "light" | "dark";

/** `socode.theme`. */
export interface ThemeInfo {
  scheme: ColorScheme;
}

/** `socode.settings`: the values of `contributes.settings` at start. */
export interface SettingsInfo {
  values: Record<string, Json>;
}

// ---------------------------------------------------------------------------
// Workspace
// ---------------------------------------------------------------------------

/**
 * The active place in SOCode. Today only `project` (the project's root
 * folder) is filled; `checkout` and `file` are documented for later.
 */
export interface WorkspaceContext {
  project?: string;
  checkout?: string;
  file?: string;
}

/** The second argument of a command handler. */
export type CommandContext = WorkspaceContext;

/**
 * What a button passes as a command's `args` (`contributes.buttons`): the
 * place it was clicked in and what it was clicked on.
 */
export type ButtonArgs =
  | { place: "editor.toolbar"; path: string; language: string }
  | {
      place: "editor.context";
      path: string;
      language: string;
      /** The selected text; empty when nothing is selected. */
      selection: string;
      /** 1-based lines and columns of the selection (or the caret). */
      start: { line: number; column: number };
      end: { line: number; column: number };
    }
  | { place: "files.context"; path: string; isDir: boolean; project?: string }
  | {
      place: "chat.message";
      session: string;
      /** The message's index in the conversation. */
      message: number;
      role: "assistant" | "user";
      text: string;
    }
  | { place: "terminal.toolbar"; terminal: string; title: string; cwd?: string }
  | {
      place: "composer.toolbar";
      /** The conversation, when the prompt box belongs to one. */
      session?: string;
      /** What the prompt box holds. */
      text: string;
    };

export type WorkspaceReadContextParams = Empty;
export type WorkspaceReadContextResult = WorkspaceContext;

export interface WorkspaceOpenFileParams {
  path: string;
  line?: number;
  column?: number;
  preview?: boolean;
}

export interface WorkspaceOpenUrlParams {
  url: string;
  /** Open the tab without showing it. */
  background?: boolean;
}

export interface WorkspaceOpenUrlResult {
  /** The project browser tab. */
  tab: string;
}

export interface WorkspaceRevealParams {
  path: string;
}

export interface Checkout {
  path: string;
  branch?: string;
}

export interface Project {
  id: string;
  name: string;
  root: string;
  checkouts: Checkout[];
}

export interface ProjectListResult {
  projects: Project[];
}

// ---------------------------------------------------------------------------
// notifications, clipboard, statusItem
// ---------------------------------------------------------------------------

export type NotificationTone = "neutral" | "accent" | "success" | "warning" | "danger";

export interface NotificationsShowParams {
  /** At most 120 characters. */
  title: string;
  /** At most 1000 characters. */
  body?: string;
  /** Documented; not drawn yet. */
  tone?: NotificationTone;
  /** A desktop notification when the app is in the background. Documented; not sent yet. */
  desktop?: boolean;
}

export interface NotificationsShowResult {
  clicked?: boolean;
}

export interface ClipboardWriteParams {
  /** At most 1 MiB. */
  text: string;
}

/**
 * `quiet` is the default; aliases: `busy` = `accent`, `good` = `success`,
 * `error` = `danger`. Anything else draws as `quiet`.
 */
export type StatusTone =
  | "quiet"
  | "accent"
  | "busy"
  | "success"
  | "good"
  | "warning"
  | "danger"
  | "error";

export interface StatusItemUpdateParams {
  /** One of the manifest's `statusItems` ids; another fails with `not_found`. */
  id: string;
  /** At most 64 characters. */
  text?: string;
  icon?: string;
  tone?: StatusTone;
  /** At most 200 characters. */
  tooltip?: string;
  hidden?: boolean;
}

// ---------------------------------------------------------------------------
// storage, secrets, settings
// ---------------------------------------------------------------------------

/**
 * `global` (default) or `project` (the focused project). Documented; the
 * host does not honour `project` yet and keeps every key global.
 */
export type StorageScope = "global" | "project";

export interface StorageGetParams {
  key: string;
  scope?: StorageScope;
}

export interface StorageGetResult {
  /** `null` when the key is not stored. */
  value: Json;
}

export interface StorageSetParams {
  /** 1–256 characters. */
  key: string;
  /** At most 256 KiB as JSON; 10 MiB and 4096 keys per plugin. */
  value: Json;
  scope?: StorageScope;
}

export interface StorageDeleteParams {
  key: string;
  scope?: StorageScope;
}

export interface StorageKeysParams {
  /** Documented; the host returns every key for now. */
  prefix?: string;
  scope?: StorageScope;
}

export interface StorageKeysResult {
  keys: string[];
}

export interface SecretsGetParams {
  name: string;
}

export interface SecretsGetResult {
  /** `null` when there is no such secret. */
  value: string | null;
}

export interface SecretsSetParams {
  name: string;
  /** At most 16 KiB; 64 secrets per plugin. */
  value: string;
}

export interface SecretsDeleteParams {
  name: string;
}

/**
 * The current values of the plugin's settings: all of them, or the `keys`
 * named; for `project` (default: the focused one), its own values over the
 * global ones. `secret` settings are left out: read them with
 * `secrets.get({ name: "settings.<key>" })`.
 */
export interface SettingsGetParams {
  keys?: string[];
  project?: string;
}

export interface SettingsGetResult {
  values: Record<string, Json>;
}

// ---------------------------------------------------------------------------
// fs (script only)
// ---------------------------------------------------------------------------

export type FileKind = "file" | "directory" | "other";

export interface FsPathParams {
  path: ScopedPath;
}

export interface FsStatResult {
  kind: FileKind;
  size: number;
  /** Milliseconds since the epoch. */
  mtime: number;
}

export interface FsDirEntry {
  name: string;
  kind: FileKind;
}

export interface FsReadDirResult {
  /** Sorted by name; at most 10 000. */
  entries: FsDirEntry[];
}

export interface FsReadTextParams {
  path: ScopedPath;
  /** Fail with `too_large` above this; at most (and by default) 8 MiB. */
  maxBytes?: number;
}

export interface FsReadTextResult {
  /** UTF-8; other bytes fail (use `fs.readBytes`). */
  text: string;
}

export interface FsReadBytesParams {
  path: ScopedPath;
  offset?: number;
  /** At most (and by default) 1 MiB per call. */
  length?: number;
}

export interface FsReadBytesResult {
  /** Base64. */
  data: string;
}

export interface FsWriteTextParams {
  path: ScopedPath;
  text: string;
  /** `false`: fail with `not_found` when the file does not exist. Default `true`. */
  create?: boolean;
}

export interface FsWriteBytesParams {
  path: ScopedPath;
  /** Base64. */
  data: string;
  /** `false`: fail with `not_found` when the file does not exist. Default `true`. */
  create?: boolean;
}

export interface FsRenameParams {
  /** Both paths must be in an `fs:write` scope; an existing `to` fails with `conflict`. */
  from: ScopedPath;
  to: ScopedPath;
}

export interface FsDeleteParams {
  /** Moved to the Trash. */
  path: ScopedPath;
  /** Needed for a folder with files in it. */
  recursive?: boolean;
}

// ---------------------------------------------------------------------------
// net, process (script only)
// ---------------------------------------------------------------------------

export type HttpMethod = "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS";

export interface NetFetchParams {
  /** `https` only, to a host in the `net` capability. */
  url: string;
  /** Default `GET`; case does not matter. */
  method?: HttpMethod | Lowercase<HttpMethod>;
  /** `Host`, `Content-Length`, `Transfer-Encoding` and `Connection` are set by SOCode. */
  headers?: Record<string, string>;
  body?: string;
  /** Default 30 s, at most 120 s. */
  timeoutMs?: number;
}

export interface NetFetchResult {
  status: number;
  /** Lowercase names; repeated headers joined with ", ". */
  headers: Record<string, string>;
  /** Text, or base64 when `encoding` is `base64`. At most 8 MiB. */
  body: string;
  encoding: "utf8" | "base64";
}

/** A WebSocket message: text, or bytes as base64. */
export type NetMessage = string | { base64: string };

export interface NetClosed {
  /** The close code; 1006 when the connection broke. */
  code: number;
  reason: string;
  /** One side closed it, rather than the connection breaking. */
  clean: boolean;
}

/** The raw host method's params; `socode.net.connect` adds the handlers. */
export interface NetConnectParams {
  /** `wss`, to a host in the `net` capability (`ws` to a listed `localhost:<port>`). */
  url: string;
  protocols?: string[];
  /** `Host`, `Connection`, `Upgrade` and `Sec-WebSocket-*` are set by SOCode. */
  headers?: Record<string, string>;
  /** For connecting. Default 30 s, at most 120 s. */
  timeoutMs?: number;
}

export interface NetConnectResult {
  socket: string;
  /** The subprotocol the server chose, or "". */
  protocol: string;
}

export interface NetSendParams {
  socket: string;
  /** `text` or `base64`, one of them. */
  text?: string;
  base64?: string;
}

export interface NetReceiveParams {
  socket: string;
}

export interface NetReceiveResult {
  messages: ({ text: string } | { base64: string })[];
  /** The socket is closed; no more calls for it. */
  closed?: NetClosed;
}

export interface NetCloseParams {
  socket: string;
  /** 1000 (the default), or 3000 to 4999. */
  code?: number;
  /** At most 123 bytes. */
  reason?: string;
}

export interface SocketOptions extends NetConnectParams {
  /** One message, in order. At most 1 MiB each. */
  onMessage?: (message: NetMessage, socket: Socket) => void | Promise<void>;
  /** Called once, whoever closed it. SOCode does not reconnect. */
  onClose?: (closed: NetClosed, socket: Socket) => void | Promise<void>;
}

/** An open WebSocket, from `socode.net.connect`. */
export interface Socket {
  readonly protocol: string;
  readonly open: boolean;
  /** At most 64 KiB with its JSON around it. */
  send(message: NetMessage): Promise<void>;
  /** `onClose` follows. */
  close(code?: number, reason?: string): Promise<void>;
}

export interface ProcessRunParams {
  /** A program in the `process:run` capability. */
  program: string;
  args?: string[];
  /** An absolute folder; default the plugin's data folder. */
  cwd?: string;
  /** Added to a small environment; `DYLD_*` and `LD_*` are refused. */
  env?: Record<string, string>;
  stdin?: string;
  /** Default 30 s, at most 10 minutes; then the call fails with `timeout`. */
  timeoutMs?: number;
}

export interface ProcessRunResult {
  /** `null` when a signal ended the program. */
  code: number | null;
  stdout: string;
  stderr: string;
}

// ---------------------------------------------------------------------------
// terminal, run
// ---------------------------------------------------------------------------

export interface TerminalOpenParams {
  title?: string;
  cwd?: string;
  command?: string;
  env?: Record<string, string>;
  focus?: boolean;
}

export interface TerminalOpenResult {
  terminal: string;
}

export interface TerminalInfo {
  terminal: string;
  title: string;
  running: boolean;
  /** Opened by this plugin. */
  own: boolean;
}

export interface TerminalListResult {
  terminals: TerminalInfo[];
}

export interface TerminalSendParams {
  terminal: string;
  text: string;
  enter?: boolean;
}

export interface TerminalReadParams {
  terminal: string;
  /** At most 2000. */
  lines?: number;
}

export interface TerminalReadResult {
  lines: string[];
  cursor: Json;
}

export interface TerminalParams {
  terminal: string;
}

/** A run's id, as `run.start` and `run.list` answer it. */
export type RunId = number;

export type RunState = "running" | "exited" | "stopped";

export interface RunListParams {
  /** A project's root folder; default the focused project. */
  project?: string;
}

export interface RunConfig {
  id: string;
  name: string;
  label: string;
  command: string;
  args: string[];
  cwd?: string | null;
}

export interface RunInfo {
  run: RunId;
  label: string;
  command: string;
  cwd: string;
  project: string;
  state: RunState;
  /** The exit code once `exited`. */
  code: number | null;
  pid: number | null;
  url: string | null;
  startedBy: "user" | "agent";
  /** Milliseconds since the epoch. */
  startedAt: number;
  endedAt: number | null;
  inTerminal: boolean;
}

export interface RunListResult {
  project: string;
  configs: RunConfig[];
  /** The oldest first. */
  runs: RunInfo[];
}

export interface RunStartParams {
  /** A configuration's id or name, or a built-in task's id. */
  config?: string;
  /** A command line, instead of `config`. */
  command?: string;
  /** Replaces the configuration's folder. */
  cwd?: string;
  /**
   * Open the dock on the run's tab (default `true`); `false` adds the tab
   * ("<plugin name>: <command>") without opening the dock.
   */
  reveal?: boolean;
}

export interface RunStartResult {
  run: RunId;
}

export interface RunOutputParams {
  run: RunId;
  /** Streams arrive with P3; `true` fails with `not_permitted`. */
  stream?: false;
}

export interface RunOutputResult {
  /** Without escape codes. */
  text: string;
  truncated: boolean;
  state: RunState;
}

export interface RunStopParams {
  run: RunId;
}

// ---------------------------------------------------------------------------
// code, editor
// ---------------------------------------------------------------------------

/**
 * A place in a file, as `code.*` and `editor.*` answer and take it: `line`
 * counts from 1, `character` counts Unicode characters from 1 (`column` is
 * accepted as a synonym in params). A range's `end` is exclusive.
 */
export interface Position {
  line: number;
  character: number;
}

export interface Range {
  start: Position;
  end: Position;
}

export interface Location {
  path: string;
  range: Range;
}

export type DiagnosticSeverity = "error" | "warning" | "info" | "hint";

export interface Diagnostic {
  path: string;
  range: Range;
  severity: DiagnosticSeverity;
  message: string;
  source?: string;
}

export interface CodeDiagnosticsParams {
  path?: string;
}

export interface CodeDiagnosticsResult {
  items: Diagnostic[];
}

export interface CodeSymbolsParams {
  path: string;
}

/** The symbol shape is not fixed in host-api.md yet. */
export interface CodeSymbolsResult {
  symbols: JsonObject[];
}

export interface CodePositionParams {
  path: string;
  line: number;
  column: number;
}

export interface CodeLocationsResult {
  locations: Location[];
}

export interface CodeHoverResult {
  markdown?: string;
}

export interface EditorDocument {
  path: string;
  version: number;
  dirty: boolean;
  language: string;
}

export interface EditorDocumentsResult {
  documents: EditorDocument[];
}

export interface EditorReadParams {
  path: string;
}

export interface EditorReadResult {
  text: string;
  version: number;
  selections: Range[];
}

export interface TextEdit {
  range: Range;
  text: string;
}

export interface EditorEditParams {
  path: string;
  /** A stale version fails with `conflict`. */
  version: number;
  edits: TextEdit[];
}

export interface EditorEditResult {
  version: number;
}

export interface Decoration {
  range: Range;
  kind: string;
  message?: string;
}

export interface EditorDecorateParams {
  path: string;
  /** Replaces this plugin's decorations in the named set. */
  set: string;
  items: Decoration[];
}

// ---------------------------------------------------------------------------
// agents
// ---------------------------------------------------------------------------

export interface AgentProvider {
  kind: string;
  name: string;
  available: boolean;
}

export interface AgentsProvidersResult {
  providers: AgentProvider[];
}

export interface AgentsSessionsParams {
  /** A project open in SOCode; the focused one when left out. */
  project?: string;
  /** The sessions of every project, without archived ones (SOCode 0.1.30). Not with `project`. */
  all?: boolean;
}

export interface AgentSession {
  id: string;
  title: string;
  provider: string;
  status: string;
  /** The path of its project (SOCode 0.1.30). */
  project?: string;
  checkout: string;
  updatedAt: string;
}

export interface AgentsSessionsResult {
  sessions: AgentSession[];
}

export interface AgentsLaunchParams {
  prompt: string;
  provider?: string;
  project?: string;
  /** An existing checkout of the project (`workspace.worktrees`). */
  checkout?: string;
  /** Work in a new worktree made for this conversation instead (`workspace:worktrees`). */
  newWorktree?: { base?: string };
  background?: boolean;
  /** A model id the provider offers; the user's default when left out. */
  model?: string;
  /**
   * `readOnly`, or the user's own default for the project. A plugin cannot
   * give an agent more access than the user's default.
   */
  access?: "readOnly" | "default";
  /** Start in plan mode: the agent plans and changes nothing. */
  plan?: boolean;
  /** The conversation's title; the prompt's start when left out. */
  title?: string;
}

export interface AgentsLaunchResult {
  session: string;
}

export interface AgentSessionParams {
  session: string;
}

export interface AgentsUsageParams {
  session: string;
}

/** Tokens a conversation used, as its agent reported them. */
export interface AgentsUsageResult {
  session: string;
  provider: string;
  model?: string;
  /** Messages in the conversation (yours and the agent's). */
  messages: number;
  turns: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  /** In US dollars, when the provider reports a cost. */
  costUsd?: number;
  /** The context window's use at the last turn, when known. */
  contextUsed?: number;
  contextWindow?: number;
}

export interface AgentsLimitsParams {
  /** One provider; all signed-in ones when left out. */
  provider?: string;
}

export interface UsageWindow {
  /** Such as `5 hours`, `Weekly` or `Weekly (Opus)`. */
  label: string;
  usedPercent: number;
  /** Unix seconds. */
  resetsAt?: number;
}

export interface ProviderLimits {
  provider: string;
  windows: UsageWindow[];
  /** Credits or spend left, as the provider words it. */
  credits?: string;
  /** Why nothing could be read (not signed in, the provider does not say). */
  error?: string;
}

export interface AgentsLimitsResult {
  providers: ProviderLimits[];
}

export interface AgentsAskParams {
  prompt: string;
  /** Instructions given before the prompt. */
  system?: string;
  provider?: string;
  model?: string;
}

export interface AgentsAskResult {
  text: string;
  provider: string;
  model?: string;
}

export interface Worktree {
  path: string;
  branch?: string;
  /** The project's own checkout. */
  main: boolean;
}

export interface WorkspaceWorktreesParams {
  project?: string;
}

export interface WorkspaceWorktreesResult {
  worktrees: Worktree[];
}

export interface WorkspaceCreateWorktreeParams {
  project?: string;
  branch: string;
  /** The branch or commit it starts from; the project's current branch when left out. */
  base?: string;
}

/** One of `path` or `branch` names the worktree. */
export interface WorkspaceWorktreeTarget {
  project?: string;
  path?: string;
  branch?: string;
}

export interface WorkspaceMergeWorktreeParams extends WorkspaceWorktreeTarget {
  /** Delete the worktree after a clean merge; its conversations move to the project. */
  delete?: boolean;
}

export interface WorkspaceMergeWorktreeResult {
  merged: boolean;
  /** What git said, or why it did not merge (a conflict leaves the target untouched). */
  message: string;
  deleted: boolean;
}

export interface WorkspaceRemoveWorktreeParams extends WorkspaceWorktreeTarget {
  /** Delete even with uncommitted changes. */
  force?: boolean;
}

export interface GitDiffParams {
  /** A checkout: the project or one of its worktrees. */
  checkout: string;
  /** Compare with this branch or commit (merge base) instead of `HEAD`. */
  base?: string;
}

export interface GitDiffFile {
  path: string;
  status: "added" | "modified" | "deleted" | "renamed" | (string & {});
  added: number;
  removed: number;
}

export interface GitDiffResult {
  files: GitDiffFile[];
  /** A unified diff, cut at 1 MiB (`truncated`). Works as `DiffView`'s `patch`. */
  patch: string;
  truncated: boolean;
}

export interface AgentsSendParams {
  session: string;
  prompt: string;
}

// ---------------------------------------------------------------------------
// stream.open, ui.dialog, ui.confirm (host-api.md §3, protocol.md §8)
// ---------------------------------------------------------------------------

/** `log`: lines for `LogView`; `table`: rows by key; `bytes`: terminal output. */
export type StreamKind = "log" | "table" | "bytes";

export interface StreamOpenParams {
  kind: StreamKind;
  title?: string;
  /** Ring size in lines or rows; default 100 000, at most 1 000 000. */
  capacity?: number;
}

export interface StreamOpenResult {
  stream: string;
}

/**
 * A modal over the view that asks. The exact shape settles with the host's
 * dialog support; `contribution` names the plugin view drawn inside.
 */
export interface UiDialogParams {
  title: string;
  contribution?: string;
  props?: JsonObject;
  [field: string]: Json | undefined;
}

export interface UiDialogResult {
  view?: string;
  [field: string]: Json | undefined;
}

export interface UiConfirmParams {
  title: string;
  body?: string;
  /** The confirm button's label. */
  confirm: string;
  cancel?: string;
  tone?: Tone;
}

export interface UiConfirmResult {
  confirmed: boolean;
}

// ---------------------------------------------------------------------------
// Nodes (ui.md §3)
// ---------------------------------------------------------------------------

/** What `socode.ui.h` and JSX make. Rendering turns it into a wire node. */
export interface SocodeElement {
  readonly $$typeof: symbol;
  type: string | symbol | FunctionComponent<any>;
  key: string | null;
  props: Record<string, unknown>;
}

/** Anything a render may return or nest: `null`, `false` and `true` draw nothing. */
export type UiChild = SocodeElement | string | number | boolean | null | undefined | UiChild[];

/** A function component: called with its props on every render (no hooks). */
export type FunctionComponent<P = {}> = (props: P & { children?: UiChild }) => UiChild;

/** A callback prop. It runs against the revision the user saw (ui.md §4). */
export type Callback<A extends unknown[] = []> = (...args: A) => unknown;

// ---------------------------------------------------------------------------
// Component catalog v1 (ui.md §7, §8)
// ---------------------------------------------------------------------------

export type Tone = "neutral" | "accent" | "success" | "warning" | "danger" | "muted";
export type Size = "s" | "m" | "l";
export type Space = "none" | "xs" | "s" | "m" | "l" | "xl";
/** Pixels, a percentage (`"40%"`), `"fill"` or `"auto"`. */
export type Length = number | `${number}%` | "fill" | "auto";
/** A name from SOCode's icon set (`plug`, `rocket`, `terminal`, `globe`, ...). */
export type IconName = string;
/** A table source or stream: its id, or the object `socode.ui.table` / `socode.streams.open` returned. */
export type SourceRef = string | { toJSON(): string | null };

/** Props every component accepts. */
export interface CommonProps {
  testId?: string;
  tooltip?: string;
  hidden?: boolean;
}

export interface WithChildren {
  children?: UiChild;
}

/** Text children only. */
export interface WithText {
  children?: string | number | (string | number | null | undefined | false)[];
}

export interface MenuItem {
  id: string;
  label: string;
  icon?: IconName;
  shortcut?: string;
  tone?: Tone;
  separator?: boolean;
  danger?: boolean;
  disabled?: boolean;
  /** Context menus (`onContextMenu`): runs when the item is picked. */
  onSelect?: () => void | Promise<void>;
}

export interface Option {
  value: string;
  label: string;
  icon?: IconName;
}

// Layout

export interface StackProps extends CommonProps, WithChildren {
  gap?: Space;
  padding?: Space;
  align?: "start" | "center" | "end" | "stretch";
  width?: Length;
  height?: Length;
}

export interface RowProps extends StackProps {
  justify?: "start" | "center" | "end" | "between";
  wrap?: boolean;
}

export interface GridProps extends CommonProps, WithChildren {
  columns?: number | Length[];
  gap?: Space;
  padding?: Space;
}

export interface SplitProps extends CommonProps, WithChildren {
  direction?: "horizontal" | "vertical";
  sizes?: Length[];
  resizable?: boolean;
  onResize?: Callback<[sizes: number[]]>;
}

export interface TabsProps extends CommonProps, WithChildren {
  /** The selected `Tab`'s `id`; host-owned (ui.md §6). */
  value?: string;
  onChange?: Callback<[value: string]>;
}

export interface TabProps extends CommonProps, WithChildren {
  id: string;
  title: string;
  icon?: IconName;
  badge?: string | number;
}

export interface ToolbarProps extends CommonProps, WithChildren {
  gap?: Space;
}

export interface CardProps extends CommonProps, WithChildren {
  title?: string;
  subtitle?: string;
  tone?: Tone;
  padding?: Space;
  onPress?: Callback;
}

export interface SeparatorProps extends CommonProps {
  direction?: "horizontal" | "vertical";
}

export interface ScrollProps extends CommonProps, WithChildren {
  direction?: "vertical" | "horizontal" | "both";
  height?: Length;
  stickToBottom?: boolean;
}

export interface CollapsibleProps extends CommonProps, WithChildren {
  title: string;
  open?: boolean;
  onToggle?: Callback<[open: boolean]>;
}

export interface FieldProps extends CommonProps, WithChildren {
  label: string;
  help?: string;
  error?: string;
}

// Content

export interface TextProps extends CommonProps, WithText {
  tone?: Tone;
  size?: Size;
  weight?: "regular" | "medium" | "bold";
  mono?: boolean;
  truncate?: boolean;
  selectable?: boolean;
}

export interface HeadingProps extends CommonProps, WithText {
  level?: 1 | 2 | 3;
}

export interface BadgeProps extends CommonProps, WithText {
  tone?: Tone;
  icon?: IconName;
}

export interface IconProps extends CommonProps {
  name: IconName;
  tone?: Tone;
  size?: Size;
}

export interface CodeProps extends CommonProps, WithText {}

export interface LinkProps extends CommonProps, WithText {
  /** `https`, `http` or `mailto`, opened with the host's consent. */
  href?: string;
  onPress?: Callback;
}

export interface MarkdownProps extends CommonProps {
  /** GFM, at most 64 KiB. */
  source: string;
  onLink?: Callback<[href: string]>;
}

export interface KeyValueItem {
  key: string;
  value: string | number;
  tone?: Tone;
  mono?: boolean;
}

export interface KeyValueProps extends CommonProps {
  items: KeyValueItem[];
  columns?: number;
}

export interface CalloutProps extends CommonProps, WithChildren {
  tone?: Tone;
  title?: string;
  icon?: IconName;
}

export interface EmptyStateProps extends CommonProps, WithChildren {
  icon?: IconName;
  title: string;
  description?: string;
}

export interface RelativeTimeProps extends CommonProps {
  /** ISO 8601 or epoch milliseconds; redrawn by the host. */
  at: string | number;
  style?: "short" | "long";
}

export interface ProgressProps extends CommonProps {
  /** 0–1; leave out for indeterminate. */
  value?: number;
  tone?: Tone;
  label?: string;
}

export type StepState = "pending" | "running" | "done" | "failed" | "skipped";

export interface StepsProps extends CommonProps {
  items: { id: string; title: string; state: StepState; detail?: string }[];
}

export interface SpinnerProps extends CommonProps {
  size?: Size;
}

export interface ImageProps extends CommonProps {
  /** A PNG, JPEG, WebP or SVG file inside the plugin. */
  src: string;
  alt?: string;
  width?: Length;
  height?: Length;
}

// Forms and actions

export interface ButtonProps extends CommonProps {
  label: string;
  icon?: IconName;
  tone?: Tone;
  variant?: "solid" | "outline" | "ghost";
  disabled?: boolean;
  loading?: boolean;
  onPress?: Callback;
  /** Display only. */
  shortcut?: string;
}

export interface IconButtonProps extends CommonProps {
  icon: IconName;
  /** The accessible name. */
  label: string;
  tone?: Tone;
  disabled?: boolean;
  onPress?: Callback;
}

export interface InputProps extends CommonProps {
  /** Host-owned (ui.md §6): typing shows at once; the plugin hears `onChange`. */
  value?: string;
  placeholder?: string;
  onChange?: Callback<[value: string]>;
  onSubmit?: Callback<[value: string]>;
  kind?: "text" | "search" | "number" | "password";
  disabled?: boolean;
  autoFocus?: boolean;
  /** A `Table` or `Tree` source this input filters on the host, with no round trip. */
  filterFor?: string;
}

export interface TextareaProps extends CommonProps {
  value?: string;
  placeholder?: string;
  rows?: number;
  onChange?: Callback<[value: string]>;
  disabled?: boolean;
}

export interface SwitchProps extends CommonProps {
  checked?: boolean;
  label?: string;
  onChange?: Callback<[checked: boolean]>;
  disabled?: boolean;
}

export type CheckboxProps = SwitchProps;

export interface SelectProps extends CommonProps {
  value?: string;
  options: Option[];
  onChange?: Callback<[value: string]>;
  placeholder?: string;
  searchable?: boolean;
}

export interface RadioProps extends CommonProps {
  value?: string;
  options: Option[];
  onChange?: Callback<[value: string]>;
  direction?: "horizontal" | "vertical";
}

export interface SliderProps extends CommonProps {
  value?: number;
  min?: number;
  max?: number;
  step?: number;
  onChange?: Callback<[value: number]>;
}

export interface MenuProps extends CommonProps, WithChildren {
  items: MenuItem[];
  onSelect?: Callback<[id: string]>;
}

// Data

export interface KeysArg {
  keys: string[];
}

export interface KeyArg {
  key: string;
}

export interface ListProps extends CommonProps, WithChildren {
  selectable?: "none" | "single" | "multi";
  selection?: string[];
  onSelectionChange?: Callback<[selection: KeysArg]>;
  emptyText?: string;
}

export interface ListItemProps extends CommonProps {
  title: string;
  subtitle?: string;
  icon?: IconName;
  tone?: Tone;
  badge?: string | number;
  trailing?: string;
  onPress?: Callback;
  /** Returns the menu's items. */
  onContextMenu?: (item: KeyArg & KeysArg) => MenuItem[] | Promise<MenuItem[]>;
}

export interface TableColumn {
  id: string;
  title: string;
  width?: Length;
  sortable?: boolean;
  align?: "start" | "center" | "end";
  kind?: "text" | "badge" | "relativeTime" | "number" | "mono";
}

export interface TableSort {
  column: string;
  direction: "asc" | "desc";
}

/** A string, a number, or `{ text, tone?, icon?, mono? }`. At most 4 KiB. */
export type Cell = string | number | { text: string; tone?: Tone; icon?: IconName; mono?: boolean };

export interface TableRow {
  key: string;
  cells: Record<string, Cell>;
}

export interface TableProps extends CommonProps {
  /** A `socode.ui.table` source, or a `table` stream. */
  source: SourceRef;
  columns: TableColumn[];
  sort?: TableSort;
  sortMode?: "host" | "plugin";
  selection?: "none" | "single" | "multi";
  filter?: string;
  emptyText?: string;
  hasMore?: boolean;
  onSortChange?: Callback<[sort: TableSort]>;
  onSelectionChange?: Callback<[selection: KeysArg]>;
  onActivate?: Callback<[row: KeyArg]>;
  onContextMenu?: (item: KeyArg & KeysArg) => MenuItem[] | Promise<MenuItem[]>;
  onLoadMore?: Callback;
}

export interface TreeItem {
  key: string;
  parent?: string | null;
  label: string;
  icon?: IconName;
  badge?: { text: string; tone?: Tone };
  trailing?: string;
  hasChildren?: boolean;
  expanded?: boolean;
}

export interface TreeProps extends CommonProps {
  source: SourceRef;
  selection?: "none" | "single" | "multi";
  filter?: string;
  filterFor?: string;
  onSelectionChange?: Callback<[selection: KeysArg]>;
  onActivate?: Callback<[item: KeyArg]>;
  onExpand?: Callback<[item: { key: string; expanded?: boolean }]>;
  onContextMenu?: (item: KeyArg & KeysArg) => MenuItem[] | Promise<MenuItem[]>;
}

// Heavy host views

export interface LogViewProps extends CommonProps {
  /** A `log` stream. */
  stream: SourceRef;
  follow?: boolean;
  wrap?: boolean;
  highlight?: "auto" | "ansi" | "none";
  search?: string;
  /** Ring size; default 100 000, at most 1 000 000. */
  maxLines?: number;
  onFollowChange?: Callback<[follow: boolean]>;
}

export interface DiffFile {
  path?: string;
  old?: string;
  new?: string;
  /** A unified diff, instead of `old` and `new`. */
  patch?: string;
}

export interface DiffViewProps extends CommonProps {
  files?: DiffFile[];
  /** Over 256 KiB: send the diff through a stream instead. */
  stream?: SourceRef;
  layout?: "split" | "unified";
  file?: string;
  onFileChange?: Callback<[path: string]>;
  onLineComment?: Callback<[comment: { path: string; side: "old" | "new"; line: number; text: string }]>;
}

export interface TerminalProps extends CommonProps {
  /** Run in a PTY; needs `terminal:open`. */
  command?: string[];
  cwd?: string;
  env?: Record<string, string>;
  title?: string;
  /** A read-only display of a `bytes` stream, instead of `command`. */
  stream?: SourceRef;
  openInDock?: boolean;
  onExit?: Callback<[exit: { code: number | null }]>;
}

/**
 * One of the user's agent conversations, live (`agent:read`): its title and
 * status, its latest reply as it streams, the tool running and approvals
 * waiting (answered right there), drawn by the host.
 */
export interface AgentViewProps extends CommonProps {
  /** A session id from `agents.sessions` or `agents.launch`. */
  session: string;
  /** A box to send it a follow-up. */
  composer?: boolean;
  /** The user asked to open the conversation (the host opens it too). */
  onOpen?: Callback<[]>;
}

export interface CodeViewProps extends CommonProps {
  /** At most 1 MiB; or `stream`. */
  text?: string;
  stream?: SourceRef;
  language?: string;
  lineNumbers?: boolean;
  highlightLines?: number[];
  wrap?: boolean;
  onLineClick?: Callback<[line: number]>;
}

/** Every component of catalog v1 with its props. */
export interface Components {
  Stack: StackProps;
  Row: RowProps;
  Grid: GridProps;
  Split: SplitProps;
  Tabs: TabsProps;
  Tab: TabProps;
  Toolbar: ToolbarProps;
  Card: CardProps;
  Separator: SeparatorProps;
  Scroll: ScrollProps;
  Collapsible: CollapsibleProps;
  Field: FieldProps;
  Text: TextProps;
  Heading: HeadingProps;
  Badge: BadgeProps;
  Icon: IconProps;
  Code: CodeProps;
  Link: LinkProps;
  Markdown: MarkdownProps;
  KeyValue: KeyValueProps;
  Callout: CalloutProps;
  EmptyState: EmptyStateProps;
  RelativeTime: RelativeTimeProps;
  Progress: ProgressProps;
  Steps: StepsProps;
  Spinner: SpinnerProps;
  Image: ImageProps;
  Button: ButtonProps;
  IconButton: IconButtonProps;
  Input: InputProps;
  Textarea: TextareaProps;
  Switch: SwitchProps;
  Checkbox: CheckboxProps;
  Select: SelectProps;
  Radio: RadioProps;
  Slider: SliderProps;
  Menu: MenuProps;
  List: ListProps;
  ListItem: ListItemProps;
  Table: TableProps;
  Tree: TreeProps;
  LogView: LogViewProps;
  DiffView: DiffViewProps;
  Terminal: TerminalProps;
  CodeView: CodeViewProps;
  AgentView: AgentViewProps;
}

export type ComponentName = keyof Components;

/** The props `key` adds to any element. */
export interface KeyProps {
  key?: string | number | null;
}

// Each component's name as a constant, so `<Button label="Go" />` works with
// JSX: a capitalised tag is a value, and a string-literal value is checked
// against `JSX.IntrinsicElements`.
export declare const Stack: "Stack";
export declare const Row: "Row";
export declare const Grid: "Grid";
export declare const Split: "Split";
export declare const Tabs: "Tabs";
export declare const Tab: "Tab";
export declare const Toolbar: "Toolbar";
export declare const Card: "Card";
export declare const Separator: "Separator";
export declare const Scroll: "Scroll";
export declare const Collapsible: "Collapsible";
export declare const Field: "Field";
export declare const Text: "Text";
export declare const Heading: "Heading";
export declare const Badge: "Badge";
export declare const Icon: "Icon";
export declare const Code: "Code";
export declare const Link: "Link";
export declare const Markdown: "Markdown";
export declare const KeyValue: "KeyValue";
export declare const Callout: "Callout";
export declare const EmptyState: "EmptyState";
export declare const RelativeTime: "RelativeTime";
export declare const Progress: "Progress";
export declare const Steps: "Steps";
export declare const Spinner: "Spinner";
export declare const Image: "Image";
export declare const Button: "Button";
export declare const IconButton: "IconButton";
export declare const Input: "Input";
export declare const Textarea: "Textarea";
export declare const Switch: "Switch";
export declare const Checkbox: "Checkbox";
export declare const Select: "Select";
export declare const Radio: "Radio";
export declare const Slider: "Slider";
export declare const Menu: "Menu";
export declare const List: "List";
export declare const ListItem: "ListItem";
export declare const Table: "Table";
export declare const Tree: "Tree";
export declare const LogView: "LogView";
export declare const DiffView: "DiffView";
export declare const Terminal: "Terminal";
export declare const CodeView: "CodeView";
export declare const AgentView: "AgentView";

/** Groups children without a node of its own. */
export declare const Fragment: unique symbol;

/** `h(type, props, ...children)`: an element without JSX. */
export declare function createElement<C extends ComponentName>(
  type: C,
  props?: (Components[C] & KeyProps) | null,
  ...children: UiChild[]
): SocodeElement;
export declare function createElement<P>(
  type: FunctionComponent<P>,
  props?: (P & KeyProps) | null,
  ...children: UiChild[]
): SocodeElement;
export declare function createElement(type: typeof Fragment, props?: KeyProps | null, ...children: UiChild[]): SocodeElement;
export declare const h: typeof createElement;

/** The JSX types for `jsxImportSource: "@socode/plugin"`. */
export declare namespace JSX {
  type Element = SocodeElement;
  type ElementType = ComponentName | FunctionComponent<any>;
  interface ElementChildrenAttribute {
    children: {};
  }
  interface IntrinsicAttributes extends KeyProps {}
  interface IntrinsicElements extends IntrinsicMap {}
}

type IntrinsicMap = { [C in ComponentName]: Components[C] & KeyProps };

// ---------------------------------------------------------------------------
// Views (ui.md §2)
// ---------------------------------------------------------------------------

export type ViewArea = "mode" | "right" | "dock" | "tab" | "dialog";

/** One open view, as `socode.views.handle`'s factory receives it. */
export interface View {
  /** The host's id for this open view (`v12`). */
  readonly id: string;
  /** The mode or panel id from the manifest. */
  readonly contribution: string;
  readonly area: ViewArea;
  /** What the view last saved with `saveState` (`null` the first time). */
  readonly state: Json;
  /** `props` given by `ui.openView`, if any. */
  readonly props: JsonObject | null;
  /** Hidden views render once they are shown again. */
  readonly visible: boolean;
  /** Renders again at the next frame (16 ms); calls in between coalesce. Events re-render on their own. */
  update(): void;
  /** Up to 64 KiB of JSON, given back as `state` when the surface opens again. */
  saveState(state: Json): void;
  /** The plugin's commands that are off in this view right now (replaces the list). */
  setFlags(disabled: string[]): void;
  /** Asks the host to close the view. */
  close(): Promise<unknown>;
}

export interface ViewHandle {
  /** The view's tree, from the plugin's current state. A throw shows an error band over the last good tree. */
  render(view: View): UiChild;
  /** The view closed. */
  dispose?(): void | Promise<void>;
  /** The view was hidden or shown. */
  visibility?(visible: boolean): void;
}

/**
 * Called on each `view.open` of the contribution: a `ViewHandle`, a render
 * function, or a module whose default export is the render function (so
 * `() => import("./views/panel.tsx")` works).
 */
export type ViewFactory = (
  view: View,
) =>
  | ViewHandle
  | ((view: View) => UiChild)
  | Promise<ViewHandle | ((view: View) => UiChild) | { default: (view: View) => UiChild }>;

// ---------------------------------------------------------------------------
// Host-owned data (ui.md §8, protocol.md §8)
// ---------------------------------------------------------------------------

/**
 * A `Table` source: changes are collected per key (the last one wins) and
 * sent as `table.patch` once per frame. The host keeps the rows. Pass it as
 * `source` (or its `id`).
 */
export interface TableSource {
  readonly id: string;
  upsert(rows: TableRow | TableRow[]): void;
  remove(keys: string | string[]): void;
  clear(): void;
  toJSON(): string;
}

/** A `Tree` source, sent as `tree.patch`. */
export interface TreeSource {
  readonly id: string;
  upsert(items: TreeItem | TreeItem[]): void;
  /** Removing an item removes its descendants. */
  remove(keys: string | string[]): void;
  clear(): void;
  toJSON(): string;
}

export interface LogLine {
  /** Cut at 16 KiB. */
  text: string;
  level?: "trace" | "debug" | "info" | "warn" | "error" | (string & {});
  ts?: string | number;
}

/**
 * A stream from `socode.streams.open`. It returns at once; `id` is `null`
 * until the host answers (views re-render then, so `stream={logs}` picks it
 * up). Data is batched per 16 ms frame with flow control: a log out of
 * credit drops its oldest buffered lines and sends a "N lines dropped"
 * marker line.
 */
export interface Stream {
  readonly kind: StreamKind;
  readonly id: string | null;
  /** Resolves once the host opened the stream. */
  readonly ready: Promise<Stream>;
  /** `log` streams. */
  write(lines: string | LogLine | (string | LogLine)[]): void;
  /** `table` streams. */
  upsert(rows: TableRow | TableRow[]): void;
  /** `table` streams. */
  remove(keys: string | string[]): void;
  /** `bytes` streams: base64 data. */
  bytes(base64: string): void;
  /** Sends what is buffered, then `stream.end`; the lines stay on screen. */
  end(reason?: "done" | "error", message?: string): void;
  /** Discards the stream. */
  cancel(): void;
  /** The host cancelled the stream (nobody shows it any more): stop producing. */
  oncancel: (() => void | Promise<void>) | null;
  toJSON(): string | null;
}

export interface StreamOptions {
  kind: StreamKind;
  title?: string;
  /** Ring size in lines or rows; default 100 000, at most 1 000 000. */
  capacity?: number;
}

/** `socode.ui`. */
export interface UiApi {
  h: typeof createElement;
  jsx(type: unknown, props: Record<string, unknown> | null, key?: string | number): SocodeElement;
  jsxs(type: unknown, props: Record<string, unknown> | null, key?: string | number): SocodeElement;
  Fragment: typeof Fragment;
  /** The `Table` source with this id (the same object for the same id). */
  table(source: string): TableSource;
  /** The `Tree` source with this id. */
  tree(source: string): TreeSource;
  /** Whether this SOCode draws a component (answered locally). */
  has(component: ComponentName | (string & {})): boolean;
  /** The catalog version the host supports. */
  readonly catalog: number;
  dialog: HostCall<"ui.dialog">;
  confirm: HostCall<"ui.confirm">;
}

/** `socode.streams`. */
export interface StreamsApi {
  open(params: StreamOptions): Stream;
}

/** `socode.stream`: the raw host method; prefer `socode.streams.open`. */
export interface StreamApi {
  open: HostCall<"stream.open">;
}

// ---------------------------------------------------------------------------
// Browser (`browser:read`, `browser:control`)
// ---------------------------------------------------------------------------

export interface BrowserTab {
  /** The page id other browser methods take. */
  page: string;
  url: string;
  title: string;
  /** The tab the user sees. */
  active: boolean;
}

export interface BrowserTabsResult {
  tabs: BrowserTab[];
}

/** `page` defaults to the tab the user sees in the focused project. */
export interface BrowserPageParams {
  page?: string;
}

export interface BrowserReadResult {
  page: string;
  url: string;
  title: string;
  /** The page's text as Markdown. Untrusted web content. */
  markdown: string;
}

export interface BrowserSnapshotResult {
  page: string;
  url: string;
  title: string;
  /** The page's controls with refs like `@e3` for click and fill. */
  snapshot: string;
}

export interface BrowserGotoParams extends BrowserPageParams {
  url: string;
  /** Open a new background tab instead of navigating `page`. */
  newTab?: boolean;
}

/** One of `ref` (from a snapshot) or `selector` (CSS). */
export interface BrowserTargetParams extends BrowserPageParams {
  ref?: string;
  selector?: string;
}

export interface BrowserFillParams extends BrowserTargetParams {
  value: string;
}

export interface BrowserPressParams extends BrowserPageParams {
  /** A key such as `Enter`, `Tab` or `Meta+A`. */
  key: string;
}

export interface BrowserEvalParams extends BrowserPageParams {
  /** A JavaScript expression or function body; its value is returned. */
  script: string;
}

export interface BrowserActionResult {
  page: string;
  url: string;
  /** What the action did, as the browser tools report it. */
  text: string;
}

export interface BrowserEvalResult {
  page: string;
  value: Json;
}

// ---------------------------------------------------------------------------
// Databases (`db:read`, `db:write`)
// ---------------------------------------------------------------------------

export interface DbSource {
  name: string;
  kind: "postgres" | "mongodb" | "sqlite" | (string & {});
  /** What the user allows agents and plugins: `read` or `write`. */
  access: "read" | "write";
}

export interface DbSourcesResult {
  sources: DbSource[];
}

export interface DbStatementParams {
  source: string;
  /** SQL, or a MongoDB shell call such as `db.users.find({})`. */
  statement: string;
  /** Another database on the same server. */
  database?: string;
}

export interface DbQueryResult {
  columns: string[];
  rows: Json[][];
  /** More rows than the limit were left out. */
  truncated: boolean;
}

export interface DbExecuteResult {
  /** Rows or documents changed, when the server says. */
  affected?: number;
  message: string;
}

// ---------------------------------------------------------------------------
// The app's theme and settings (`app:settings`)
// ---------------------------------------------------------------------------

export interface AppTheme {
  id: string;
  title: string;
  /** The plugin that adds it, if any. */
  plugin?: string;
}

export interface AppThemesResult {
  themes: AppTheme[];
}

export interface AppThemeResult {
  id: string;
  scheme: ColorScheme;
}

export interface AppThemeSetParams {
  id: string;
}

export interface AppSettingsGetParams {
  /** Leave out for every setting plugins may read. */
  keys?: string[];
}

export interface AppSettingsResult {
  values: Record<string, Json>;
}

export interface AppSettingsSetParams {
  /** Only the keys host-api.md lists under `app.settings` are accepted. */
  values: Record<string, Json>;
}

export interface AppSettingsSetResult {
  applied: string[];
}

// ---------------------------------------------------------------------------
// Agent conversations (`agent:transcripts`)
// ---------------------------------------------------------------------------

export interface AgentsTranscriptParams {
  session: string;
  /** Newest messages to return; default 50, at most 500. */
  limit?: number;
}

export interface TranscriptMessage {
  index: number;
  role: "user" | "assistant" | "tool" | (string & {});
  text: string;
  /** `tool` messages. */
  tool?: { name: string; input: Json; output: string };
}

export interface AgentsTranscriptResult {
  session: string;
  messages: TranscriptMessage[];
}

// ---------------------------------------------------------------------------
// Other plugins (`plugins:call`) and HTML panels
// ---------------------------------------------------------------------------

export interface PluginServiceInfo {
  id: string;
  description: string;
}

export interface PluginsListResult {
  /** Plugins that are on, with the services they offer. */
  plugins: { key: string; name: string; services: PluginServiceInfo[] }[];
}

export interface PluginsCallParams {
  /** A plugin key listed in the `plugins:call` capability. */
  plugin: string;
  service: string;
  input?: Json;
}

export interface PluginsCallResult {
  result: Json;
}

export interface PanelPostParams {
  /** The HTML panel view the message goes to (from `panels.onMessage`). */
  view: string;
  message: Json;
}

// ---------------------------------------------------------------------------
// Every served method, by its full name
// ---------------------------------------------------------------------------

/**
 * One entry per method in `socode_plugins::host_api::METHODS` (a test keeps
 * them in step). Methods in host-api.md that are not served yet
 * (`fs.watch`, `process.spawn`, `ui.pick`, `stream.close`, `browser.*`,
 * `db.*`, ...) are left out on purpose.
 */
export interface HostMethods {
  "workspace.readContext": { params: WorkspaceReadContextParams; result: WorkspaceReadContextResult };
  "notifications.show": { params: NotificationsShowParams; result: NotificationsShowResult };
  "clipboard.write": { params: ClipboardWriteParams; result: Empty };
  "storage.get": { params: StorageGetParams; result: StorageGetResult };
  "storage.set": { params: StorageSetParams; result: Empty };
  "storage.delete": { params: StorageDeleteParams; result: Empty };
  "storage.keys": { params: StorageKeysParams; result: StorageKeysResult };
  "settings.get": { params: SettingsGetParams; result: SettingsGetResult };
  "statusItem.update": { params: StatusItemUpdateParams; result: Empty };
  "fs.stat": { params: FsPathParams; result: FsStatResult };
  "fs.readDir": { params: FsPathParams; result: FsReadDirResult };
  "fs.readText": { params: FsReadTextParams; result: FsReadTextResult };
  "fs.readBytes": { params: FsReadBytesParams; result: FsReadBytesResult };
  "fs.writeText": { params: FsWriteTextParams; result: Empty };
  "fs.writeBytes": { params: FsWriteBytesParams; result: Empty };
  "fs.rename": { params: FsRenameParams; result: Empty };
  "fs.delete": { params: FsDeleteParams; result: Empty };
  "net.fetch": { params: NetFetchParams; result: NetFetchResult };
  "net.connect": { params: NetConnectParams; result: NetConnectResult };
  "net.send": { params: NetSendParams; result: Empty };
  "net.receive": { params: NetReceiveParams; result: NetReceiveResult };
  "net.close": { params: NetCloseParams; result: Empty };
  "process.run": { params: ProcessRunParams; result: ProcessRunResult };
  "secrets.get": { params: SecretsGetParams; result: SecretsGetResult };
  "secrets.set": { params: SecretsSetParams; result: Empty };
  "secrets.delete": { params: SecretsDeleteParams; result: Empty };
  "project.list": { params: Empty; result: ProjectListResult };
  "workspace.openFile": { params: WorkspaceOpenFileParams; result: Empty };
  "workspace.reveal": { params: WorkspaceRevealParams; result: Empty };
  "workspace.openUrl": { params: WorkspaceOpenUrlParams; result: WorkspaceOpenUrlResult };
  "terminal.open": { params: TerminalOpenParams; result: TerminalOpenResult };
  "terminal.list": { params: Empty; result: TerminalListResult };
  "terminal.send": { params: TerminalSendParams; result: Empty };
  "terminal.read": { params: TerminalReadParams; result: TerminalReadResult };
  "terminal.focus": { params: TerminalParams; result: Empty };
  "terminal.close": { params: TerminalParams; result: Empty };
  "run.list": { params: RunListParams; result: RunListResult };
  "run.output": { params: RunOutputParams; result: RunOutputResult };
  "run.start": { params: RunStartParams; result: RunStartResult };
  "run.stop": { params: RunStopParams; result: Empty };
  "code.diagnostics": { params: CodeDiagnosticsParams; result: CodeDiagnosticsResult };
  "code.symbols": { params: CodeSymbolsParams; result: CodeSymbolsResult };
  "code.definition": { params: CodePositionParams; result: CodeLocationsResult };
  "code.references": { params: CodePositionParams; result: CodeLocationsResult };
  "code.hover": { params: CodePositionParams; result: CodeHoverResult };
  "editor.documents": { params: Empty; result: EditorDocumentsResult };
  "editor.read": { params: EditorReadParams; result: EditorReadResult };
  "editor.edit": { params: EditorEditParams; result: EditorEditResult };
  "editor.decorate": { params: EditorDecorateParams; result: Empty };
  "agents.providers": { params: Empty; result: AgentsProvidersResult };
  "agents.sessions": { params: AgentsSessionsParams; result: AgentsSessionsResult };
  "agents.launch": { params: AgentsLaunchParams; result: AgentsLaunchResult };
  "agents.send": { params: AgentsSendParams; result: Empty };
  "agents.transcript": { params: AgentsTranscriptParams; result: AgentsTranscriptResult };
  "agents.stop": { params: AgentSessionParams; result: Empty };
  "agents.archive": { params: AgentSessionParams; result: Empty };
  "agents.focus": { params: AgentSessionParams; result: Empty };
  "agents.ask": { params: AgentsAskParams; result: AgentsAskResult };
  "agents.usage": { params: AgentsUsageParams; result: AgentsUsageResult };
  "agents.limits": { params: AgentsLimitsParams; result: AgentsLimitsResult };
  "workspace.worktrees": { params: WorkspaceWorktreesParams; result: WorkspaceWorktreesResult };
  "workspace.createWorktree": { params: WorkspaceCreateWorktreeParams; result: Worktree };
  "workspace.mergeWorktree": { params: WorkspaceMergeWorktreeParams; result: WorkspaceMergeWorktreeResult };
  "workspace.removeWorktree": { params: WorkspaceRemoveWorktreeParams; result: Empty };
  "git.diff": { params: GitDiffParams; result: GitDiffResult };
  "stream.open": { params: StreamOpenParams; result: StreamOpenResult };
  "ui.dialog": { params: UiDialogParams; result: UiDialogResult };
  "ui.confirm": { params: UiConfirmParams; result: UiConfirmResult };
  "browser.tabs": { params: Empty; result: BrowserTabsResult };
  "browser.read": { params: BrowserPageParams; result: BrowserReadResult };
  "browser.snapshot": { params: BrowserPageParams; result: BrowserSnapshotResult };
  "browser.goto": { params: BrowserGotoParams; result: BrowserActionResult };
  "browser.click": { params: BrowserTargetParams; result: BrowserActionResult };
  "browser.fill": { params: BrowserFillParams; result: BrowserActionResult };
  "browser.press": { params: BrowserPressParams; result: BrowserActionResult };
  "browser.eval": { params: BrowserEvalParams; result: BrowserEvalResult };
  "db.sources": { params: Empty; result: DbSourcesResult };
  "db.query": { params: DbStatementParams; result: DbQueryResult };
  "db.execute": { params: DbStatementParams; result: DbExecuteResult };
  "app.themes": { params: Empty; result: AppThemesResult };
  "app.theme.get": { params: Empty; result: AppThemeResult };
  "app.theme.set": { params: AppThemeSetParams; result: Empty };
  "app.settings.get": { params: AppSettingsGetParams; result: AppSettingsResult };
  "app.settings.set": { params: AppSettingsSetParams; result: AppSettingsSetResult };
  "plugins.list": { params: Empty; result: PluginsListResult };
  "plugins.call": { params: PluginsCallParams; result: PluginsCallResult };
  "panel.post": { params: PanelPostParams; result: Empty };
}

export type MethodName = keyof HostMethods;
export type ParamsOf<M extends MethodName> = HostMethods[M]["params"];
export type ResultOf<M extends MethodName> = HostMethods[M]["result"];

/** `socode.<namespace>.<method>`: params may be left out when every field is optional. */
export type HostCall<M extends MethodName> = {} extends ParamsOf<M>
  ? (params?: ParamsOf<M>) => Promise<ResultOf<M>>
  : (params: ParamsOf<M>) => Promise<ResultOf<M>>;

// ---------------------------------------------------------------------------
// Namespaces on `socode`
// ---------------------------------------------------------------------------

export interface WorkspaceApi {
  readContext: HostCall<"workspace.readContext">;
  openFile: HostCall<"workspace.openFile">;
  reveal: HostCall<"workspace.reveal">;
  openUrl: HostCall<"workspace.openUrl">;
  worktrees: HostCall<"workspace.worktrees">;
  createWorktree: HostCall<"workspace.createWorktree">;
  mergeWorktree: HostCall<"workspace.mergeWorktree">;
  removeWorktree: HostCall<"workspace.removeWorktree">;
}

export interface ProjectApi {
  list: HostCall<"project.list">;
}

export interface NotificationsApi {
  show: HostCall<"notifications.show">;
}

export interface ClipboardApi {
  write: HostCall<"clipboard.write">;
}

export interface StorageApi {
  get: HostCall<"storage.get">;
  set: HostCall<"storage.set">;
  delete: HostCall<"storage.delete">;
  keys: HostCall<"storage.keys">;
}

export interface SecretsApi {
  get: HostCall<"secrets.get">;
  set: HostCall<"secrets.set">;
  delete: HostCall<"secrets.delete">;
}

/** `socode.settings`: the values at start, and `get` for the current ones. */
export interface SettingsApi extends SettingsInfo {
  get(params?: SettingsGetParams): Promise<SettingsGetResult>;
}

export interface StatusItemApi {
  update: HostCall<"statusItem.update">;
}

export interface FsApi {
  stat: HostCall<"fs.stat">;
  readDir: HostCall<"fs.readDir">;
  readText: HostCall<"fs.readText">;
  readBytes: HostCall<"fs.readBytes">;
  writeText: HostCall<"fs.writeText">;
  writeBytes: HostCall<"fs.writeBytes">;
  rename: HostCall<"fs.rename">;
  delete: HostCall<"fs.delete">;
}

export interface NetApi {
  fetch: HostCall<"net.fetch">;
  /** Opens a WebSocket. Needs SOCode 0.1.29. */
  connect(params: SocketOptions): Promise<Socket>;
  /** The raw host methods behind `connect`; prefer the `Socket` it returns. */
  send: HostCall<"net.send">;
  receive: HostCall<"net.receive">;
  close: HostCall<"net.close">;
}

export interface ProcessApi {
  run: HostCall<"process.run">;
}

export interface TerminalApi {
  open: HostCall<"terminal.open">;
  list: HostCall<"terminal.list">;
  send: HostCall<"terminal.send">;
  read: HostCall<"terminal.read">;
  focus: HostCall<"terminal.focus">;
  close: HostCall<"terminal.close">;
}

export interface RunApi {
  list: HostCall<"run.list">;
  output: HostCall<"run.output">;
  start: HostCall<"run.start">;
  stop: HostCall<"run.stop">;
}

export interface CodeApi {
  diagnostics: HostCall<"code.diagnostics">;
  symbols: HostCall<"code.symbols">;
  definition: HostCall<"code.definition">;
  references: HostCall<"code.references">;
  hover: HostCall<"code.hover">;
}

export interface EditorApi {
  documents: HostCall<"editor.documents">;
  read: HostCall<"editor.read">;
  edit: HostCall<"editor.edit">;
  decorate: HostCall<"editor.decorate">;
}

export interface AgentsApi {
  providers: HostCall<"agents.providers">;
  sessions: HostCall<"agents.sessions">;
  launch: HostCall<"agents.launch">;
  send: HostCall<"agents.send">;
  transcript: HostCall<"agents.transcript">;
  stop: HostCall<"agents.stop">;
  archive: HostCall<"agents.archive">;
  /** Opens the conversation in the app's main view. */
  focus: HostCall<"agents.focus">;
  /** A one-off question to a model, with no conversation and no tools. */
  ask: HostCall<"agents.ask">;
  usage: HostCall<"agents.usage">;
  /** The providers' plan limits (the same numbers as SOCode's usage view). */
  limits: HostCall<"agents.limits">;
}

export interface GitApi {
  diff: HostCall<"git.diff">;
}

export interface BrowserApi {
  tabs: HostCall<"browser.tabs">;
  read: HostCall<"browser.read">;
  snapshot: HostCall<"browser.snapshot">;
  goto: HostCall<"browser.goto">;
  click: HostCall<"browser.click">;
  fill: HostCall<"browser.fill">;
  press: HostCall<"browser.press">;
  eval: HostCall<"browser.eval">;
}

export interface DbApi {
  sources: HostCall<"db.sources">;
  query: HostCall<"db.query">;
  /** The user approves each call in SOCode, unless the source never asks. */
  execute: HostCall<"db.execute">;
}

export interface AppApi {
  themes: HostCall<"app.themes">;
  theme: {
    get: HostCall<"app.theme.get">;
    set: HostCall<"app.theme.set">;
  };
  settings: {
    get: HostCall<"app.settings.get">;
    set: HostCall<"app.settings.set">;
  };
}

export interface PluginsApi {
  list: HostCall<"plugins.list">;
  call: HostCall<"plugins.call">;
}

export interface PanelApi {
  post: HostCall<"panel.post">;
}

// ---------------------------------------------------------------------------
// Hooks, agent tools, services, HTML panels and editor providers: what the
// host asks the plugin
// ---------------------------------------------------------------------------

/**
 * `session` is SOCode's conversation (as `agents.sessions` and
 * `agents.transcript` name it; empty when SOCode has not seen the agent's
 * session yet); `agentSession` is the agent's own session id.
 */
export interface PromptBeforePayload {
  session: string;
  agentSession: string;
  provider: string;
  cwd: string;
  text: string;
}

export interface ToolBeforePayload {
  session: string;
  agentSession: string;
  provider: string;
  cwd: string;
  tool: string;
  input: JsonObject;
}

export interface ToolAfterPayload extends ToolBeforePayload {
  output: string;
  isError: boolean;
}

export interface LaunchBeforePayload {
  session: string;
  agentSession: string;
  provider: string;
  cwd: string;
  model?: string;
  /** Variables added to the agent's environment; SOCode's own, `PATH` and `HOME` are refused. */
  env: Record<string, string>;
  /** Text added to the agent's system instructions. */
  instructions: string;
}

export interface WorktreeCreateBeforePayload {
  project: string;
  branch: string;
  base?: string;
}

export interface WorktreeCreateAfterPayload {
  project: string;
  path: string;
  branch: string;
}

export interface SaveBeforePayload {
  path: string;
  language: string;
  text: string;
}

export interface TerminalSendPayload {
  terminal: string;
  cwd?: string;
  text: string;
  /** What sends it: a paste, a run command, a plugin or an agent. */
  source: "paste" | "run" | "plugin" | "agent" | (string & {});
}

/** Hooks a plugin may declare in `contributes.hooks`, with their payloads. */
export interface HookMap {
  /** `agent:hooks`; may change `env` and `instructions`; 500 ms. */
  "agent.launch.before": LaunchBeforePayload;
  /** `workspace:worktrees`; may change `branch` or deny; 500 ms. */
  "worktree.create.before": WorktreeCreateBeforePayload;
  /** `workspace:worktrees`; observes only. */
  "worktree.create.after": WorktreeCreateAfterPayload;
  /** `agent:hooks`; may change `text`; 500 ms. */
  "agent.prompt.before": PromptBeforePayload;
  /** `agent:hooks`; may change `input`; 500 ms. */
  "agent.tool.before": ToolBeforePayload;
  /** `agent:hooks`; observes only. */
  "agent.tool.after": ToolAfterPayload;
  /** `editor:write`; may change `text`; 200 ms. */
  "editor.save.before": SaveBeforePayload;
  /** `terminal:send`; may change `text`; 200 ms. */
  "terminal.send": TerminalSendPayload;
}

export type HookName = keyof HookMap;

/**
 * Nothing (or `{}`) lets the action go on unchanged. `changes` replaces
 * the payload fields the hook allows; `deny` stops it, and `reason` is shown.
 */
export type HookResult<H extends HookName> =
  | void
  | undefined
  | null
  | { decision?: "continue"; changes?: Partial<HookMap[H]> }
  | { decision: "deny"; reason?: string };

export type HookHandler<H extends HookName> = (
  payload: HookMap[H],
  info: { deadlineMs: number },
) => HookResult<H> | Promise<HookResult<H>>;

export interface ToolContent {
  type: "text";
  text: string;
}

/**
 * A string is the tool's text; `{ content, isError }` is passed as is; any
 * other value is sent as JSON text.
 */
export type ToolResult = string | { content: ToolContent[]; isError?: boolean } | Json;

export type ToolHandler = (
  input: JsonObject,
  info: { session?: string },
) => ToolResult | Promise<ToolResult>;

export type ServiceHandler = (
  input: Json,
  info: { caller: string },
) => Json | void | Promise<Json | void>;

export type PanelMessageHandler = (
  message: Json,
  info: { view: string },
) => Json | void | Promise<Json | void>;

/** A position in a document: 1-based. */
export interface TextPosition {
  line: number;
  column: number;
}

export interface TextRange {
  start: TextPosition;
  end: TextPosition;
}

/** An edit an editor provider answers (1-based lines and columns). */
export interface ProviderEdit {
  range: TextRange;
  text: string;
}

export interface ProviderRequest {
  path: string;
  language: string;
  /** The document's text. */
  text: string;
  position: TextPosition;
}

/** What each editor provider kind is asked and answers (`contributes.editorProviders`). */
export interface ProviderMap {
  completion: {
    params: ProviderRequest & { prefix: string };
    result: {
      items: {
        label: string;
        insertText?: string;
        detail?: string;
        documentation?: string;
        kind?: "function" | "variable" | "keyword" | "snippet" | "text" | (string & {});
      }[];
    };
  };
  hover: { params: ProviderRequest; result: { markdown?: string } };
  signature: {
    params: ProviderRequest;
    result: { label?: string; documentation?: string; activeParameter?: number };
  };
  links: {
    params: Omit<ProviderRequest, "position">;
    result: { links: { range: TextRange; target: string }[] };
  };
  codeActions: {
    params: ProviderRequest & { range: TextRange; diagnostics: string[] };
    result: { actions: { title: string; edits: ProviderEdit[] }[] };
  };
  rename: { params: ProviderRequest & { newName: string }; result: { edits: ProviderEdit[] } };
  gutter: {
    params: Omit<ProviderRequest, "position">;
    result: {
      marks: {
        line: number;
        icon?: string;
        tooltip?: string;
        tone?: "info" | "success" | "warning" | "danger";
      }[];
    };
  };
  header: {
    params: Omit<ProviderRequest, "position">;
    result: { text?: string; tone?: "info" | "success" | "warning" | "danger" };
  };
}

export type ProviderKind = keyof ProviderMap;

export type ProviderHandler<K extends ProviderKind> = (
  params: ProviderMap[K]["params"],
) => ProviderMap[K]["result"] | Promise<ProviderMap[K]["result"]>;


// ---------------------------------------------------------------------------
// Events (host-api.md §4)
// ---------------------------------------------------------------------------

export interface ProjectEvent {
  project: string;
}

export interface EditorEvent {
  path: string;
  language: string;
}

export interface DiagnosticsChangedEvent {
  path: string;
  /** Errors, warnings, infos and hints together. */
  count: number;
}

export interface RunEvent {
  run: RunId;
  config?: string;
  /** `run.finished`: the exit code. */
  code?: number | null;
}

export interface AgentStatusEvent {
  session: string;
  status: string;
}

export interface WorktreeEvent {
  project: string;
  path: string;
  branch?: string;
}

export interface AgentTurnFinishedEvent {
  session: string;
  /** `done`, `failed` (an error ended it) or `stopped` (someone stopped it). */
  outcome: "done" | "failed" | "stopped";
  /** The turn's last reply, cut at 32 KiB; empty without `agent:transcripts`. */
  text: string;
  /** The error, when `failed`. */
  error?: string;
}

export interface ThemeChangedEvent {
  scheme: ColorScheme;
}

/**
 * Every event a plugin may subscribe to (`socode_plugins::contributions::EVENTS`),
 * with its payload. Subscribe in `contributes.events` too, and hold the
 * capability of its domain, or it is never delivered.
 */
export interface EventMap {
  /** `workspace:read`; also sent once right after subscribing. */
  "workspace.changed": WorkspaceContext;
  /** `workspace:read`. */
  "project.added": ProjectEvent;
  /** `workspace:read`. */
  "project.removed": ProjectEvent;
  /** `editor:read`. */
  "editor.opened": EditorEvent;
  /** `editor:read`. */
  "editor.saved": EditorEvent;
  /** `editor:read`. */
  "editor.closed": EditorEvent;
  /** `code:read`. */
  "code.diagnosticsChanged": DiagnosticsChangedEvent;
  /** `run:read`. */
  "run.started": RunEvent;
  /** `run:read`. */
  "run.finished": RunEvent;
  /** `agent:read`. */
  "agent.statusChanged": AgentStatusEvent;
  /** `agent:read`. */
  "agent.turnFinished": AgentTurnFinishedEvent;
  /** `workspace:read`: a worktree was made, by anyone (the user, an agent, a plugin). */
  "worktree.created": WorktreeEvent;
  /** `workspace:read`. */
  "worktree.removed": WorktreeEvent;
  /** No capability needed. */
  "theme.changed": ThemeChangedEvent;
}

export type EventName = keyof EventMap;

export type EventHandler<E extends EventName> = (payload: EventMap[E]) => void | Promise<void>;

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/**
 * A string is shown as a notice; so is `{ message }`. Anything else shows
 * nothing. A `composer.toolbar` button's command may answer `insertText`,
 * which goes into the prompt box at the caret.
 */
export type CommandResult =
  | string
  | { message?: string; insertText?: string }
  | void
  | undefined
  | null;

export type CommandHandler = (
  args: unknown,
  context: CommandContext,
) => CommandResult | Promise<CommandResult>;

// ---------------------------------------------------------------------------
// The `socode` object
// ---------------------------------------------------------------------------

export interface Logger {
  debug(...args: unknown[]): void;
  info(...args: unknown[]): void;
  warn(...args: unknown[]): void;
  error(...args: unknown[]): void;
}

/** What `activate` receives. */
export interface Socode {
  /** Any host method by its full name; prefer the typed namespaces. */
  call<M extends MethodName>(method: M, params?: ParamsOf<M>): Promise<ResultOf<M>>;
  call(method: string, params?: JsonObject): Promise<unknown>;

  host: {
    /** Whether this SOCode serves a method (known from `init`, no round trip). */
    has(method: MethodName | (string & {})): boolean;
  };

  commands: {
    /** Answers a command from `contributes.commands`. Only while `activate` runs. */
    handle(id: string, handler: CommandHandler): void;
  };

  events: {
    /** Listens to an event from `contributes.events`. Only while `activate` runs. */
    on<E extends EventName>(name: E, listener: EventHandler<E>): void;
  };

  views: {
    /**
     * Draws a mode or panel from `contributes.modes` / `contributes.panels`
     * (by its id). Only while `activate` runs.
     */
    handle(contribution: string, factory: ViewFactory): void;
  };

  hooks: {
    /** Answers a hook from `contributes.hooks`. Only while `activate` runs. */
    on<H extends HookName>(name: H, handler: HookHandler<H>): void;
  };

  tools: {
    /** Serves an agent tool from `contributes.agentTools`. Only while `activate` runs. */
    handle(name: string, handler: ToolHandler): void;
  };

  services: {
    /** Serves a service from `contributes.services`. Only while `activate` runs. */
    handle(id: string, handler: ServiceHandler): void;
  };

  panels: {
    /**
     * Answers messages an HTML panel (`contributes.panels` with `entry`)
     * sends with `window.socode.post`. Only while `activate` runs.
     */
    onMessage(contribution: string, handler: PanelMessageHandler): void;
  };

  ui: UiApi;
  streams: StreamsApi;
  stream: StreamApi;

  /** Writes to the plugin's log (8000 characters per entry). */
  log: Logger;

  SocodeError: SocodeErrorConstructor;

  plugin: PluginInfo;
  settings: SettingsApi;
  theme: ThemeInfo;
  /** `LANG` of the app, e.g. `en_US.UTF-8`; may be empty. */
  locale: string;
  /** The manifest's capabilities. Informational: every call is checked again. */
  capabilities: Capability[];

  workspace: WorkspaceApi;
  project: ProjectApi;
  notifications: NotificationsApi;
  clipboard: ClipboardApi;
  storage: StorageApi;
  secrets: SecretsApi;
  statusItem: StatusItemApi;
  fs: FsApi;
  net: NetApi;
  process: ProcessApi;
  terminal: TerminalApi;
  run: RunApi;
  code: CodeApi;
  editor: EditorApi & {
    /** Answers an editor provider from `contributes.editorProviders`. Only while `activate` runs. */
    provide<K extends ProviderKind>(kind: K, handler: ProviderHandler<K>): void;
  };
  agents: AgentsApi;
  git: GitApi;
  browser: BrowserApi;
  db: DbApi;
  app: AppApi;
  plugins: PluginsApi;
  panel: PanelApi;
}

/** The default export (or an export named `activate`). Register handlers before it returns. */
export type Activate = (socode: Socode) => void | Promise<void>;

/** An optional `deactivate` export, run on shutdown. */
export type Deactivate = () => void | Promise<void>;

// ---------------------------------------------------------------------------
// Globals the plugin host provides (QuickJS has the ES2023 built-ins and
// these; no DOM, no Node). Declared so a project with `"lib": ["es2023"]`
// compiles; they merge with DOM or Node declarations if those are present.
// ---------------------------------------------------------------------------

declare global {
  /** Each call writes to the plugin's log; `log` is `info`, `trace` is `debug`. */
  interface Console {
    debug(...args: unknown[]): void;
    info(...args: unknown[]): void;
    warn(...args: unknown[]): void;
    error(...args: unknown[]): void;
    log(...args: unknown[]): void;
    trace(...args: unknown[]): void;
  }
  var console: Console;

  function setTimeout<A extends unknown[]>(
    handler: (...args: A) => unknown,
    ms?: number,
    ...args: A
  ): number;
  function setInterval<A extends unknown[]>(
    handler: (...args: A) => unknown,
    ms?: number,
    ...args: A
  ): number;
  function clearTimeout(id: number | null | undefined): void;
  function clearInterval(id: number | null | undefined): void;
  function queueMicrotask(callback: () => void): void;
}
