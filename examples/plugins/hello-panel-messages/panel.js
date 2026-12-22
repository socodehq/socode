// The page of Hello Panel Messages. `window.socode` comes from SOCode's
// bridge: `post` sends JSON to the worker and resolves with its answer;
// `onMessage` hears what the worker posts on its own.
const log = document.getElementById("log");
const input = document.getElementById("text");

const line = (text, kind) => {
  const item = document.createElement("li");
  item.textContent = text;
  if (kind) item.className = kind;
  log.append(item);
};

document.getElementById("send").addEventListener("submit", async (event) => {
  event.preventDefault();
  const text = input.value.trim();
  if (!text) return;
  input.value = "";
  line(`You: ${text}`);
  try {
    const answer = await socode.post({ text });
    line(`Worker: ${answer.text} (#${answer.count})`);
  } catch (error) {
    line(`Not sent: ${error.message}`, "error");
  }
});

socode.onMessage((message) => {
  if (message && message.kind === "later") line(`Worker, later: ${message.text}`, "from-worker");
});

line(`This is view ${socode.panel.view} of the ${socode.panel.contribution} panel.`);
