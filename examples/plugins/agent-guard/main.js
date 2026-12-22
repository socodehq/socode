// Agent Guard: a script plugin that sits between agents and your project.
//
// - `agent.tool.before` stops shell commands that destroy work (a forced
//   push, `rm -rf` of a root, `git reset --hard`, dropping tables) and any
//   tool that writes to a file or folder you protected.
// - Buttons in the file tree and the editor protect files; a button under
//   an agent's reply checks the reply for risky commands.
// - `editor.save.before` trims trailing spaces (a setting turns it off).
// - Agents get a read-only `guard_status` tool that says what is guarded.

const RISKY = [
  { pattern: /\brm\s+-[a-z]*r[a-z]*f?[a-z]*\s+(\/|~|\$HOME)(\s|$)/i, why: "deletes a root or home folder" },
  { pattern: /\bgit\s+push\b[^\n]*\s(--force|-f)(\s|$)/, why: "force-pushes over others' work" },
  { pattern: /\bgit\s+reset\s+--hard\b/, why: "throws away uncommitted changes" },
  { pattern: /\bgit\s+clean\s+-[a-z]*f/, why: "deletes untracked files" },
  { pattern: /\bdrop\s+(table|database|schema)\b/i, why: "drops data" },
  { pattern: /\bmkfs(\.\w+)?\b|\bdd\s+if=.*\bof=\/dev\//, why: "overwrites a disk" },
];

// Tool inputs that name a file the tool changes.
const WRITE_TOOLS = new Set(["Write", "Edit", "MultiEdit", "NotebookEdit", "apply_patch", "write_file", "edit_file"]);

let api = null;
let protectedPaths = [];
let stopped = 0;

const risk = (command) => RISKY.find((r) => r.pattern.test(command));

const isProtected = (path) =>
  typeof path === "string" &&
  protectedPaths.some((p) => path === p || path.startsWith(p.endsWith("/") ? p : `${p}/`));

async function load() {
  const stored = await api.storage.get({ key: "protected" });
  protectedPaths = Array.isArray(stored && stored.value) ? stored.value : [];
}

async function save() {
  await api.storage.set({ key: "protected", value: protectedPaths });
}

async function report(text) {
  stopped += 1;
  await api.statusItem.update({
    id: "guard",
    text: `Guard ${stopped}`,
    tooltip: `Agent Guard stopped ${stopped} action${stopped === 1 ? "" : "s"}. Last: ${text}`,
    tone: "warning",
  });
}

function beforeTool(payload) {
  const input = payload.input || {};
  const command = typeof input.command === "string" ? input.command : "";
  const found = command && risk(command);
  if (found) {
    report(`${payload.tool}: ${command}`);
    return { decision: "deny", reason: `Agent Guard stopped this command: it ${found.why}. Ask the user to run it themselves if it is really needed.` };
  }
  const path = input.file_path || input.path || input.notebook_path;
  if (WRITE_TOOLS.has(payload.tool) && isProtected(path)) {
    report(`${payload.tool}: ${path}`);
    return { decision: "deny", reason: `Agent Guard: the user protected ${path} from agents. Do not change it; tell the user what you would change instead.` };
  }
  return undefined;
}

async function beforeSave(payload) {
  const settings = await api.settings.get({ keys: ["trimOnSave"] });
  if (settings.values.trimOnSave === false) return undefined;
  const text = payload.text.replace(/[ \t]+$/gm, "");
  return text === payload.text ? undefined : { changes: { text } };
}

async function protect(args) {
  const path = args && args.path;
  if (!path) return "Open a file, or right-click one in the file tree.";
  if (!protectedPaths.includes(path)) {
    protectedPaths.push(path);
    await save();
  }
  return `Agents can no longer change ${path.split("/").pop()}.`;
}

async function unprotect(args) {
  const path = args && args.path;
  const before = protectedPaths.length;
  protectedPaths = protectedPaths.filter((p) => p !== path);
  if (protectedPaths.length === before) return "That was not protected.";
  await save();
  return `Agents may change ${path.split("/").pop()} again.`;
}

function checkReply(args) {
  const text = (args && args.text) || "";
  const found = text
    .split("\n")
    .map((line) => ({ line: line.trim(), hit: risk(line) }))
    .filter((r) => r.hit);
  if (found.length === 0) return "No risky commands in this reply.";
  return `Risky: ${found.map((r) => `\`${r.line}\` (${r.hit.why})`).join("; ")}`;
}

function status() {
  return {
    protected: protectedPaths,
    stoppedCommands: RISKY.map((r) => r.why),
    stoppedThisRun: stopped,
  };
}

export default async function activate(host) {
  api = host;
  host.commands.handle("protect", protect);
  host.commands.handle("unprotect", unprotect);
  host.commands.handle("check-reply", checkReply);
  host.commands.handle("show", () =>
    protectedPaths.length ? `Protected: ${protectedPaths.join(", ")}` : "Nothing is protected yet.",
  );
  host.hooks.on("agent.tool.before", beforeTool);
  host.hooks.on("editor.save.before", beforeSave);
  host.tools.handle("guard_status", status);
  await load();
}
