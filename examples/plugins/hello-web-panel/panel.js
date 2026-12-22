// The counter of Hello Web Panel. A web plugin runs no worker, so the page
// keeps its own state: localStorage lives in the plugin's own Chromium
// profile, apart from the browser's and from other plugins'.
const KEY = "hello-web-panel.count";
const output = document.getElementById("count");
let count = Number(localStorage.getItem(KEY)) || 0;

const show = () => {
  output.textContent = String(count);
  localStorage.setItem(KEY, String(count));
};

document.getElementById("more").addEventListener("click", () => {
  count += 1;
  show();
});
document.getElementById("less").addEventListener("click", () => {
  count -= 1;
  show();
});
document.getElementById("reset").addEventListener("click", () => {
  count = 0;
  show();
});
show();
