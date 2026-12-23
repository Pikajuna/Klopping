import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource/jetbrains-mono/latin-400.css";
import "@fontsource/jetbrains-mono/latin-600.css";
import "@fontsource/jetbrains-mono/latin-700.css";
import "@fontsource/jetbrains-mono/latin-ext-400.css";
import "@fontsource/jetbrains-mono/latin-ext-600.css";
import "@fontsource/jetbrains-mono/latin-ext-700.css";
import "@fontsource/silkscreen/latin-400.css";
import "./styles/tokens.css";
import "./styles/animations.css";
import "./styles/app.css";
import App from "./App";
import { invoke } from "@tauri-apps/api/core";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);

// The window starts hidden; reveal it once the first frame is painted so it never flashes blank.
requestAnimationFrame(() => {
  requestAnimationFrame(() => {
    void invoke("app_ready").catch(() => {});
  });
});
