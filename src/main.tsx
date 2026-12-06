import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>
);

// Fade the inline splash out once React has painted. requestAnimationFrame
// twice so the first real frame is on screen before the overlay goes away,
// otherwise the window flashes black between the two.
const splash = document.getElementById("netfly-splash");
if (splash) {
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      splash.classList.add("is-hidden");
      setTimeout(() => splash.remove(), 400);
    })
  );
}
