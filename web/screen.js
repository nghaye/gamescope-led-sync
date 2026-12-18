// Full-screen calibration color or game screenshot, for a TV without the Decky plugin.
const message = document.getElementById("message");
const idle = message.innerHTML;
let shown;

async function update() {
  try {
    const response = await fetch("/api/screen");
    const { screen } = await response.json();
    const { color, image } = screen ?? {};
    const background = color ? `rgb(${color.join(" ")})` : image ? `center / cover url(${image})` : "#000";
    if (background !== shown) document.body.style.background = shown = background;
    message.hidden = Boolean(screen);
    document.body.style.cursor = screen ? "none" : "";
    message.innerHTML = response.status === 401 ? 'Log in on <a href="/">the main page</a> first.' : idle;
  } catch {
    message.hidden = false;
  }
  setTimeout(update, 250);
}

document.body.addEventListener("click", () => document.documentElement.requestFullscreen().catch(() => {}));
update();
