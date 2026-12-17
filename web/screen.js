// Full-screen calibration color, for a TV without the Decky plugin.
const message = document.getElementById("message");
const idle = message.innerHTML;

async function update() {
  try {
    const response = await fetch("/api/calibration/color");
    const { color } = await response.json();
    document.body.style.background = color ? `rgb(${color.join(" ")})` : "#000";
    message.hidden = Boolean(color);
    document.body.style.cursor = color ? "none" : "";
    message.innerHTML = response.status === 401 ? 'Log in on <a href="/">the main page</a> first.' : idle;
  } catch {
    message.hidden = false;
  }
  setTimeout(update, 250);
}

document.body.addEventListener("click", () => document.documentElement.requestFullscreen().catch(() => {}));
update();
